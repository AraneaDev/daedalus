use super::documents::{validate_template, validate_workspace};
use crate::persistence::{PersistedWorkspaceSetup, write_json_atomic};
use daedalus_proto::workbench::{WidgetLibrary, WidgetTemplate, WorkbenchState, WorkspaceDocument};
use daedalus_proto::{ProtoError, WorkspaceId};
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

pub(crate) enum Change<T> {
    Applied(T),
    Conflict(T),
}

pub(crate) enum RepoLink {
    Keep,
    Clear,
    Link(Box<WorkspaceDocument>),
}

const DISK_CACHE_CAPACITY: usize = 128;

#[derive(PartialEq, Eq)]
enum WorkspaceRead {
    Foreground,
    Scheduled,
}

#[derive(Default)]
struct Memory {
    workspaces: HashMap<WorkspaceId, Arc<WorkbenchState>>,
    insertion_order: VecDeque<WorkspaceId>,
    missing_workspaces: HashSet<WorkspaceId>,
    missing_insertion_order: VecDeque<WorkspaceId>,
    library: Option<Arc<WidgetLibrary>>,
    #[cfg(test)]
    workspace_reads: usize,
}

impl Memory {
    #[cfg(test)]
    fn record_cold_workspace_read(&mut self) {
        self.workspace_reads += 1;
    }

    fn forget(&mut self, id: WorkspaceId) {
        self.workspaces.remove(&id);
        self.insertion_order.retain(|entry| *entry != id);
        self.forget_missing(id);
    }

    fn forget_missing(&mut self, id: WorkspaceId) {
        if self.missing_workspaces.remove(&id) {
            self.missing_insertion_order.retain(|entry| *entry != id);
        }
    }

    fn remember_missing(&mut self, id: WorkspaceId) {
        // Give absent files their own budget so they cannot evict saved documents.
        if self.missing_insertion_order.len() == DISK_CACHE_CAPACITY
            && let Some(oldest) = self.missing_insertion_order.pop_front()
        {
            self.missing_workspaces.remove(&oldest);
        }
        self.missing_insertion_order.push_back(id);
        self.missing_workspaces.insert(id);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum StorageKey {
    Workspace(WorkspaceId),
    Library,
}

#[cfg(test)]
pub(crate) struct HeldWorkspaceGate {
    gate: Arc<Mutex<()>>,
    _release: tokio::sync::oneshot::Sender<()>,
}

#[cfg(test)]
impl HeldWorkspaceGate {
    pub(crate) async fn wait_for_io(&self) -> Result<(), tokio::time::error::Elapsed> {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while Arc::strong_count(&self.gate) == 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
    }
}

#[derive(Clone)]
pub(crate) struct WorkbenchStore {
    directory: Option<PathBuf>,
    memory: Arc<Mutex<Memory>>,
    gates: Arc<Mutex<HashMap<StorageKey, Weak<Mutex<()>>>>>,
}

impl WorkbenchStore {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            memory: Default::default(),
            gates: Default::default(),
        }
    }

    pub async fn workspace(
        &self,
        id: WorkspaceId,
        initial: WorkspaceDocument,
        setup: Option<PersistedWorkspaceSetup>,
        is_open: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<WorkbenchState, ProtoError> {
        let state = self
            .read_open_workspace(id, setup, is_open, WorkspaceRead::Foreground)
            .await?;
        Ok(state.unwrap_or(WorkbenchState {
            revision: 0,
            document: initial,
            repo_baseline: None,
        }))
    }

    pub async fn scheduled_workspace(
        &self,
        id: WorkspaceId,
        setup: Option<PersistedWorkspaceSetup>,
        is_open: impl FnOnce() -> bool + Send + 'static,
    ) -> Result<Option<WorkbenchState>, ProtoError> {
        self.read_open_workspace(id, setup, is_open, WorkspaceRead::Scheduled)
            .await
    }

    async fn read_open_workspace(
        &self,
        id: WorkspaceId,
        setup: Option<PersistedWorkspaceSetup>,
        is_open: impl FnOnce() -> bool + Send + 'static,
        mode: WorkspaceRead,
    ) -> Result<Option<WorkbenchState>, ProtoError> {
        self.access(StorageKey::Workspace(id), move |store| {
            // Check membership under the key gate so close always wins eviction.
            if !is_open() {
                return Err(ProtoError::WorkspaceNotFound(id));
            }
            store.read_workspace(id, setup, mode)
        })
        .await
    }

    pub async fn update_workspace(
        &self,
        id: WorkspaceId,
        revision: Option<u64>,
        document: WorkspaceDocument,
        repo_link: RepoLink,
        setup: Option<PersistedWorkspaceSetup>,
    ) -> Result<Change<WorkbenchState>, ProtoError> {
        self.access(StorageKey::Workspace(id), move |store| {
            let current = store.read_workspace(id, setup, WorkspaceRead::Foreground)?;
            let actual = current.as_ref().map_or(0, |state| state.revision);
            if revision.is_some_and(|expected| actual != expected)
                || revision.is_none() && actual != 0
            {
                let current = match current {
                    Some(state) => state,
                    None => {
                        return Err(ProtoError::InvalidRequest(
                            "workbench has no saved revision".into(),
                        ));
                    }
                };
                return Ok(Change::Conflict(current));
            }
            let repo_baseline = match repo_link {
                RepoLink::Keep => current
                    .as_ref()
                    .and_then(|state| state.repo_baseline.clone()),
                RepoLink::Clear => None,
                RepoLink::Link(baseline) => Some(*baseline),
            };
            validate_workspace(&document)
                .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
            let state = WorkbenchState {
                revision: next_revision(actual)?,
                document,
                repo_baseline,
            };
            if let Some(path) = store.workspace_path(id) {
                write_json_atomic(&path, &state).map_err(io_error)?;
            }
            store.remember(id, &state)?;
            Ok(Change::Applied(state))
        })
        .await
    }

    pub async fn library(&self) -> Result<WidgetLibrary, ProtoError> {
        self.access(StorageKey::Library, Self::read_library).await
    }

    pub(crate) async fn discard_unpublished_workspace(
        &self,
        id: WorkspaceId,
    ) -> Result<(), ProtoError> {
        self.access(StorageKey::Workspace(id), move |store| {
            store.lock_memory()?.forget(id);
            if let Some(path) = store.workspace_path(id)
                && let Err(error) = std::fs::remove_file(&path)
                && error.kind() != ErrorKind::NotFound
            {
                return Err(io_error(error));
            }
            Ok(())
        })
        .await
    }

    pub async fn update_library(
        &self,
        revision: u64,
        templates: Vec<WidgetTemplate>,
    ) -> Result<Change<WidgetLibrary>, ProtoError> {
        self.access(StorageKey::Library, move |store| {
            let current = store.read_library()?;
            if current.revision != revision {
                return Ok(Change::Conflict(current));
            }
            if current.templates == templates {
                return Ok(Change::Applied(current));
            }
            let mut ids = HashSet::new();
            for template in &templates {
                validate_template(template)
                    .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
                if !ids.insert(&template.id) {
                    return Err(ProtoError::InvalidRequest(format!(
                        "duplicate template ID '{}'",
                        template.id
                    )));
                }
            }
            let library = WidgetLibrary {
                revision: next_revision(revision)?,
                templates,
            };
            if let Some(path) = store.library_path() {
                write_json_atomic(&path, &library).map_err(io_error)?;
            }
            let cached = Arc::new(library.clone());
            store.lock_memory()?.library = Some(cached);
            Ok(Change::Applied(library))
        })
        .await
    }

    async fn access<T: Send + 'static>(
        &self,
        key: StorageKey,
        operation: impl FnOnce(&Self) -> Result<T, ProtoError> + Send + 'static,
    ) -> Result<T, ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let gate = store.gate(key);
            let _guard = gate
                .lock()
                .map_err(|_| ProtoError::Internal("workbench storage key lock poisoned".into()))?;
            operation(&store)
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    // This map is held only long enough to find a gate. The key gate can then
    // be held across I/O. No path waits on a gate with the memory map locked.
    fn gate(&self, key: StorageKey) -> Arc<Mutex<()>> {
        let mut gates = self.gates.lock().unwrap_or_else(|error| error.into_inner());
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(&key).and_then(Weak::upgrade) {
            return gate;
        }
        let gate = Arc::default();
        gates.insert(key, Arc::downgrade(&gate));
        gate
    }

    #[cfg(test)]
    pub(crate) async fn hold_workspace_gate(&self, id: WorkspaceId) -> HeldWorkspaceGate {
        let gate = self.gate(StorageKey::Workspace(id));
        let worker_gate = Arc::clone(&gate);
        let (started, start) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let _guard = worker_gate.lock().unwrap();
            let _ = started.send(());
            let _ = released.blocking_recv();
        });
        start.await.unwrap();
        HeldWorkspaceGate {
            gate,
            _release: release,
        }
    }

    #[cfg(test)]
    pub(crate) fn cold_workspace_reads(&self) -> usize {
        self.lock_memory().unwrap().workspace_reads
    }

    fn lock_memory(&self) -> Result<MutexGuard<'_, Memory>, ProtoError> {
        self.memory
            .lock()
            .map_err(|_| ProtoError::Internal("workbench store lock poisoned".into()))
    }

    pub(crate) fn evict_workspace(&self, id: WorkspaceId) {
        let gate = self.gate(StorageKey::Workspace(id));
        let _guard = gate.lock().unwrap_or_else(|error| error.into_inner());
        self.memory
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .forget(id);
    }

    // Daemon APIs own managed state while a workspace is open. Closing drops
    // its cache entry so a later registration reads the durable document again.
    fn remember(&self, id: WorkspaceId, state: &WorkbenchState) -> Result<(), ProtoError> {
        let cached = Arc::new(state.clone());
        let mut memory = self.lock_memory()?;
        memory.forget_missing(id);
        // Without a directory the map itself is the authoritative store.
        if self.directory.is_some() && !memory.workspaces.contains_key(&id) {
            if memory.insertion_order.len() == DISK_CACHE_CAPACITY
                && let Some(oldest) = memory.insertion_order.pop_front()
            {
                memory.workspaces.remove(&oldest);
            }
            memory.insertion_order.push_back(id);
        }
        memory.workspaces.insert(id, cached);
        Ok(())
    }

    fn read_workspace(
        &self,
        id: WorkspaceId,
        setup: Option<PersistedWorkspaceSetup>,
        mode: WorkspaceRead,
    ) -> Result<Option<WorkbenchState>, ProtoError> {
        let cached = {
            let memory = self.lock_memory()?;
            // Foreground reads and writes still check for newly created files.
            if mode == WorkspaceRead::Scheduled && memory.missing_workspaces.contains(&id) {
                return Ok(None);
            }
            memory.workspaces.get(&id).cloned()
        };
        let mut state = if let Some(state) = cached {
            Some((*state).clone())
        } else {
            let Some(path) = self.workspace_path(id) else {
                return Ok(None);
            };
            #[cfg(test)]
            self.lock_memory()?.record_cold_workspace_read();
            let state = load_json(Some(&path))?;
            if let Some(raw) = &state {
                self.remember(id, raw)?;
            } else if mode == WorkspaceRead::Scheduled {
                self.lock_memory()?.remember_missing(id);
            }
            state
        };
        if let (Some(state), Some(setup)) = (&mut state, setup)
            && state.revision < setup.revision
        {
            state.revision = setup.revision;
            state.document.assignments = setup.assignments;
        }
        Ok(state)
    }

    fn read_library(&self) -> Result<WidgetLibrary, ProtoError> {
        let cached = self.lock_memory()?.library.clone();
        if let Some(library) = cached {
            return Ok((*library).clone());
        }
        if let Some(mut library) = load_json::<WidgetLibrary>(self.library_path().as_deref())? {
            super::templates::refresh_cargo_templates(&mut library.templates);
            return Ok(library);
        }
        Ok(WidgetLibrary {
            revision: 0,
            templates: super::templates::builtins(),
        })
    }

    fn workspace_path(&self, id: WorkspaceId) -> Option<PathBuf> {
        self.directory
            .as_ref()
            .map(|dir| dir.join(format!("{id}.json")))
    }

    fn library_path(&self) -> Option<PathBuf> {
        self.directory
            .as_ref()
            .map(|dir| dir.join("templates.json"))
    }
}

fn load_json<T: DeserializeOwned>(path: Option<&Path>) -> Result<Option<T>, ProtoError> {
    let Some(path) = path else { return Ok(None) };
    let check_regular = |metadata: std::fs::Metadata| {
        if metadata.is_file() {
            Ok(())
        } else {
            Err(ProtoError::IoError(format!(
                "Expected a regular file for saved workbench data: {}",
                path.display()
            )))
        }
    };
    match std::fs::metadata(path) {
        Ok(metadata) => check_regular(metadata)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replacement FIFO must not block open between the two type checks.
        options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    check_regular(file.metadata().map_err(io_error)?)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        ProtoError::IoError(format!(
            "invalid workbench data in {}: {error}",
            path.display()
        ))
    })
}

pub(crate) fn next_revision(revision: u64) -> Result<u64, ProtoError> {
    revision
        .checked_add(1)
        .ok_or_else(|| ProtoError::Internal("workbench revision exhausted".into()))
}

fn io_error(error: std::io::Error) -> ProtoError {
    ProtoError::IoError(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_increments_and_refuses_overflow() {
        assert_eq!(next_revision(0).unwrap(), 1);
        assert_eq!(next_revision(7).unwrap(), 8);
        assert!(matches!(
            next_revision(u64::MAX),
            Err(ProtoError::Internal(_))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workbench_read_rejects_a_pipe_with_a_writer_still_open() {
        use std::os::unix::fs::OpenOptionsExt;
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("saved.json");
        let fifo = root.path().join("fifo");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
        // Also exercise the opened file type when the saved path is an alias.
        std::os::unix::fs::symlink(&fifo, &path).unwrap();
        let writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(fifo)
            .unwrap();
        let mut read =
            tokio::task::spawn_blocking(move || load_json::<WorkbenchState>(Some(&path)));
        let result = tokio::time::timeout(Duration::from_millis(500), &mut read).await;
        drop(writer);
        let result = match result {
            Ok(result) => result.unwrap(),
            Err(_) => {
                read.await.unwrap().unwrap_err();
                panic!("workbench read waited until a pipe writer released the file");
            }
        };
        assert!(
            matches!(result, Err(ProtoError::IoError(message)) if message.contains("regular file"))
        );
    }

    #[tokio::test]
    async fn a_cold_workspace_read_does_not_block_unrelated_warm_entries() {
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let warm = WorkspaceId::new();
        let cold = WorkspaceId::new();
        let initial = WorkspaceDocument::new("Fixture".into());
        assert!(matches!(
            store
                .update_workspace(warm, None, initial.clone(), RepoLink::Keep, None)
                .await,
            Ok(Change::Applied(_))
        ));
        assert!(matches!(
            store.update_library(0, Vec::new()).await,
            Ok(Change::Applied(_))
        ));

        let held = store.hold_workspace_gate(cold).await;
        let reader = {
            let store = store.clone();
            let initial = initial.clone();
            tokio::spawn(async move { store.workspace(cold, initial, None, || true).await })
        };
        let started = held.wait_for_io().await;
        let observed = tokio::time::timeout(Duration::from_secs(1), async {
            let (workspace, library) = tokio::join!(
                store.workspace(warm, initial, None, || true),
                store.library(),
            );
            (workspace.unwrap(), library.unwrap())
        })
        .await;
        let pending = !reader.is_finished();
        drop(held);
        assert_eq!(reader.await.unwrap().unwrap().revision, 0);
        started.expect("cold reader should acquire its key");
        assert!(pending);
        let (workspace, library) = observed.expect("warm entries should not wait for a cold read");
        assert_eq!(workspace.revision, 1);
        assert_eq!(library.revision, 1);
    }

    #[tokio::test]
    async fn same_workspace_writes_keep_revision_checks_serialized() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(dir.path().into()));
        let id = WorkspaceId::new();
        let first = WorkspaceDocument::new("First".into());
        let second = WorkspaceDocument::new("Second".into());
        let (a, b) = tokio::join!(
            store.update_workspace(id, None, first, RepoLink::Keep, None),
            store.update_workspace(id, None, second, RepoLink::Keep, None),
        );
        let (applied, conflict) = match (a.unwrap(), b.unwrap()) {
            (Change::Applied(applied), Change::Conflict(conflict))
            | (Change::Conflict(conflict), Change::Applied(applied)) => (applied, conflict),
            _ => panic!("expected one applied write and one revision conflict"),
        };
        assert_eq!(applied.revision, 1);
        assert_eq!(applied, conflict);
        assert_eq!(
            load_json::<WorkbenchState>(store.workspace_path(id).as_deref()).unwrap(),
            Some(applied)
        );
    }

    #[tokio::test]
    async fn scheduled_workbench_misses_keep_saved_documents_warm() {
        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let saved = WorkspaceId::new();
        let raw = WorkbenchState {
            revision: 2,
            document: WorkspaceDocument::new("Saved".into()),
            repo_baseline: None,
        };
        write_json_atomic(&store.workspace_path(saved).unwrap(), &raw).unwrap();
        assert_eq!(
            store
                .scheduled_workspace(saved, None, || true)
                .await
                .unwrap(),
            Some(raw.clone())
        );

        for _ in 0..DISK_CACHE_CAPACITY {
            assert_eq!(
                store
                    .scheduled_workspace(WorkspaceId::new(), None, || true)
                    .await
                    .unwrap(),
                None
            );
        }

        let reads = store.cold_workspace_reads();
        assert_eq!(
            store
                .scheduled_workspace(saved, None, || true)
                .await
                .unwrap(),
            Some(raw)
        );
        assert_eq!(store.cold_workspace_reads(), reads);
    }

    #[tokio::test]
    async fn foreground_workbench_read_rechecks_a_scheduled_miss() {
        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let id = WorkspaceId::new();
        for _ in 0..3 {
            assert_eq!(
                store.scheduled_workspace(id, None, || true).await.unwrap(),
                None
            );
        }
        assert_eq!(store.cold_workspace_reads(), 1);

        let raw = WorkbenchState {
            revision: 7,
            document: WorkspaceDocument::new("Added file".into()),
            repo_baseline: None,
        };
        write_json_atomic(&store.workspace_path(id).unwrap(), &raw).unwrap();

        let initial = WorkspaceDocument::new("Initial".into());
        assert_eq!(
            store.workspace(id, initial, None, || true).await.unwrap(),
            raw
        );
        assert_eq!(
            store.scheduled_workspace(id, None, || true).await.unwrap(),
            Some(raw)
        );
        assert_eq!(store.cold_workspace_reads(), 2);
    }

    #[tokio::test]
    async fn scheduled_workbench_read_retries_invalid_saved_data() {
        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let id = WorkspaceId::new();
        let path = store.workspace_path(id).unwrap();
        std::fs::write(&path, "{").unwrap();
        assert!(matches!(
            store.scheduled_workspace(id, None, || true).await,
            Err(ProtoError::IoError(_))
        ));

        let raw = WorkbenchState {
            revision: 3,
            document: WorkspaceDocument::new("Repaired file".into()),
            repo_baseline: None,
        };
        write_json_atomic(&path, &raw).unwrap();
        assert_eq!(
            store.scheduled_workspace(id, None, || true).await.unwrap(),
            Some(raw)
        );
        assert_eq!(store.cold_workspace_reads(), 2);
    }

    #[tokio::test]
    async fn restored_workbench_cache_discards_stale_scheduler_reads_on_close() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let id = WorkspaceId::new();
        let raw = WorkbenchState {
            revision: 2,
            document: WorkspaceDocument::new("Fixture".into()),
            repo_baseline: None,
        };
        let path = store.workspace_path(id).unwrap();
        write_json_atomic(&path, &raw).unwrap();
        // Stands in for the workspace's widget registration: the store only sees
        // whether it is still open.
        let registration = Arc::new(AtomicBool::new(true));
        store.scheduled_workspace(id, None, || true).await.unwrap();
        let pending = {
            let store = store.clone();
            let snapshot = registration.clone();
            let (resume, paused) = tokio::sync::oneshot::channel();
            let reader = tokio::spawn(async move {
                paused.await.unwrap();
                store
                    .scheduled_workspace(id, None, move || snapshot.load(Ordering::SeqCst))
                    .await
            });
            (resume, reader)
        };
        registration.store(false, Ordering::SeqCst);
        store.evict_workspace(id);
        pending.0.send(()).unwrap();
        assert!(
            matches!(pending.1.await.unwrap(), Err(ProtoError::WorkspaceNotFound(missing)) if missing == id)
        );
        {
            let memory = store.memory.lock().unwrap();
            assert!(!memory.workspaces.contains_key(&id));
            assert_eq!(memory.workspace_reads, 1);
        }
        let newer = WorkbenchState { revision: 8, ..raw };
        write_json_atomic(&path, &newer).unwrap();
        assert_eq!(
            store
                .workspace(id, newer.document.clone(), None, || true)
                .await
                .unwrap(),
            newer
        );
        assert_eq!(store.memory.lock().unwrap().workspace_reads, 2);
    }

    #[test]
    fn restored_workbench_cache_bounds_only_file_backed_entries() {
        let root = tempfile::tempdir().unwrap();
        for directory in [Some(root.path().to_owned()), None] {
            let persistent = directory.is_some();
            let store = WorkbenchStore::new(directory);
            let first = WorkspaceId::new();
            let raw = WorkbenchState {
                revision: 1,
                document: WorkspaceDocument::new("Fixture".into()),
                repo_baseline: None,
            };
            store.remember(first, &raw).unwrap();
            for _ in 0..DISK_CACHE_CAPACITY {
                store.remember(WorkspaceId::new(), &raw).unwrap();
            }
            let memory = store.memory.lock().unwrap();
            assert_eq!(memory.workspaces.contains_key(&first), !persistent);
            assert_eq!(
                memory.workspaces.len(),
                DISK_CACHE_CAPACITY + usize::from(!persistent)
            );
        }
    }

    #[tokio::test]
    async fn restored_workbench_cache_reads_raw_state_once_and_preserves_failed_updates() {
        let root = tempfile::tempdir().unwrap();
        let store = WorkbenchStore::new(Some(root.path().into()));
        let id = WorkspaceId::new();
        let path = store.workspace_path(id).unwrap();
        let raw = WorkbenchState {
            revision: 2,
            document: WorkspaceDocument::new("Fixture".into()),
            repo_baseline: None,
        };
        write_json_atomic(&path, &raw).unwrap();
        {
            for revision in [3, 4, 2, 1] {
                let setup = PersistedWorkspaceSetup {
                    workspace_id: id,
                    revision,
                    assignments: vec![daedalus_proto::Assignment {
                        id: "runner".into(),
                        name: format!("Runner {revision}"),
                        role: daedalus_proto::PaneRole::Runner,
                        argv: vec!["test".into()],
                    }],
                };
                let observed = store
                    .read_workspace(id, Some(setup.clone()), WorkspaceRead::Foreground)
                    .unwrap()
                    .unwrap();
                if revision > raw.revision {
                    assert_eq!(observed.revision, revision);
                    assert_eq!(observed.document.assignments, setup.assignments);
                } else {
                    assert_eq!(observed, raw);
                }
            }
            assert_eq!(
                store
                    .read_workspace(id, None, WorkspaceRead::Foreground)
                    .unwrap(),
                Some(raw.clone())
            );
            assert_eq!(store.memory.lock().unwrap().workspace_reads, 1);
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(path).unwrap();
        let mut edited = raw.document.clone();
        edited.name = "Failed to save this change".into();
        assert!(matches!(
            store
                .update_workspace(id, Some(2), edited, RepoLink::Keep, None)
                .await,
            Err(ProtoError::IoError(_))
        ));
        assert_eq!(
            store
                .read_workspace(id, None, WorkspaceRead::Foreground)
                .unwrap(),
            Some(raw)
        );
        assert_eq!(store.memory.lock().unwrap().workspace_reads, 1);
    }
}
