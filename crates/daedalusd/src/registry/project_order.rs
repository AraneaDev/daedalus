//! The client-visible order of project groups in workspace lists.

use super::Registry;
use daedalus_proto::{ProtoError, ServerEvent, WorkspaceInfo};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Upper bound on stored repositories, so a client cannot grow the snapshot without limit.
pub(super) const MAX_PROJECT_ORDER: usize = 1024;

/// Where a workspace's project falls in the list. Variant order is the sort order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ProjectRank {
    /// The repository's position in the stored order.
    Ranked(usize),
    /// A repository the order does not mention, placed by its path.
    Unranked(PathBuf),
    /// A folder outside any repository.
    Detached,
}

pub(super) fn project_rank(repository: Option<&Path>, order: &[PathBuf]) -> ProjectRank {
    match repository {
        None => ProjectRank::Detached,
        Some(repository) => order
            .iter()
            .position(|entry| entry == repository)
            .map_or_else(
                || ProjectRank::Unranked(repository.to_path_buf()),
                ProjectRank::Ranked,
            ),
    }
}

/// A total sort key: project group first, then the workspace's slot, then stable tiebreaks.
pub(super) fn list_position(
    info: &WorkspaceInfo,
    order: &[PathBuf],
) -> (ProjectRank, u16, String, PathBuf, Uuid) {
    (
        project_rank(info.project.repository.as_deref(), order),
        info.slot_index,
        info.name.clone(),
        info.root_dir.clone(),
        info.id.0,
    )
}

/// Drops repeated repositories, keeping each at its first position.
pub(super) fn normalize_project_order(
    repositories: Vec<PathBuf>,
) -> Result<Vec<PathBuf>, ProtoError> {
    let mut seen = HashSet::new();
    let order: Vec<PathBuf> = repositories
        .into_iter()
        .filter(|repository| seen.insert(repository.clone()))
        .collect();
    if order.len() > MAX_PROJECT_ORDER {
        return Err(ProtoError::InvalidRequest(format!(
            "A project order holds at most {MAX_PROJECT_ORDER} repositories."
        )));
    }
    Ok(order)
}

impl Registry {
    /// Replaces the stored project order, saves it and tells clients to reload the list.
    pub(super) async fn set_project_order(
        &self,
        repositories: Vec<PathBuf>,
    ) -> Result<(), ProtoError> {
        let order = normalize_project_order(repositories)?;
        *self.project_order.write().await = order;
        self.persist_state().await;
        let _ = self.event_tx.send(ServerEvent::WorkspaceMembershipChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::StateStore;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::ServerEvent;
    use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
    use std::collections::HashMap;
    use std::path::Path;
    use tempfile::TempDir;
    use tokio::sync::broadcast;

    fn registry_at(runtime: &Path, state_path: PathBuf) -> Registry {
        #[cfg(windows)]
        let supervisor = Supervisor::with_mode(IsolationMode::WindowsProcessTree);
        #[cfg(not(windows))]
        let supervisor = Supervisor::with_mode(IsolationMode::PgidFallback);
        Registry::new_with_state_store(
            supervisor,
            ShellIntegration::prepare(runtime).unwrap(),
            broadcast::channel(64).0,
            Some(StateStore::new(state_path)),
        )
    }

    fn repository(base: &Path, name: &str) -> PathBuf {
        let dir = base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let out = std::process::Command::new("git")
            .current_dir(&dir)
            .args(["init", "-q", "-b", "main"])
            .output()
            .unwrap();
        assert!(out.status.success(), "git init: {out:?}");
        dir
    }

    async fn open(reg: &Registry, name: &str, dir: &Path) -> daedalus_proto::WorkspaceInfo {
        reg.create_workspace(name.to_string(), dir.to_path_buf(), HashMap::new())
            .await
            .unwrap()
    }

    fn names(list: &[daedalus_proto::WorkspaceInfo]) -> Vec<&str> {
        list.iter().map(|ws| ws.name.as_str()).collect()
    }

    #[test]
    fn ranked_projects_come_first_then_unranked_by_path_then_detached() {
        let order = [PathBuf::from("/src/zeta"), PathBuf::from("/src/alpha")];
        let mut ranks = [
            project_rank(None, &order),
            project_rank(Some(Path::new("/src/beta")), &order),
            project_rank(Some(Path::new("/src/alpha")), &order),
            project_rank(Some(Path::new("/src/aardvark")), &order),
            project_rank(Some(Path::new("/src/zeta")), &order),
        ];
        ranks.sort();
        assert_eq!(
            ranks,
            [
                ProjectRank::Ranked(0),
                ProjectRank::Ranked(1),
                ProjectRank::Unranked(PathBuf::from("/src/aardvark")),
                ProjectRank::Unranked(PathBuf::from("/src/beta")),
                ProjectRank::Detached,
            ]
        );
    }

    #[test]
    fn normalized_order_drops_duplicates_and_keeps_first_position() {
        let order = normalize_project_order(vec![
            PathBuf::from("/b"),
            PathBuf::from("/a"),
            PathBuf::from("/b"),
        ])
        .unwrap();
        assert_eq!(order, [PathBuf::from("/b"), PathBuf::from("/a")]);
        let too_long = (0..=MAX_PROJECT_ORDER)
            .map(|index| PathBuf::from(format!("/p{index}")))
            .collect();
        assert!(normalize_project_order(too_long).is_err());
    }

    #[tokio::test]
    async fn list_follows_the_project_order_and_survives_a_restart() {
        let tmp = TempDir::new().unwrap();
        let state_path = tmp.path().join("state.json");
        let reg = registry_at(tmp.path(), state_path.clone());
        let first = repository(tmp.path(), "first");
        let second = repository(tmp.path(), "second");
        let loose = tmp.path().join("loose");
        std::fs::create_dir_all(&loose).unwrap();
        open(&reg, "loose", &loose).await;
        open(&reg, "first", &first).await;
        open(&reg, "second", &second).await;
        // Unranked projects follow their repository path; folders without one go last.
        assert_eq!(
            names(&reg.list_workspaces().await),
            ["first", "second", "loose"]
        );

        let listed = reg.list_workspaces().await;
        let repo = |name: &str| {
            listed
                .iter()
                .find(|ws| ws.name == name)
                .and_then(|ws| ws.project.repository.clone())
                .unwrap()
        };
        let mut events = reg.subscribe_events();
        let (value, workspace, committed) = reg
            .execute_workspace_action(
                ActionRequest::SetProjectOrder {
                    repositories: vec![repo("second"), repo("first")],
                },
                None,
            )
            .await
            .unwrap();
        assert!(matches!(value, ActionValue::Rpc(reply)
            if *reply == daedalus_proto::ResponsePayload::Ok));
        assert_eq!(workspace, None);
        assert!(committed);
        assert_eq!(
            events.recv().await.unwrap(),
            ServerEvent::WorkspaceMembershipChanged
        );
        assert_eq!(
            names(&reg.list_workspaces().await),
            ["second", "first", "loose"]
        );

        let saved = StateStore::new(state_path.clone()).load().unwrap();
        assert_eq!(saved.project_order, [repo("second"), repo("first")]);
        let restarted = registry_at(tmp.path(), state_path);
        restarted.restore_persisted_workspaces().await.unwrap();
        assert_eq!(
            names(&restarted.list_workspaces().await),
            ["second", "first", "loose"]
        );
    }
}
