//! Saved team shapes and the worktrees teams left behind, kept in `agent-teams.json`.

use super::invalid;
use crate::persistence;
use daedalus_proto::ProtoError;
use daedalus_proto::agent_team::{TeamShape, builtin_shapes, check_shape_name, validate_rows};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One worktree a team created. Kept after the team is stopped, until it is removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TeamWorktree {
    pub(crate) path: PathBuf,
    /// Linked Git registrations can reuse both the directory and the branch.
    #[serde(default)]
    pub(crate) registration_id: Option<uuid::Uuid>,
    pub(crate) branch: String,
    pub(crate) base_branch: String,
    pub(crate) agent: String,
    #[serde(default)]
    pub(crate) created_at_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    shapes: Vec<TeamShape>,
    /// Keyed by the workspace's canonical root directory.
    #[serde(default)]
    worktrees: BTreeMap<String, Vec<TeamWorktree>>,
}

/// With no path the store lives in memory only.
pub(crate) struct TeamsStore {
    path: Option<PathBuf>,
    data: Mutex<Data>,
    /// Set when the file exists but could not be read: every write is refused with this
    /// message, so the person's shapes and records are never replaced by an empty store.
    unreadable: Option<String>,
}

fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis())
}

/// What loading the file found: the data, or why writes must be refused.
fn load(path: &Path) -> Result<Data, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Data::default()),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "cannot read agent-teams.json; agent teams are not saved until it can be read");
            return Err(format!(
                "Agent teams are not saved because agent-teams.json could not be read ({error}). Fix {} and restart the daemon.",
                path.display()
            ));
        }
    };
    let error = match serde_json::from_slice(&bytes) {
        Ok(data) => return Ok(data),
        Err(error) => error,
    };
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".corrupt-{}", unix_ms()));
    let aside = PathBuf::from(aside);
    match std::fs::rename(path, &aside) {
        Ok(()) => {
            tracing::warn!(path = %path.display(), aside = %aside.display(), %error, "agent-teams.json is not valid; moved it aside and started with no saved shapes or worktree records");
            Ok(Data::default())
        }
        Err(rename_error) => {
            tracing::warn!(path = %path.display(), %error, %rename_error, "agent-teams.json is not valid and could not be moved aside; agent teams are not saved");
            Err(format!(
                "Agent teams are not saved because agent-teams.json could not be read ({error}). Fix {} and restart the daemon.",
                path.display()
            ))
        }
    }
}

impl TeamsStore {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        let (data, unreadable) = match path.as_deref().map(load) {
            None => (Data::default(), None),
            Some(Ok(data)) => (data, None),
            Some(Err(message)) => (Data::default(), Some(message)),
        };
        Self {
            path,
            data: Mutex::new(data),
            unreadable,
        }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Applies `change` and writes the result; the change is dropped when the write fails.
    fn update(
        &self,
        change: impl FnOnce(&mut Data) -> Result<(), ProtoError>,
    ) -> Result<(), ProtoError> {
        if let Some(message) = &self.unreadable {
            return Err(ProtoError::IoError(message.clone()));
        }
        let mut guard = self.data();
        let mut next = Data {
            shapes: guard.shapes.clone(),
            worktrees: guard.worktrees.clone(),
        };
        change(&mut next)?;
        if let Some(path) = &self.path {
            persistence::write_json_atomic(path, &next).map_err(|error| {
                ProtoError::IoError(format!("Could not save agent teams: {error}"))
            })?;
        }
        *guard = next;
        Ok(())
    }

    /// The shapes the person saved, not the built-in ones.
    pub(crate) fn shapes(&self) -> Vec<TeamShape> {
        self.data().shapes.clone()
    }

    pub(crate) fn save_shape(&self, shape: TeamShape) -> Result<(), ProtoError> {
        let name = shape.name.trim().to_string();
        check_shape_name(&name).map_err(ProtoError::InvalidRequest)?;
        if builtin_shapes()
            .iter()
            .any(|builtin| builtin.name.eq_ignore_ascii_case(&name))
        {
            return Err(invalid(
                "Built-in shapes cannot be replaced. Save under another name.",
            ));
        }
        validate_rows(&shape.rows).map_err(ProtoError::InvalidRequest)?;
        let shape = TeamShape { name, ..shape };
        self.update(|data| {
            match data
                .shapes
                .iter_mut()
                .find(|saved| saved.name == shape.name)
            {
                Some(saved) => *saved = shape,
                None => data.shapes.push(shape),
            }
            Ok(())
        })
    }

    pub(crate) fn delete_shape(&self, name: &str) -> Result<(), ProtoError> {
        // Saved names are trimmed, so the name to delete is too.
        let name = name.trim();
        self.update(|data| {
            let before = data.shapes.len();
            data.shapes.retain(|saved| saved.name != name);
            if data.shapes.len() == before {
                return Err(invalid(format!(
                    "There is no saved shape named \"{name}\"."
                )));
            }
            Ok(())
        })
    }

    pub(crate) fn worktrees(&self, root: &Path) -> Vec<TeamWorktree> {
        self.data()
            .worktrees
            .get(&key(root))
            .cloned()
            .unwrap_or_default()
    }

    /// Records a worktree, replacing an earlier record for the same path.
    pub(crate) fn record_worktree(
        &self,
        root: &Path,
        record: TeamWorktree,
    ) -> Result<(), ProtoError> {
        self.update(|data| {
            let records = data.worktrees.entry(key(root)).or_default();
            records.retain(|existing| existing.path != record.path);
            records.push(record);
            Ok(())
        })
    }

    pub(crate) fn forget_worktree(&self, root: &Path, path: &Path) -> Result<(), ProtoError> {
        self.update(|data| {
            if let Some(records) = data.worktrees.get_mut(&key(root)) {
                records.retain(|existing| existing.path != path);
                if records.is_empty() {
                    data.worktrees.remove(&key(root));
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_team::{AgentClient, Permissions, Place, RoleRow};

    fn shape(name: &str) -> TeamShape {
        TeamShape {
            name: name.into(),
            rows: vec![RoleRow {
                role: "Lead".into(),
                client: AgentClient::Claude,
                model: None,
                count: 1,
                place: Place::Shared,
                permissions: Permissions::ClientDefault,
                orchestrator: true,
            }],
        }
    }

    fn record(path: &str) -> TeamWorktree {
        TeamWorktree {
            path: PathBuf::from(path),
            registration_id: None,
            branch: "team/builder-1".into(),
            base_branch: "main".into(),
            agent: "builder-1".into(),
            created_at_ms: 7,
        }
    }

    #[test]
    fn shapes_and_worktree_records_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        let root = Path::new("/work/project");
        let store = TeamsStore::new(Some(file.clone()));
        store.save_shape(shape("Mine")).unwrap();
        store.record_worktree(root, record("/wt/a")).unwrap();
        store.record_worktree(root, record("/wt/b")).unwrap();
        store
            .record_worktree(Path::new("/other"), record("/wt/c"))
            .unwrap();
        store.forget_worktree(root, Path::new("/wt/a")).unwrap();

        let reloaded = TeamsStore::new(Some(file.clone()));
        assert_eq!(reloaded.shapes(), vec![shape("Mine")]);
        assert_eq!(reloaded.worktrees(root), vec![record("/wt/b")]);
        assert_eq!(
            reloaded.worktrees(Path::new("/other")),
            vec![record("/wt/c")]
        );
        reloaded.delete_shape("Mine").unwrap();
        assert!(TeamsStore::new(Some(file)).shapes().is_empty());
        assert!(reloaded.delete_shape("Mine").is_err());
    }

    #[test]
    fn a_failed_write_leaves_the_store_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("state");
        std::fs::create_dir(&parent).unwrap();
        let file = parent.join("agent-teams.json");
        let root = Path::new("/work/project");
        let store = TeamsStore::new(Some(file));
        store.save_shape(shape("Mine")).unwrap();
        store.record_worktree(root, record("/wt/a")).unwrap();

        // A file where the folder was makes every later write fail.
        std::fs::remove_dir_all(&parent).unwrap();
        std::fs::write(&parent, b"").unwrap();
        assert!(matches!(
            store.save_shape(shape("Other")),
            Err(ProtoError::IoError(_))
        ));
        assert!(store.record_worktree(root, record("/wt/b")).is_err());
        assert!(store.forget_worktree(root, Path::new("/wt/a")).is_err());
        assert!(store.delete_shape("Mine").is_err());
        assert_eq!(store.shapes(), vec![shape("Mine")]);
        assert_eq!(store.worktrees(root), vec![record("/wt/a")]);
    }

    #[test]
    fn a_record_for_the_same_path_replaces_the_earlier_one() {
        let store = TeamsStore::new(None);
        let root = Path::new("/work/project");
        store.record_worktree(root, record("/wt/a")).unwrap();
        store.record_worktree(root, record("/wt/b")).unwrap();
        let again = TeamWorktree {
            agent: "builder-2".into(),
            created_at_ms: 9,
            ..record("/wt/a")
        };
        store.record_worktree(root, again.clone()).unwrap();
        assert_eq!(store.worktrees(root), vec![record("/wt/b"), again]);
    }

    #[test]
    fn a_shape_is_deleted_by_its_trimmed_name() {
        let store = TeamsStore::new(None);
        store.save_shape(shape("  Mine ")).unwrap();
        assert_eq!(store.shapes(), vec![shape("Mine")]);
        store.delete_shape(" Mine  ").unwrap();
        assert!(store.shapes().is_empty());
    }

    #[test]
    fn a_builtin_shape_name_cannot_be_saved_over() {
        let store = TeamsStore::new(None);
        let builtin = builtin_shapes().remove(0);
        let error = store.save_shape(shape(&builtin.name)).unwrap_err();
        assert_eq!(
            error,
            ProtoError::InvalidRequest(
                "Built-in shapes cannot be replaced. Save under another name.".into()
            )
        );
        assert!(
            store
                .save_shape(shape(&builtin.name.to_uppercase()))
                .is_err()
        );
        let mut empty = shape("Empty");
        empty.rows.clear();
        assert!(store.save_shape(empty).is_err());
        assert!(store.shapes().is_empty());
    }

    #[test]
    fn an_over_long_shape_name_is_refused_on_save_and_kept_on_load() {
        let long = "x".repeat(65);
        let store = TeamsStore::new(None);
        assert_eq!(
            store.save_shape(shape(&long)).unwrap_err(),
            ProtoError::InvalidRequest("A shape name has at most 64 characters.".into())
        );
        store.save_shape(shape(&"x".repeat(64))).unwrap();

        // A shape saved before the limit, or written by hand, is never erased by the store:
        // it loads, and a save of another shape writes it back unchanged.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        let data = serde_json::json!({ "shapes": [shape("Mine"), shape(&long)], "worktrees": {} });
        std::fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
        let loaded = TeamsStore::new(Some(file.clone()));
        assert_eq!(loaded.shapes(), vec![shape("Mine"), shape(&long)]);
        loaded.save_shape(shape("Other")).unwrap();
        assert_eq!(
            TeamsStore::new(Some(file)).shapes(),
            vec![shape("Mine"), shape(&long), shape("Other")]
        );
    }

    #[test]
    fn a_corrupt_file_is_moved_aside_before_anything_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        std::fs::write(&file, b"{ not json").unwrap();
        let store = TeamsStore::new(Some(file.clone()));
        assert!(store.shapes().is_empty());
        let aside: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("agent-teams.json.corrupt-"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert_eq!(
            std::fs::read(dir.path().join(&aside[0])).unwrap(),
            b"{ not json"
        );
        store.save_shape(shape("Mine")).unwrap();
        assert_eq!(TeamsStore::new(Some(file)).shapes(), vec![shape("Mine")]);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in place of the file fails to read with an error other than NotFound.
        let file = dir.path().join("agent-teams.json");
        std::fs::create_dir(&file).unwrap();
        let store = TeamsStore::new(Some(file.clone()));
        let error = store.save_shape(shape("Mine")).unwrap_err();
        let ProtoError::IoError(message) = error else {
            panic!("expected an I/O refusal, got {error:?}");
        };
        assert!(
            message.starts_with(
                "Agent teams are not saved because agent-teams.json could not be read"
            ),
            "{message}"
        );
        assert!(
            store
                .record_worktree(Path::new("/r"), record("/wt/a"))
                .is_err()
        );
        assert!(
            store
                .forget_worktree(Path::new("/r"), Path::new("/wt/a"))
                .is_err()
        );
        assert!(store.shapes().is_empty());
        assert!(file.is_dir());
    }
}
