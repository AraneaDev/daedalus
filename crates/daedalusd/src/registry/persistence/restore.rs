use super::{PersistenceWriteState, Registry, WorkspaceRecord, rejected_snapshot};
use crate::isolation::{
    COMPOSE_PROJECT_NAME_ENV, available_compose_project, find_compose_file,
    sanitize_compose_project,
};
use crate::manifest;
use crate::persistence::{PersistedState, PersistedWorkspace};
use daedalus_proto::{WorkspaceId, strip_windows_verbatim_prefix};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;
use tracing::{info, warn};

struct RestoreBatch {
    seen_ids: HashSet<WorkspaceId>,
    used_slots: HashSet<u16>,
    reserved_ports: HashSet<u16>,
    ready: Vec<WorkspaceRecord>,
    deferred: Vec<PersistedWorkspace>,
    needs_resave: bool,
}

impl RestoreBatch {
    fn new(workspaces: &HashMap<WorkspaceId, WorkspaceRecord>) -> Self {
        Self {
            seen_ids: workspaces.keys().copied().collect(),
            used_slots: workspaces.values().map(|ws| ws.slot_index).collect(),
            reserved_ports: workspaces
                .values()
                .flat_map(|ws| ws.reserved_ports.iter().copied())
                .collect(),
            ready: Vec::new(),
            deferred: Vec::new(),
            needs_resave: false,
        }
    }

    async fn add(&mut self, mut entry: PersistedWorkspace) {
        if self.seen_ids.contains(&entry.id) {
            self.needs_resave = true;
            return;
        }
        if entry.root_dir.is_relative() {
            warn!(workspace_id = %entry.id, root_dir = %entry.root_dir.display(),
                "legacy relative root has no recorded base; set its absolute root in state.json with the daemon stopped");
            self.seen_ids.insert(entry.id);
            self.deferred.push(entry);
            return;
        }

        let root_status = root_availability(&entry.root_dir).await;
        if matches!(root_status, Ok(RootAvailability::Missing)) {
            if !entry.recovery.panes.is_empty() {
                warn!(workspace_id = %entry.id, "workspace directory missing; deferring terminal recovery");
                self.seen_ids.insert(entry.id);
                self.deferred.push(entry);
                return;
            }
            info!(workspace_id = %entry.id, root_dir = %entry.root_dir.display(),
                "skipping persisted workspace whose root_dir no longer exists");
            self.needs_resave = true;
            return;
        }

        self.seen_ids.insert(entry.id);
        let Some(slot) = Registry::available_slot(&self.used_slots, Some(entry.slot_index)) else {
            warn!(workspace_id = %entry.id, "no workspace slots available during restore; deferring");
            self.deferred.push(entry);
            return;
        };
        self.used_slots.insert(slot);
        self.needs_resave |= entry.slot_index != slot;
        entry.slot_index = slot;

        match root_status {
            Ok(RootAvailability::Available | RootAvailability::Missing) => {}
            Ok(RootAvailability::DanglingAlias) => {
                warn!(workspace_id = %entry.id, root_dir = %entry.root_dir.display(),
                    "registered workspace alias has no available checkout; deferring");
                self.needs_resave |= !entry.awaiting_checkout_target;
                entry.awaiting_checkout_target = true;
                self.deferred.push(entry);
                return;
            }
            Err(error) => {
                warn!(workspace_id = %entry.id, root_dir = %entry.root_dir.display(), %error,
                    "could not inspect persisted workspace root; deferring");
                self.deferred.push(entry);
                return;
            }
        }

        match prepare_restored_workspace(&entry, HashMap::new(), self.reserved_ports.clone()).await
        {
            Ok(record) => {
                self.needs_resave |= entry.awaiting_checkout_target
                    || entry.registered_checkout_root.is_none()
                        && record.registered_checkout_root.is_some();
                self.reserved_ports
                    .extend(record.reserved_ports.iter().copied());
                self.ready.push(record);
            }
            Err(error) => {
                warn!(workspace_id = %entry.id, root_dir = %entry.root_dir.display(), %error,
                    "failed to prepare persisted workspace; deferring");
                self.deferred.push(entry);
            }
        }
    }
}

async fn prepare_restored_workspace(
    entry: &PersistedWorkspace,
    environment: HashMap<String, String>,
    reserved_ports: HashSet<u16>,
) -> Result<WorkspaceRecord, daedalus_proto::ProtoError> {
    use daedalus_proto::ProtoError;
    // Restore planned these identities together before preparing any workspace.
    let mut record = Registry::prepare_registered_workspace(
        entry,
        environment,
        reserved_ports,
        &HashSet::new(),
        false,
    )
    .await?;
    if record.pending_compose_override.is_none() {
        return Ok(record);
    }
    tokio::task::spawn_blocking(move || {
        record
            .install_compose_override()
            .map_err(|error| ProtoError::IoError(error.to_string()))?;
        Ok(record)
    })
    .await
    .map_err(|error| ProtoError::Internal(format!("Workspace restoration task failed: {error}")))?
}

enum RootAvailability {
    Available,
    Missing,
    DanglingAlias,
}

fn root_not_found(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

async fn root_availability(root: &Path) -> io::Result<RootAvailability> {
    match tokio::fs::metadata(root).await {
        Ok(metadata) if metadata.is_dir() => Ok(RootAvailability::Available),
        Ok(_) => Ok(RootAvailability::Missing),
        Err(error) if root_not_found(&error) => match tokio::fs::symlink_metadata(root).await {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                Ok(RootAvailability::DanglingAlias)
            }
            Ok(metadata) if metadata.is_dir() => Ok(RootAvailability::Available),
            Ok(_) => Ok(RootAvailability::Missing),
            Err(error) if root_not_found(&error) => Ok(RootAvailability::Missing),
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }
}

fn plan_compose_projects(
    mut entries: Vec<PersistedWorkspace>,
    active: HashMap<WorkspaceId, Option<String>>,
    mut retired: BTreeSet<String>,
) -> (Vec<PersistedWorkspace>, BTreeSet<String>, bool) {
    let original_retired_count = retired.len();
    let mut owners: HashMap<_, _> = active
        .iter()
        .filter_map(|(id, name)| Some((name.as_ref()?.clone(), *id)))
        .collect();
    let proposals: Vec<_> = entries
        .iter()
        .map(|entry| {
            if active.contains_key(&entry.id) {
                return None;
            }
            let can_inspect = entry.root_dir.is_absolute()
                && entry.awaiting_registered_checkout().is_none_or(|expected| {
                    std::fs::canonicalize(&entry.root_dir)
                        .map(strip_windows_verbatim_prefix)
                        .is_ok_and(|path| path == expected)
                });
            let external = entry.compose_project_override.clone().or_else(|| {
                if !can_inspect {
                    return None;
                }
                manifest::load_project_manifest(&entry.root_dir)?
                    .env
                    .remove(COMPOSE_PROJECT_NAME_ENV)
            });
            if let Some(label) = &external
                && !label.is_empty()
            {
                retired.insert(label.clone());
            }
            let preferred = entry.compose_project_name.clone().or_else(|| {
                (external.is_none() && can_inspect && find_compose_file(&entry.root_dir).is_some())
                    .then(|| sanitize_compose_project(&entry.name, entry.slot_index))
            })?;
            if owners
                .insert(preferred.clone(), entry.id)
                .is_some_and(|owner| owner != entry.id)
            {
                // A shared historical label cannot identify which registration
                // owns a running container. Leave that project alone.
                retired.insert(preferred.clone());
            }
            Some(preferred)
        })
        .collect();
    let mut reserved: HashSet<_> = owners.into_keys().chain(retired.iter().cloned()).collect();
    let mut changed = retired.len() != original_retired_count;
    for (entry, preferred) in entries.iter_mut().zip(proposals) {
        let Some(preferred) = preferred else { continue };
        let project = if retired.contains(&preferred) {
            let new_name = available_compose_project(preferred.clone(), entry.id, &reserved);
            warn!(workspace_id = %entry.id, retired_project = %preferred, project = %new_name,
                "old Compose project is reserved for shared or external use; containers were left untouched");
            new_name
        } else {
            preferred
        };
        reserved.insert(project.clone());
        changed |= entry.compose_project_name.as_ref() != Some(&project);
        entry.compose_project_name = Some(project);
    }
    (entries, retired, changed)
}

impl Registry {
    pub(in crate::registry) async fn find_deferred_workspace(
        &self,
        root_dir: &Path,
    ) -> Option<PersistedWorkspace> {
        let candidates: Vec<_> = self
            .deferred_workspaces
            .read()
            .await
            .iter()
            .filter(|entry| entry.root_dir.is_absolute())
            .cloned()
            .collect();
        if candidates.is_empty() {
            return None;
        }
        if let Some(entry) = candidates.iter().find(|entry| entry.root_dir == root_dir) {
            return Some(entry.clone());
        }

        let root_dir = root_dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let canonical = strip_windows_verbatim_prefix(std::fs::canonicalize(root_dir).ok()?);
            candidates.into_iter().find(|entry| {
                if entry
                    .awaiting_registered_checkout()
                    .is_some_and(|expected| expected != canonical)
                {
                    return false;
                }
                std::fs::canonicalize(&entry.root_dir)
                    .map(strip_windows_verbatim_prefix)
                    .is_ok_and(|path| path == canonical)
            })
        })
        .await
        .ok()
        .flatten()
    }

    async fn load_restore_snapshot(
        &self,
        mode: &mut PersistenceWriteState,
    ) -> io::Result<Option<PersistedState>> {
        let Some(store) = self.state_store.clone() else {
            return Ok(None);
        };
        if matches!(mode, PersistenceWriteState::Rejected) {
            return Err(rejected_snapshot(store.path()));
        }
        let path = store.path().to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || store.load_for_restore())
            .await
            .map_err(io::Error::other)
            .and_then(|result| result);
        match loaded {
            Ok(snapshot) => {
                *mode = if snapshot.is_some() {
                    PersistenceWriteState::Loaded
                } else {
                    PersistenceWriteState::Missing
                };
                Ok(snapshot)
            }
            Err(err) => {
                mode.reject(&self.snapshot_rejected);
                Err(io::Error::new(
                    err.kind(),
                    format!(
                        "failed to load {}: {err}. Layout recovery directory: {}",
                        path.display(),
                        crate::snapshots::directory(&path).display()
                    ),
                ))
            }
        }
    }

    /// Restores runnable workspaces without panes and keeps unavailable registrations
    /// for a later retry. Missing roots with terminal recovery data are retained.
    pub async fn restore_persisted_workspaces(&self) -> io::Result<usize> {
        let create_guard = self.create_lock.lock().await;
        let mut mode = self.persist_lock.lock().await;
        let Some(mut state) = self.load_restore_snapshot(&mut mode).await? else {
            return Ok(0);
        };
        self.load_project_lists(&mut state).await;
        state.workspaces.sort_by_key(|ws| ws.slot_index);

        let (mut batch, active) = {
            let workspaces = self.workspaces.read().await;
            let active = workspaces
                .iter()
                .map(|(id, record)| (*id, record.compose_project_identity.clone()))
                .collect();
            (RestoreBatch::new(&workspaces), active)
        };
        let (entries, mut retired_projects, changed_projects) =
            tokio::task::spawn_blocking(move || {
                plan_compose_projects(state.workspaces, active, state.retired_compose_projects)
            })
            .await
            .map_err(io::Error::other)?;
        batch.needs_resave |= changed_projects;
        for entry in entries {
            batch.add(entry).await;
        }
        // Keep ownership conservative if the manifest changed after the planning pass.
        for record in &batch.ready {
            if let Some(label) = &record.external_compose_project
                && !label.is_empty()
            {
                batch.needs_resave |= retired_projects.insert(label.clone());
            }
        }
        *self.retired_compose_projects.write().await = retired_projects;

        let count = batch.ready.len();
        {
            let mut workspaces = self.workspaces.write().await;
            let mut deferred = self.deferred_workspaces.write().await;
            workspaces.extend(batch.ready.into_iter().map(|record| (record.id, record)));
            *deferred = batch.deferred;
        }
        drop(mode);
        drop(create_guard);

        if batch.needs_resave {
            self.persist_state().await;
        }
        if count > 0 {
            info!(count, "restored dormant workspaces from state.json");
        }
        Ok(count)
    }
}
