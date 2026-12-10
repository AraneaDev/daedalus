//! Saved team shapes and the worktrees teams left behind, kept in `agent-teams.json`.

use crate::persistence;
use daedalus_proto::ProtoError;
use daedalus_proto::agent_team::{TeamShape, builtin_shapes, validate_rows};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One worktree a team created. Kept after the team is stopped, until it is removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TeamWorktree {
    pub(crate) path: PathBuf,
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
}

fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

#[allow(dead_code, reason = "the worktree and shape actions use this next")]
fn invalid(message: &str) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}

impl TeamsStore {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        let data = path
            .as_deref()
            .and_then(|path| match std::fs::read(path) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map_err(|error| {
                        tracing::warn!(path = %path.display(), %error, "ignoring unreadable agent-teams.json");
                    })
                    .ok(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "cannot read agent-teams.json");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            path,
            data: Mutex::new(data),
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
    #[allow(dead_code, reason = "the worktree and shape actions use this next")]
    pub(crate) fn shapes(&self) -> Vec<TeamShape> {
        self.data().shapes.clone()
    }

    #[allow(dead_code, reason = "the worktree and shape actions use this next")]
    pub(crate) fn save_shape(&self, shape: TeamShape) -> Result<(), ProtoError> {
        let name = shape.name.trim().to_string();
        if name.is_empty() {
            return Err(invalid("Give the shape a name."));
        }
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

    #[allow(dead_code, reason = "the worktree and shape actions use this next")]
    pub(crate) fn delete_shape(&self, name: &str) -> Result<(), ProtoError> {
        self.update(|data| {
            let before = data.shapes.len();
            data.shapes.retain(|saved| saved.name != name);
            if data.shapes.len() == before {
                return Err(ProtoError::InvalidRequest(format!(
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
}
