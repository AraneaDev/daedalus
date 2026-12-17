//! The worktrees teams leave behind, the team shapes the person saved, and closing a workspace
//! whose team still runs.

use super::{PaneId, message};
use crate::agent_teams::invalid;
use crate::agent_teams::store::TeamWorktree;
use crate::agent_teams::worktrees::{
    delete_branch as delete_team_branch, remove_team_worktree, status, unbranched_commits,
};
use crate::registry::{ProtoError, Registry, WorkspaceId, WorktreeRemoval};
use daedalus_proto::agent_bus::Request;
use daedalus_proto::agent_team::{
    KeptWorktree, Reply, ReviewedWorktree, TeamShape, WorktreeStatus, builtin_shapes,
};
use daedalus_proto::board_copy::ANOTHER_WORKSPACE_USES_IT;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::sync::OwnedMutexGuard;

/// How many changed paths a refusal names before it counts the rest.
const NAMED_CHANGES: usize = 5;

impl Registry {
    /// Every worktree a team made for this workspace's folder, as git sees it now. A record
    /// git no longer lists is forgotten; one git cannot read is listed with its error.
    pub(crate) async fn team_worktrees(&self, id: WorkspaceId) -> Result<Reply, ProtoError> {
        let root = self.team_workspace(id).await?.canonical_root;
        // Reading also prunes missing records. A new registration may reuse the same path.
        let _worktrees = self.worktree_lock(&root).await;
        let on_board = self.board_panes(id).await?;
        let worktrees = self
            .read_worktrees(&root, &on_board)
            .await?
            .into_iter()
            .map(|(_, status)| status)
            .collect();
        Ok(Reply::Worktrees { worktrees })
    }

    /// Removes one team worktree. Every check runs before anything is closed or removed, and
    /// again after the agent's terminal closed, since the agent may have written more by then.
    /// A forced removal happens only when the person confirmed every change there is.
    pub(crate) async fn team_worktree_remove(
        &self,
        id: WorkspaceId,
        path: PathBuf,
        removal: Removal,
    ) -> Result<Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        let root = self.team_workspace(id).await?.canonical_root;
        // No agent on this folder starts in any workspace while this one is checked and removed.
        let _worktrees = self.worktree_lock(&root).await;
        let Some(record) = self
            .team_store
            .worktrees(&root)
            .into_iter()
            .find(|record| record.path == path)
        else {
            return Err(invalid(format!(
                "{} is not a team worktree of this workspace.",
                path.display()
            )));
        };
        if removal
            .reviewed_worktree
            .as_ref()
            .is_some_and(|review| !matches_registration(review, &record))
        {
            return Err(invalid(
                "The worktree changed. Review it again before removing it.",
            ));
        }
        let agent = record.agent.clone();
        // The records of a folder are shared by every workspace open on it. A board that cannot
        // be read refuses the removal rather than risk one under a running agent.
        if self
            .board_names_elsewhere(id, &root)
            .await?
            .contains(&agent)
        {
            return Err(invalid(ANOTHER_WORKSPACE_USES_IT.to_owned()));
        }
        let board = self.agent_board(id).await?;
        let member = board
            .participants
            .iter()
            .find(|member| member.name == agent);
        if member.is_some() && !removal.close_agent {
            return Err(invalid(format!(
                "{agent} is still on the board. Confirm closing its terminal first."
            )));
        }
        let agent_pane = member.map(|member| member.pane);
        if removal.close_agent
            && let Some(reviewed) = removal
                .reviewed_worktree
                .as_ref()
                .and_then(|review| review.agent_pane)
            && agent_pane != Some(reviewed)
        {
            return Err(invalid(
                "The agent's terminal changed. Review it again before removing it.",
            ));
        }
        self.check_removal(&root, &record, agent_pane, &removal)
            .await?;
        let (registration, checkout) = self
            .guard_team_checkout(&record.path, agent_pane)
            .await
            .map_err(invalid)?;
        if let Some(member) = member {
            // Assignments and re-joins use this same lock. Check the exact pane
            // again because the board could have changed during the Git checks.
            let lifecycle = self.lock_workspace_lifecycle(id).await?;
            let (pane, lifecycle) = self
                .agent_bus
                .check_leave(id, agent.clone(), lifecycle)
                .await?;
            if pane != member.pane {
                return Err(invalid(
                    "The agent's terminal changed. Review it again before removing it.",
                ));
            }
            match self.close_pane_under_lifecycle(id, pane, &lifecycle).await {
                Ok(true) | Err(ProtoError::PaneNotFound(_)) => {}
                Ok(false) => {
                    return Err(invalid(format!(
                        "Could not confirm that the terminal of {agent} stopped."
                    )));
                }
                Err(error) => {
                    return Err(invalid(format!(
                        "The terminal of {agent} did not close: {}",
                        message(error)
                    )));
                }
            }
            if let Err(error) = self
                .agent_bus_locked(
                    id,
                    Request::Leave {
                        name: agent.clone(),
                    },
                    None,
                    lifecycle,
                )
                .await
            {
                return Err(invalid(format!(
                    "The terminal of {agent} was closed, but {agent} stays on the board: {}",
                    message(error)
                )));
            }
            self.check_agent_launch_dirs(&checkout, None)
                .await
                .map_err(invalid)?;
        }

        // Even with no terminal to close, registration may have blocked while files
        // or a detached HEAD changed. Only this read may authorize a forced removal.
        let (checked, tip) = self.check_removal(&root, &record, None, &removal).await?;
        let force = !checked.changes.is_empty();
        let (target, repo) = (record.clone(), root.clone());
        let removed = tokio::task::spawn_blocking(move || {
            let _registration = registration;
            remove_team_worktree(&repo, &target, force).map_err(Failed::Worktree)?;
            // The merge was checked above against the recorded base, which need not be the
            // branch the folder has checked out now, so git's own `-d` check does not apply.
            if removal.delete_branch {
                delete_team_branch(&repo, &target.branch, &tip).map_err(Failed::Branch)?;
            }
            Ok(())
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?;
        if let Err(Failed::Worktree(error)) = removed {
            return Err(invalid(format!(
                "The worktree for {agent} was not removed: {error}"
            )));
        }
        self.forget(&root, &record.path).await;
        if let Err(Failed::Branch(error)) = removed {
            return Err(invalid(format!(
                "The worktree for {agent} was removed. {error}"
            )));
        }
        Ok(Reply::Removed {
            removed: vec![record.path],
            kept: Vec::new(),
        })
    }

    /// Remove all clean: every worktree with no uncommitted changes and no commits beyond its
    /// base whose agent is off the board. Nothing is forced and branches are kept.
    pub(crate) async fn team_worktree_remove_clean(
        &self,
        id: WorkspaceId,
    ) -> Result<Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        let root = self.team_workspace(id).await?.canonical_root;
        // No agent on this folder starts in any workspace while the boards are read and the
        // worktrees removed.
        let _worktrees = self.worktree_lock(&root).await;
        let on_board = self.board_panes(id).await?;
        self.remove_clean(id, &root, &on_board, None).await
    }

    pub(crate) fn team_shapes(&self) -> Reply {
        Reply::Shapes {
            builtin: builtin_shapes(),
            saved: self.team_store.shapes(),
        }
    }

    pub(crate) async fn team_shape_save(&self, shape: TeamShape) -> Result<Reply, ProtoError> {
        self.team_store.save_shape(shape).await?;
        Ok(self.team_shapes())
    }

    pub(crate) async fn team_shape_delete(&self, name: &str) -> Result<Reply, ProtoError> {
        self.team_store.delete_shape(name).await?;
        Ok(self.team_shapes())
    }

    /// Closes a workspace the way every close does, stopping its team first. With
    /// `remove_clean`, the clean team worktrees of its folder go too once it is closed.
    pub(crate) async fn close_workspace_with_team(
        &self,
        id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
        remove_clean: bool,
        reviewed: Option<&[ReviewedWorktree]>,
    ) -> (Result<(), ProtoError>, bool) {
        // Taken before the close takes the lifecycle lock, and held so no team starts meanwhile.
        let _team = self.team_lock(id).await;
        // Freeze registration through publication. A link cannot appear after review.
        let registration = self.create_lock.clone().lock_owned().await;
        if let Err(error) = self
            .guard_primary_close(
                id,
                !compose_down && worktree == WorktreeRemoval::Keep && !remove_clean,
            )
            .await
        {
            return (Err(error), false);
        }
        // A close that would be refused must not stop the team first.
        if let Err(error) = self.validate_close(id, compose_down, worktree).await {
            return (Err(error), false);
        }
        let running = self
            .agent_board(id)
            .await
            .is_ok_and(|board| board.team.is_some());
        if running && let Err(error) = self.stop_team_locked(id).await {
            tracing::warn!(workspace = %id, %error, "Could not stop the team of a closing workspace");
        }
        let root = self
            .team_workspace(id)
            .await
            .ok()
            .map(|workspace| workspace.canonical_root);
        let (result, committed) = self
            .close_registered_workspace(id, compose_down, worktree, registration)
            .await;
        if result.is_ok()
            && remove_clean
            && let Some(root) = root
        {
            // The board went with the workspace, so no agent of it holds a worktree any more.
            let _worktrees = self.worktree_lock(&root).await;
            match self
                .remove_clean(id, &root, &HashMap::new(), reviewed)
                .await
            {
                Ok(Reply::Removed { kept, .. }) => {
                    for kept in kept {
                        tracing::info!(path = %kept.path.display(), reason = %kept.reason, "Kept a team worktree of a closed workspace");
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(workspace = %id, %error, "Could not remove the clean team worktrees of a closed workspace");
                }
            }
        }
        (result, committed)
    }

    /// Drops the team lock of a workspace that closed.
    pub(in crate::registry) fn forget_team_lock(&self, id: WorkspaceId) {
        self.team_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }

    /// Take registration after the folder lock, including when close has released its own
    /// registration guard. Move this guard into the blocking removal so cancellation is safe.
    async fn guard_team_checkout(
        &self,
        path: &Path,
        closing: Option<PaneId>,
    ) -> Result<(OwnedMutexGuard<()>, PathBuf), String> {
        let registration = self.create_lock.clone().lock_owned().await;
        let users = self.checkout_users(None).await;
        let path = path.to_owned();
        let checkout = tokio::task::spawn_blocking(move || {
            let checkout =
                crate::registry::canonicalize(&path).map_err(|error| error.to_string())?;
            if users.iter().any(|user| user.uses(&checkout)) {
                return Err(ANOTHER_WORKSPACE_USES_IT.to_owned());
            }
            Ok(checkout)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.check_agent_launch_dirs(&checkout, closing).await?;
        Ok((registration, checkout))
    }

    // Leaving the board does not stop the terminal. Registration prevents a new
    // agent launch from publishing a pane between this check and removal.
    async fn check_agent_launch_dirs(
        &self,
        checkout: &Path,
        closing: Option<PaneId>,
    ) -> Result<(), String> {
        if self.panes.read().await.iter().any(|(id, pane)| {
            Some(*id) != closing
                && pane.exit_status().is_none()
                && pane
                    .agent_launch_dir
                    .as_deref()
                    .is_some_and(|dir| dir.starts_with(checkout))
        }) {
            return Err("An active agent uses this worktree. Close its terminal first.".to_owned());
        }
        Ok(())
    }

    /// Removes the clean worktrees of `root` that workspace `id` may remove. The records of a
    /// folder are shared by every workspace open on it, so one whose agent is on another such
    /// workspace's board stays.
    async fn remove_clean(
        &self,
        id: WorkspaceId,
        root: &Path,
        on_board: &HashMap<String, PaneId>,
        reviewed: Option<&[ReviewedWorktree]>,
    ) -> Result<Reply, ProtoError> {
        let elsewhere = self.board_names_elsewhere(id, root).await?;
        let mut removed = Vec::new();
        let mut kept = Vec::new();
        for (record, listed) in self.read_worktrees(root, on_board).await? {
            // An omitted review preserves explicit folder-wide cleanup. An empty review removes nothing.
            // The board is gone after workspace close. Only the registration survives.
            if reviewed.is_some_and(|items| {
                !items
                    .iter()
                    .any(|review| matches_registration(review, &record))
            }) {
                continue;
            }
            let agent = &record.agent;
            let reason = if let Some(error) = listed.error {
                Some(error)
            } else if listed.agent_on_board {
                Some(format!("{agent} is still on the board."))
            } else if elsewhere.contains(agent) {
                Some(ANOTHER_WORKSPACE_USES_IT.to_owned())
            } else if let Some(reason) = keep_changes(&listed) {
                Some(reason)
            } else {
                match self.guard_team_checkout(&record.path, None).await {
                    Err(reason) => Some(reason),
                    Ok((registration, _)) => {
                        let target = record.clone();
                        let repo = root.to_owned();
                        tokio::task::spawn_blocking(move || {
                            let _registration = registration;
                            // Git permits removal of a clean detached HEAD, even when
                            // it gained a commit after the folder-wide scan.
                            let (current, _) = status(&repo, &target, None)?.ok_or_else(|| {
                                format!("{} is gone already.", target.path.display())
                            })?;
                            if let Some(reason) = keep_changes(&current) {
                                return Err(reason);
                            }
                            remove_team_worktree(&repo, &target, false)
                        })
                        .await
                        .map_err(|error| error.to_string())
                        .and_then(|result| result)
                        .err()
                        .map(|error| format!("The worktree for {agent} was not removed: {error}"))
                    }
                }
            };
            match reason {
                Some(reason) => kept.push(KeptWorktree {
                    path: record.path,
                    reason,
                }),
                None => {
                    self.forget(root, &record.path).await;
                    removed.push(record.path);
                }
            }
        }
        Ok(Reply::Removed { removed, kept })
    }

    /// The records for `root`, each with what git says about it now.
    async fn read_worktrees(
        &self,
        root: &Path,
        on_board: &HashMap<String, PaneId>,
    ) -> Result<Vec<(TeamWorktree, WorktreeStatus)>, ProtoError> {
        let records = self.team_store.worktrees(root);
        let repo = root.to_owned();
        let on_board = on_board.clone();
        let read = tokio::task::spawn_blocking(move || {
            records
                .into_iter()
                .map(|record| {
                    let here = on_board.get(&record.agent).copied();
                    let status = status(&repo, &record, here);
                    (record, here, status)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?;
        let mut listed = Vec::with_capacity(read.len());
        for (record, here, status) in read {
            match status {
                Ok(Some((status, _))) => listed.push((record, status)),
                Ok(None) => self.forget(root, &record.path).await,
                Err(error) => {
                    let status = unreadable(&record, here, error);
                    listed.push((record, status));
                }
            }
        }
        Ok(listed)
    }

    /// Reads the worktree again and refuses the removal when it would lose anything the
    /// person did not confirm.
    async fn check_removal(
        &self,
        root: &Path,
        record: &TeamWorktree,
        agent_pane: Option<PaneId>,
        removal: &Removal,
    ) -> Result<(WorktreeStatus, String), ProtoError> {
        let agent = &record.agent;
        let read = record.clone();
        let repo = root.to_owned();
        let status = tokio::task::spawn_blocking(move || status(&repo, &read, agent_pane))
            .await
            .map_err(|error| ProtoError::Internal(error.to_string()))?
            .map_err(|error| {
                invalid(format!(
                    "The worktree for {agent} could not be read: {error}"
                ))
            })?;
        let Some((status, tip)) = status else {
            self.forget(root, &record.path).await;
            return Err(invalid(format!(
                "The worktree for {agent} is gone already. It was taken off the list."
            )));
        };
        if let Some(refusal) =
            unconfirmed_changes(agent, &status.changes, &removal.confirmed_changes)
        {
            return Err(invalid(refusal));
        }
        // When deleting a branch, the clients confirm only that branch. A
        // separate request must confirm discarding detached commits.
        let discard_detached = removal.confirm_unmerged && !removal.delete_branch;
        if status.ahead > 0 && !discard_detached {
            let path = record.path.clone();
            let unbranched = tokio::task::spawn_blocking(move || unbranched_commits(&path))
                .await
                .map_err(|error| ProtoError::Internal(error.to_string()))?
                .map_err(|error| {
                    invalid(format!(
                        "The worktree for {agent} could not be read: {error}"
                    ))
                })?;
            if unbranched > 0 {
                let commits = match unbranched {
                    1 => "1 commit".to_owned(),
                    count => format!("{count} commits"),
                };
                return Err(invalid(format!(
                    "The worktree for {agent} has {commits} on no branch. Run `git branch saved-work HEAD` in the worktree with an unused branch name, then retry."
                )));
            }
        }
        if removal.delete_branch && !status.merged && !removal.confirm_unmerged {
            return Err(invalid(format!(
                "{} is not merged into {}. Confirm to delete it anyway.",
                status.branch, status.base_branch
            )));
        }
        Ok((status, tip))
    }

    async fn board_panes(&self, id: WorkspaceId) -> Result<HashMap<String, PaneId>, ProtoError> {
        Ok(self
            .agent_board(id)
            .await?
            .participants
            .into_iter()
            .map(|member| (member.name, member.pane))
            .collect())
    }

    /// Everyone on the board of another workspace open on the folder `root`.
    async fn board_names_elsewhere(
        &self,
        id: WorkspaceId,
        root: &Path,
    ) -> Result<HashSet<String>, ProtoError> {
        let others: Vec<WorkspaceId> = self
            .workspaces
            .read()
            .await
            .iter()
            .filter(|(other, workspace)| **other != id && workspace.canonical_root_dir == root)
            .map(|(other, _)| *other)
            .collect();
        let mut names = HashSet::new();
        for other in others {
            match self.board_panes(other).await {
                Ok(board) => names.extend(board.into_keys()),
                // A workspace that closed meanwhile holds nothing any more.
                Err(ProtoError::WorkspaceNotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(names)
    }

    async fn forget(&self, root: &Path, path: &Path) {
        if let Err(error) = self.team_store.forget_worktree(root, path).await {
            tracing::warn!(path = %path.display(), %error, "Could not forget a team worktree");
        }
    }
}

fn matches_registration(review: &ReviewedWorktree, record: &TeamWorktree) -> bool {
    review.registration_id == record.registration_id
        && review.created_at_ms == record.created_at_ms
        && review.path == record.path
        && review.branch == record.branch
        && review.base_branch == record.base_branch
        && review.agent == record.agent
}

fn keep_changes(status: &WorktreeStatus) -> Option<String> {
    let agent = &status.agent;
    if status.uncommitted > 0 {
        Some(format!("The worktree for {agent} has uncommitted changes."))
    } else if status.ahead > 0 {
        Some(format!(
            "The worktree for {agent} has commits that are not in {}.",
            status.base_branch
        ))
    } else {
        None
    }
}

/// The step of a removal that failed.
enum Failed {
    Worktree(String),
    Branch(String),
}

/// What the person confirmed for one removal.
pub(crate) struct Removal {
    pub(crate) reviewed_worktree: Option<ReviewedWorktree>,
    pub(crate) confirmed_changes: Vec<String>,
    pub(crate) close_agent: bool,
    pub(crate) delete_branch: bool,
    pub(crate) confirm_unmerged: bool,
}

/// The refusal for changes the confirmation did not name, or `None` when it named them all.
/// Paths the person has not seen are named first, so the refusal always shows them.
fn unconfirmed_changes(agent: &str, changes: &[String], confirmed: &[String]) -> Option<String> {
    let seen = |path: &String| confirmed.contains(path);
    if changes.iter().all(seen) {
        return None;
    }
    let indices = 0..changes.len();
    let mut named: Vec<usize> = indices
        .clone()
        .filter(|&index| !seen(&changes[index]))
        .take(NAMED_CHANGES)
        .collect();
    let room = NAMED_CHANGES - named.len();
    named.extend(indices.filter(|&index| seen(&changes[index])).take(room));
    named.sort_unstable();
    let list = named
        .iter()
        .map(|&index| changes[index].as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let more = match changes.len() - named.len() {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    Some(format!(
        "The worktree for {agent} has uncommitted changes: {list}{more}. Confirm to remove them."
    ))
}

/// A listed worktree git could not read: its error, and counts that claim nothing.
fn unreadable(record: &TeamWorktree, agent_pane: Option<PaneId>, error: String) -> WorktreeStatus {
    WorktreeStatus {
        registration_id: record.registration_id,
        created_at_ms: record.created_at_ms,
        path: record.path.clone(),
        branch: record.branch.clone(),
        base_branch: record.base_branch.clone(),
        agent: record.agent.clone(),
        agent_on_board: agent_pane.is_some(),
        agent_pane,
        uncommitted: 0,
        changes: Vec::new(),
        ahead: 0,
        merged: false,
        error: Some(error),
    }
}
