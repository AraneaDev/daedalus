use daedalus_proto::{Assignment, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const STATE_VERSION: u32 = 1;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredWorktree {
    pub git_dir: PathBuf,
    pub id: uuid::Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    pub root_dir: PathBuf,
    /// The canonical target verified when registering this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_checkout_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_worktree: Option<RegisteredWorktree>,
    /// The registered alias was present but its checkout was unavailable during restore.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_checkout_target: bool,
    pub slot_index: u16,
    #[serde(default)]
    pub manual_launch: bool,
    #[serde(default)]
    pub agent_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_project_override: Option<String>,
    /// The managed project may depend on caller values that are never saved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compose_requires_caller_environment: bool,
    /// The user stopped the workspace; it stays stopped across a daemon restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// Saved assignment IDs a stopped reviewed-setup workspace relaunches on start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relaunch_assignments: Vec<String>,
    #[serde(default, skip_serializing_if = "crate::recovery::Recovery::empty")]
    pub recovery: crate::recovery::Recovery,
}

impl PersistedWorkspace {
    pub(crate) fn awaiting_registered_checkout(&self) -> Option<&Path> {
        if self.awaiting_checkout_target {
            self.registered_checkout_root.as_deref()
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedRecentProject {
    pub name: String,
    pub root_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_root_dir: Option<PathBuf>,
    pub last_used: u64,
}

impl PersistedRecentProject {
    pub(crate) fn identity(&self) -> &Path {
        self.canonical_root_dir.as_deref().unwrap_or(&self.root_dir)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedProjectSetup {
    pub root_dir: PathBuf,
    pub assignments: Vec<Assignment>,
}

/// Explicit setup changes for a versioned workspace. The folder default and
/// the workspace edit are persisted together in the daemon snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWorkspaceSetup {
    pub workspace_id: WorkspaceId,
    pub revision: u64,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedState {
    pub version: u32,
    #[serde(default)]
    pub workspaces: Vec<PersistedWorkspace>,
    #[serde(default)]
    pub recent_projects: Vec<PersistedRecentProject>,
    #[serde(default)]
    pub project_setups: Vec<PersistedProjectSetup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_setups: Vec<PersistedWorkspaceSetup>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub retired_compose_projects: BTreeSet<String>,
    /// Repository paths in the order clients list their project groups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_order: Vec<PathBuf>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            workspaces: Vec::new(),
            recent_projects: Vec::new(),
            project_setups: Vec::new(),
            workspace_setups: Vec::new(),
            retired_compose_projects: BTreeSet::new(),
            project_order: Vec::new(),
        }
    }
}

/// Atomic file-backed persistence store for daemon workspace state (`state.json`).
#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
    _directory_lock: Option<Arc<StateDirectoryLock>>,
    durability_unconfirmed: Arc<AtomicBool>,
}

#[derive(Debug)]
struct StateDirectoryLock(fs::File);

impl Drop for StateDirectoryLock {
    fn drop(&mut self) {
        // A subprocess between fork and exec can briefly share this file
        // description even though the descriptor is close-on-exec.
        let _ = self.0.unlock();
    }
}

impl StateStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            _directory_lock: None,
            durability_unconfirmed: Arc::default(),
        }
    }

    pub(crate) fn acquire(path: PathBuf) -> io::Result<Self> {
        const LOCK_NAME: &str = ".daedalus-daemon.lock";
        let Some(name) = path
            .file_name()
            .filter(|name| !name.eq_ignore_ascii_case(LOCK_NAME))
        else {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Choose a daemon state filename distinct from its directory lock.",
            ));
        };
        let parent = parent_directory(&path);
        #[cfg(unix)]
        let directory_handles = prepare_directory(parent)?;
        #[cfg(not(unix))]
        fs::create_dir_all(parent)?;
        let parent = fs::canonicalize(parent).map(daedalus_proto::strip_windows_verbatim_prefix)?;
        let path = parent.join(name);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
        let lock = options.open(parent.join(LOCK_NAME))?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "The daemon directory lock must be a regular file.",
            ));
        }
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    ErrorKind::AddrInUse,
                    format!(
                        "A Daedalus daemon already owns state directory {}. Use a separate state directory for each daemon.",
                        parent.display()
                    ),
                ));
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        let lock = StateDirectoryLock(lock);
        #[cfg(unix)]
        for (_, directory) in directory_handles {
            directory.sync_all()?;
        }
        Ok(Self {
            path,
            _directory_lock: Some(Arc::new(lock)),
            durability_unconfirmed: Arc::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> io::Result<PersistedState> {
        Ok(self.load_snapshot()?.unwrap_or_default())
    }

    pub(crate) fn load_snapshot(&self) -> io::Result<Option<PersistedState>> {
        let mut file = match crate::file_read::open_regular_file(&self.path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;

        let mut state: PersistedState = serde_json::from_str(&contents).map_err(|e| {
            io::Error::new(ErrorKind::InvalidData, format!("invalid state.json: {e}"))
        })?;
        if state.version != STATE_VERSION {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "unsupported state.json version {} (expected {STATE_VERSION})",
                    state.version
                ),
            ));
        }
        crate::recovery::normalize(&mut state.workspaces);
        Ok(Some(state))
    }

    pub fn save(&self, state: &PersistedState) -> io::Result<()> {
        if self.save_primary(state)? {
            self.record_layout(state);
        }
        Ok(())
    }

    pub(crate) fn save_primary(&self, state: &PersistedState) -> io::Result<bool> {
        let durable = write_json_and_sync(&self.path, state)?;
        self.durability_unconfirmed
            .store(!durable, Ordering::Release);
        Ok(durable)
    }

    pub(crate) fn durability_confirmed(&self) -> bool {
        !self.durability_unconfirmed.load(Ordering::Acquire)
    }
}

pub(crate) fn write_json_atomic(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_json_and_sync(path, value).map(|_| ())
}

pub(crate) fn write_json_and_sync(path: &Path, value: &impl Serialize) -> io::Result<bool> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::other(format!("failed to serialize {}: {e}", path.display())))?;
    bytes.push(b'\n');
    replace_bytes_and_sync(path, &bytes)
}

pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_bytes_and_sync(path, bytes).map(|_| ())
}

/// A successful replacement can be visible even when the directory sync fails.
pub(crate) fn replace_bytes_and_sync(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let parent = parent_directory(path);
    // Open before the commit so permission errors leave the old file in place.
    #[cfg(unix)]
    let directory_handles = prepare_directory(parent)?;
    #[cfg(not(unix))]
    fs::create_dir_all(parent)?;

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.json"),
        std::process::id(),
        seq
    );
    let tmp_path = parent.join(tmp_name);

    let mut open_opts = OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    open_opts.mode(0o600);
    let mut file = open_opts.open(&tmp_path)?;

    let write_res = (|| -> io::Result<()> {
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    {
        let mut durable = true;
        for (directory, file) in directory_handles {
            if let Err(error) = file.sync_all() {
                // Publish the visible replacement to keep caches and disk in agreement.
                tracing::warn!(path = %path.display(), directory = %directory.display(), %error,
                    "state file replaced but directory sync failed; crash durability is uncertain");
                durable = false;
            }
        }
        Ok(durable)
    }
    #[cfg(not(unix))]
    Ok(true)
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(crate) fn same_file_destination(left: &Path, right: &Path, case_insensitive: bool) -> bool {
    if left == right {
        return true;
    }
    let (Some(left), Some(right)) = (canonical_destination(left), canonical_destination(right))
    else {
        return false;
    };
    left == right
        || case_insensitive
            && left.parent() == right.parent()
            && left
                .file_name()
                .zip(right.file_name())
                .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn canonical_destination(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    // A dangling leaf can become an alias once the daemon creates its target.
    // Bound the walk for symlink cycles.
    for _ in 0..40 {
        if let Ok(existing) = fs::canonicalize(&path) {
            return Some(existing);
        }
        let parent = fs::canonicalize(parent_directory(&path)).ok()?;
        let Ok(target) = fs::read_link(&path) else {
            return Some(parent.join(path.file_name()?));
        };
        path = parent.join(target);
    }
    None
}

#[cfg(unix)]
fn prepare_directory(parent: &Path) -> io::Result<Vec<(&Path, fs::File)>> {
    let mut directories = vec![parent];
    let mut ancestor = parent;
    while !ancestor.try_exists()? {
        ancestor = parent_directory(ancestor);
        directories.push(ancestor);
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(parent)?;
    directories
        .into_iter()
        .map(|directory| fs::File::open(directory).map(|file| (directory, file)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{Assignment, PaneRole};
    use tempfile::tempdir;

    #[test]
    fn daemon_state_directory_has_one_owner_for_all_its_stores() {
        let dir = tempdir().unwrap();
        let state = StateStore::acquire(dir.path().join("one.json")).unwrap();
        let held = state.clone();
        drop(state);
        assert_eq!(
            StateStore::acquire(dir.path().join("two.json"))
                .unwrap_err()
                .kind(),
            ErrorKind::AddrInUse
        );
        drop(held);
        StateStore::acquire(dir.path().join("two.json")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn daemon_releases_state_ownership_while_a_file_descriptor_is_still_shared() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        let state = StateStore::acquire(path.clone()).unwrap();
        let shared_descriptor = state
            ._directory_lock
            .as_ref()
            .unwrap()
            .0
            .try_clone()
            .unwrap();

        drop(state);
        assert!(StateStore::acquire(path).is_ok());
        drop(shared_descriptor);
    }

    #[cfg(unix)]
    #[test]
    fn daemon_state_directory_keeps_its_locked_target_after_an_alias_changes() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let original = dir.path().join("original");
        let other = dir.path().join("other");
        let alias = dir.path().join("alias");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&other).unwrap();
        symlink(&original, &alias).unwrap();
        let state = StateStore::acquire(alias.join("state.json")).unwrap();

        fs::remove_file(&alias).unwrap();
        symlink(&other, &alias).unwrap();
        state.save(&PersistedState::default()).unwrap();

        assert!(original.join("state.json").is_file());
        assert!(!other.join("state.json").exists());
    }

    #[test]
    fn round_trips_persisted_state_and_sets_restrictive_permissions() {
        let dir = tempdir().unwrap();
        let existing_parent = dir.path().join("existing");
        fs::create_dir(&existing_parent).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&existing_parent, fs::Permissions::from_mode(0o755)).unwrap();

        let state_path_existing = existing_parent.join("state.json");
        let store1 = StateStore::new(state_path_existing.clone());
        let state = PersistedState {
            version: STATE_VERSION,
            workspaces: vec![PersistedWorkspace {
                id: WorkspaceId::new(),
                name: "alpha".to_string(),
                root_dir: PathBuf::from("/tmp/alpha"),
                registered_checkout_root: Some(PathBuf::from("/tmp/canonical-alpha")),
                registered_worktree: None,
                awaiting_checkout_target: false,
                slot_index: 0,
                manual_launch: false,
                agent_preset: Some("agy".to_string()),
                compose_project_name: Some("alpha".to_string()),
                compose_project_override: None,
                compose_requires_caller_environment: true,
                stopped: false,
                relaunch_assignments: Vec::new(),
                recovery: Default::default(),
            }],
            ..PersistedState::default()
        };
        store1.save(&state).unwrap();

        #[cfg(unix)]
        {
            assert_eq!(
                fs::metadata(&existing_parent).unwrap().permissions().mode() & 0o777,
                0o755
            );
            assert_eq!(
                fs::metadata(&state_path_existing)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        assert_eq!(store1.load().unwrap(), state);

        // No stray .tmp files left behind
        let mut entries: Vec<_> = fs::read_dir(&existing_parent)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["state.json", "state.json.layouts"]);

        // Newly created parent directory receives 0o700
        let created_parent = dir.path().join("newly_created");
        let state_path_created = created_parent.join("state.json");
        let store2 = StateStore::new(state_path_created.clone());
        store2.save(&state).unwrap();
        assert_eq!(store2.load().unwrap(), state);
        #[cfg(unix)]
        {
            assert_eq!(
                fs::metadata(&created_parent).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&state_path_created)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn load_returns_empty_state_when_file_missing() {
        let dir = tempdir().unwrap();
        let store = StateStore::new(dir.path().join("missing.json"));
        let loaded = store.load().unwrap();
        assert_eq!(loaded, PersistedState::default());
        assert_eq!(loaded.version, 1);
        assert!(loaded.workspaces.is_empty());
    }

    #[test]
    fn load_rejects_malformed_json_and_unsupported_version() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        let store = StateStore::new(path.clone());

        fs::write(&path, "{not valid json").unwrap();
        let err = store.load().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        fs::write(&path, r#"{"version": 99, "workspaces": []}"#).unwrap();
        let err = store.load().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn save_replaces_existing_file_atomically() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        let store = StateStore::new(path.clone());

        let s1 = PersistedState {
            version: 1,
            workspaces: vec![PersistedWorkspace {
                id: WorkspaceId::new(),
                name: "one".to_string(),
                root_dir: PathBuf::from("/tmp/one"),
                registered_checkout_root: None,
                registered_worktree: None,
                awaiting_checkout_target: false,
                slot_index: 0,
                manual_launch: false,
                agent_preset: None,
                compose_project_name: None,
                compose_project_override: Some("external".to_string()),
                compose_requires_caller_environment: false,
                stopped: false,
                relaunch_assignments: Vec::new(),
                recovery: Default::default(),
            }],
            ..PersistedState::default()
        };
        store.save(&s1).unwrap();

        let s2 = PersistedState {
            version: 1,
            workspaces: vec![PersistedWorkspace {
                id: WorkspaceId::new(),
                name: "two".to_string(),
                root_dir: PathBuf::from("/tmp/two"),
                registered_checkout_root: None,
                registered_worktree: None,
                awaiting_checkout_target: false,
                slot_index: 1,
                manual_launch: false,
                agent_preset: Some("claude".to_string()),
                compose_project_name: None,
                compose_project_override: None,
                compose_requires_caller_environment: false,
                stopped: false,
                relaunch_assignments: Vec::new(),
                recovery: Default::default(),
            }],
            ..PersistedState::default()
        };
        store.save(&s2).unwrap();

        assert_eq!(store.load().unwrap(), s2);
    }

    #[test]
    fn version_one_file_without_project_fields_loads() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        fs::write(&path, r#"{"version":1,"workspaces":[]}"#).unwrap();
        let loaded = StateStore::new(path).load().unwrap();
        assert!(loaded.recent_projects.is_empty());
        assert!(loaded.project_setups.is_empty());
    }

    #[test]
    fn startup_snapshot_rejects_non_regular_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.json");
        fs::create_dir(&path).unwrap();

        let error = StateStore::new(path.clone()).load().unwrap_err();

        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("regular file"), "{error}");
        assert!(path.is_dir());
    }

    fn sample_project_state() -> PersistedState {
        PersistedState {
            version: STATE_VERSION,
            workspaces: Vec::new(),
            recent_projects: vec![PersistedRecentProject {
                name: "alpha".to_string(),
                root_dir: PathBuf::from("/tmp/alpha"),
                canonical_root_dir: None,
                last_used: 1_700_000_000,
            }],
            project_setups: vec![PersistedProjectSetup {
                root_dir: PathBuf::from("/tmp/alpha"),
                assignments: vec![Assignment {
                    id: "a1".to_string(),
                    name: "Claude".to_string(),
                    role: PaneRole::Agent,
                    argv: vec!["claude".to_string()],
                }],
            }],
            workspace_setups: Vec::new(),
            retired_compose_projects: BTreeSet::from(["shared-legacy".to_string()]),
            project_order: Vec::new(),
        }
    }

    #[test]
    fn project_fields_round_trip() {
        let dir = tempdir().unwrap();
        let store = StateStore::new(dir.path().join("state.json"));
        let state = sample_project_state();
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap(), state);
    }

    #[test]
    fn new_file_loads_into_old_shape() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldState {
            version: u32,
            workspaces: Vec<PersistedWorkspace>,
        }
        let dir = tempdir().unwrap();
        let store = StateStore::new(dir.path().join("state.json"));
        store.save(&sample_project_state()).unwrap();
        let raw = fs::read_to_string(store.path()).unwrap();
        let old: OldState = serde_json::from_str(&raw).unwrap();
        assert_eq!(old.version, 1);
        assert!(old.workspaces.is_empty());
    }
}
