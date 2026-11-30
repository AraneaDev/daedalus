use daedalus_proto::{Assignment, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const STATE_VERSION: u32 = 1;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    pub root_dir: PathBuf,
    /// The canonical target verified when registering this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_checkout_root: Option<PathBuf>,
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
        }
    }
}

/// Atomic file-backed persistence store for daemon workspace state (`state.json`).
#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> io::Result<PersistedState> {
        Ok(self.load_snapshot()?.unwrap_or_default())
    }

    pub(crate) fn load_snapshot(&self) -> io::Result<Option<PersistedState>> {
        let contents = match fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };

        let state: PersistedState = serde_json::from_str(&contents).map_err(|e| {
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
        Ok(Some(state))
    }

    pub fn save(&self, state: &PersistedState) -> io::Result<()> {
        write_json_atomic(&self.path, state)
    }
}

pub(crate) fn write_json_atomic(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::other(format!("failed to serialize {}: {e}", path.display())))?;
    bytes.push(b'\n');
    write_bytes_atomic(path, &bytes)
}

pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        #[cfg_attr(not(unix), allow(unused_variables))]
        let created = !parent.exists();
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        if created {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.json"),
        std::process::id(),
        seq
    );
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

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

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{Assignment, PaneRole};
    use tempfile::tempdir;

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
                awaiting_checkout_target: false,
                slot_index: 0,
                manual_launch: false,
                agent_preset: Some("agy".to_string()),
                compose_project_name: Some("alpha".to_string()),
                compose_project_override: None,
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
        let entries: Vec<_> = fs::read_dir(&existing_parent)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["state.json"]);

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
                awaiting_checkout_target: false,
                slot_index: 0,
                manual_launch: false,
                agent_preset: None,
                compose_project_name: None,
                compose_project_override: Some("external".to_string()),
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
                awaiting_checkout_target: false,
                slot_index: 1,
                manual_launch: false,
                agent_preset: Some("claude".to_string()),
                compose_project_name: None,
                compose_project_override: None,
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
