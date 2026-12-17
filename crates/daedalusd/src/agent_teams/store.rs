//! Saved team shapes and the worktrees teams left behind, kept in `agent-teams.json`.

use super::invalid;
use crate::persistence;
use daedalus_proto::ProtoError;
use daedalus_proto::agent_team::{TeamShape, builtin_shapes, check_shape_name, validate_rows};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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

#[derive(Clone, Default, Serialize, Deserialize)]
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
    data: Arc<Mutex<Data>>,
    writer: Arc<tokio::sync::Mutex<()>>,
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
            data: Arc::new(Mutex::new(data)),
            writer: Arc::default(),
            unreadable,
        }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Applies `change` and writes the result; the change is dropped when the write fails.
    async fn update(
        &self,
        change: impl FnOnce(&mut Data) -> Result<(), ProtoError>,
    ) -> Result<(), ProtoError> {
        if let Some(message) = &self.unreadable {
            return Err(ProtoError::IoError(message.clone()));
        }
        let writer = self.writer.clone().lock_owned().await;
        let mut next = self.data().clone();
        change(&mut next)?;
        let Some(path) = self.path.clone() else {
            *self.data() = next;
            return Ok(());
        };

        // Keep ownership of the writer through publication even if the caller is
        // cancelled. Readers keep seeing the last successful save during disk I/O.
        let data = self.data.clone();
        tokio::task::spawn_blocking(move || {
            let _writer = writer;
            persistence::write_json_atomic(&path, &next).map_err(|error| {
                ProtoError::IoError(format!("Could not save agent teams: {error}"))
            })?;
            *data.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
            Ok(())
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    /// The shapes the person saved, not the built-in ones.
    pub(crate) fn shapes(&self) -> Vec<TeamShape> {
        self.data().shapes.clone()
    }

    pub(crate) async fn save_shape(&self, shape: TeamShape) -> Result<(), ProtoError> {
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
        .await
    }

    pub(crate) async fn delete_shape(&self, name: &str) -> Result<(), ProtoError> {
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
        .await
    }

    pub(crate) fn worktrees(&self, root: &Path) -> Vec<TeamWorktree> {
        self.data()
            .worktrees
            .get(&key(root))
            .cloned()
            .unwrap_or_default()
    }

    /// Records a worktree, replacing an earlier record for the same path.
    pub(crate) async fn record_worktree(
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
        .await
    }

    pub(crate) async fn forget_worktree(&self, root: &Path, path: &Path) -> Result<(), ProtoError> {
        self.update(|data| {
            if let Some(records) = data.worktrees.get_mut(&key(root)) {
                records.retain(|existing| existing.path != path);
                if records.is_empty() {
                    data.worktrees.remove(&key(root));
                }
            }
            Ok(())
        })
        .await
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
    fn cancelled_save_still_publishes_before_the_next_writer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        let store = TeamsStore::new(Some(file.clone()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            // Occupy the only blocking thread so the save stays queued until released.
            let (release, wait) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || wait.recv());
            tokio::select! {
                biased;
                result = store.save_shape(shape("First")) => panic!("unexpected save: {result:?}"),
                () = std::future::ready(()) => {}
            }
            assert!(store.writer.try_lock().is_err());
            assert!(store.data.try_lock().unwrap().shapes.is_empty());
            release.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            store.save_shape(shape("Second")).await.unwrap();
        });
        let expected = vec![shape("First"), shape("Second")];
        assert_eq!(store.shapes(), expected);
        assert_eq!(TeamsStore::new(Some(file)).shapes(), expected);
    }

    #[tokio::test]
    async fn shapes_and_worktree_records_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        let root = Path::new("/work/project");
        let store = TeamsStore::new(Some(file.clone()));
        store.save_shape(shape("Mine")).await.unwrap();
        store.record_worktree(root, record("/wt/a")).await.unwrap();
        store.record_worktree(root, record("/wt/b")).await.unwrap();
        store
            .record_worktree(Path::new("/other"), record("/wt/c"))
            .await
            .unwrap();
        store
            .forget_worktree(root, Path::new("/wt/a"))
            .await
            .unwrap();

        let reloaded = TeamsStore::new(Some(file.clone()));
        assert_eq!(reloaded.shapes(), vec![shape("Mine")]);
        assert_eq!(reloaded.worktrees(root), vec![record("/wt/b")]);
        assert_eq!(
            reloaded.worktrees(Path::new("/other")),
            vec![record("/wt/c")]
        );
        reloaded.delete_shape("Mine").await.unwrap();
        assert!(TeamsStore::new(Some(file)).shapes().is_empty());
        assert!(reloaded.delete_shape("Mine").await.is_err());
    }

    #[tokio::test]
    async fn a_failed_write_leaves_the_store_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("state");
        std::fs::create_dir(&parent).unwrap();
        let file = parent.join("agent-teams.json");
        let root = Path::new("/work/project");
        let store = TeamsStore::new(Some(file));
        store.save_shape(shape("Mine")).await.unwrap();
        store.record_worktree(root, record("/wt/a")).await.unwrap();

        // A file where the folder was makes every later write fail.
        std::fs::remove_dir_all(&parent).unwrap();
        std::fs::write(&parent, b"").unwrap();
        assert!(matches!(
            store.save_shape(shape("Other")).await,
            Err(ProtoError::IoError(_))
        ));
        assert!(store.record_worktree(root, record("/wt/b")).await.is_err());
        assert!(
            store
                .forget_worktree(root, Path::new("/wt/a"))
                .await
                .is_err()
        );
        assert!(store.delete_shape("Mine").await.is_err());
        assert_eq!(store.shapes(), vec![shape("Mine")]);
        assert_eq!(store.worktrees(root), vec![record("/wt/a")]);
    }

    #[tokio::test]
    async fn a_record_for_the_same_path_replaces_the_earlier_one() {
        let store = TeamsStore::new(None);
        let root = Path::new("/work/project");
        store.record_worktree(root, record("/wt/a")).await.unwrap();
        store.record_worktree(root, record("/wt/b")).await.unwrap();
        let again = TeamWorktree {
            agent: "builder-2".into(),
            created_at_ms: 9,
            ..record("/wt/a")
        };
        store.record_worktree(root, again.clone()).await.unwrap();
        assert_eq!(store.worktrees(root), vec![record("/wt/b"), again]);
    }

    #[tokio::test]
    async fn a_shape_is_deleted_by_its_trimmed_name() {
        let store = TeamsStore::new(None);
        store.save_shape(shape("  Mine ")).await.unwrap();
        assert_eq!(store.shapes(), vec![shape("Mine")]);
        store.delete_shape(" Mine  ").await.unwrap();
        assert!(store.shapes().is_empty());
    }

    #[tokio::test]
    async fn a_builtin_shape_name_cannot_be_saved_over() {
        let store = TeamsStore::new(None);
        let builtin = builtin_shapes().remove(0);
        let error = store.save_shape(shape(&builtin.name)).await.unwrap_err();
        assert_eq!(
            error,
            ProtoError::InvalidRequest(
                "Built-in shapes cannot be replaced. Save under another name.".into()
            )
        );
        assert!(
            store
                .save_shape(shape(&builtin.name.to_uppercase()))
                .await
                .is_err()
        );
        let mut empty = shape("Empty");
        empty.rows.clear();
        assert!(store.save_shape(empty).await.is_err());
        assert!(store.shapes().is_empty());
    }

    #[tokio::test]
    async fn an_over_long_shape_name_is_refused_on_save_and_kept_on_load() {
        let long = "x".repeat(65);
        let store = TeamsStore::new(None);
        assert_eq!(
            store.save_shape(shape(&long)).await.unwrap_err(),
            ProtoError::InvalidRequest("A shape name has at most 64 characters.".into())
        );
        store.save_shape(shape(&"x".repeat(64))).await.unwrap();

        // A shape saved before the limit, or written by hand, is never erased by the store:
        // it loads, and a save of another shape writes it back unchanged.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agent-teams.json");
        let data = serde_json::json!({ "shapes": [shape("Mine"), shape(&long)], "worktrees": {} });
        std::fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
        let loaded = TeamsStore::new(Some(file.clone()));
        assert_eq!(loaded.shapes(), vec![shape("Mine"), shape(&long)]);
        loaded.save_shape(shape("Other")).await.unwrap();
        assert_eq!(
            TeamsStore::new(Some(file)).shapes(),
            vec![shape("Mine"), shape(&long), shape("Other")]
        );
    }

    #[tokio::test]
    async fn a_corrupt_file_is_moved_aside_before_anything_is_saved() {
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
        store.save_shape(shape("Mine")).await.unwrap();
        assert_eq!(TeamsStore::new(Some(file)).shapes(), vec![shape("Mine")]);
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_read_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in place of the file fails to read with an error other than NotFound.
        let file = dir.path().join("agent-teams.json");
        std::fs::create_dir(&file).unwrap();
        let store = TeamsStore::new(Some(file.clone()));
        let error = store.save_shape(shape("Mine")).await.unwrap_err();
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
                .await
                .is_err()
        );
        assert!(
            store
                .forget_worktree(Path::new("/r"), Path::new("/wt/a"))
                .await
                .is_err()
        );
        assert!(store.shapes().is_empty());
        assert!(file.is_dir());
    }
}
