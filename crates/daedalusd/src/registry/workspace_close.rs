use super::persistence::WorkspaceChange;
use super::{Registry, canonicalize};
use crate::agent_teams::worktrees::unbranched_commits;
use crate::isolation;
use crate::persistence::RegisteredWorktree;
use crate::worktree::{self, WorktreeError};
use daedalus_proto::{ProtoError, WorkspaceId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What closing a workspace does with its git worktree checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeRemoval {
    Keep,
    Remove,
    Force,
}

impl WorktreeRemoval {
    /// Maps the request flags, rejecting force without remove.
    pub(crate) fn from_flags(remove: bool, force: bool) -> Result<Self, ProtoError> {
        match (remove, force) {
            (false, true) => Err(ProtoError::InvalidRequest(
                "Force removal requires requesting worktree removal.".into(),
            )),
            (false, false) => Ok(Self::Keep),
            (true, false) => Ok(Self::Remove),
            (true, true) => Ok(Self::Force),
        }
    }
}

pub(super) struct WorkspaceCloseOptions {
    pub(super) compose_down: bool,
    pub(super) worktree: WorktreeRemoval,
    pub(super) persist: bool,
}

type ComposeDown = fn(&Path, &str, &HashMap<String, String>) -> Result<(), String>;

pub(super) struct WorkspaceCleanupCommands {
    pub(super) compose_down: ComposeDown,
    pub(super) remove_worktree: fn(&Path, bool) -> Result<(), WorktreeError>,
}

impl Default for WorkspaceCleanupCommands {
    fn default() -> Self {
        Self {
            compose_down: isolation::run_compose_down_with_env,
            remove_worktree: worktree::remove_worktree,
        }
    }
}

type CloseGuards = (
    Option<tokio::sync::OwnedMutexGuard<()>>,
    tokio::sync::OwnedMutexGuard<()>,
);

/// What a close must tear down, read under the workspace lock before any side effect.
struct CloseTarget {
    cleanup_root: PathBuf,
    registered_worktree: Option<RegisteredWorktree>,
    project: Option<(String, HashMap<String, String>)>,
    /// `Keep` when the checkout was already removed by an earlier attempt.
    worktree: WorktreeRemoval,
}

impl CloseTarget {
    fn needs_cleanup(&self) -> bool {
        self.project.is_some() || self.worktree != WorktreeRemoval::Keep
    }
}

impl Registry {
    pub async fn close_workspace(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
    ) -> Result<(), ProtoError> {
        self.close_workspace_tracked(workspace_id, compose_down, worktree)
            .await
            .0
    }

    pub(crate) async fn close_workspace_tracked(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
    ) -> (Result<(), ProtoError>, bool) {
        let registration = self.create_lock.clone().lock_owned().await;
        if let Err(error) = self
            .guard_primary_close(
                workspace_id,
                !compose_down && worktree == WorktreeRemoval::Keep,
            )
            .await
        {
            return (Err(error), false);
        }
        self.close_registered_workspace(workspace_id, compose_down, worktree, registration)
            .await
    }

    pub(super) async fn close_registered_workspace(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
        registration: tokio::sync::OwnedMutexGuard<()>,
    ) -> (Result<(), ProtoError>, bool) {
        let mut committed = false;
        let result = self
            .close_workspace_locked(
                workspace_id,
                WorkspaceCloseOptions {
                    compose_down,
                    worktree,
                    persist: true,
                },
                WorkspaceCleanupCommands::default(),
                &mut committed,
                Some(registration),
            )
            .await;
        (result, committed)
    }

    pub(super) async fn close_workspace_internal(
        &self,
        workspace_id: WorkspaceId,
        options: WorkspaceCloseOptions,
        commands: WorkspaceCleanupCommands,
        committed: &mut bool,
    ) -> Result<(), ProtoError> {
        let registration = if options.worktree != WorktreeRemoval::Keep || options.compose_down {
            Some(self.create_lock.clone().lock_owned().await)
        } else {
            None
        };
        self.close_workspace_locked(workspace_id, options, commands, committed, registration)
            .await
    }

    async fn close_workspace_locked(
        &self,
        workspace_id: WorkspaceId,
        options: WorkspaceCloseOptions,
        commands: WorkspaceCleanupCommands,
        committed: &mut bool,
        create_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<(), ProtoError> {
        let WorkspaceCloseOptions {
            compose_down,
            worktree,
            persist,
        } = options;
        let primary = persist && self.is_primary_workspace(workspace_id).await?;
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let target = self
            .snapshot_close_target(workspace_id, compose_down, worktree)
            .await?;
        self.drain_workspace_panes(workspace_id, persist, committed)
            .await?;

        let (create_guard, _lifecycle) = if target.needs_cleanup() {
            self.run_cleanup_steps(
                workspace_id,
                target,
                commands,
                (create_guard, lifecycle),
                committed,
            )
            .await?
        } else {
            (create_guard, lifecycle)
        };
        // Keep registrations frozen for a primary until the close is published.
        // For all other roots cleanup has recorded its effects and creation can resume.
        let _primary_registration = primary.then_some(create_guard);

        self.finish_close(workspace_id, persist, *committed).await?;
        *committed = true;
        self.forget_team_lock(workspace_id);
        Ok(())
    }

    /// Refuses a close that would be refused, without changing anything.
    pub(super) async fn validate_close(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
    ) -> Result<(), ProtoError> {
        self.snapshot_close_target(workspace_id, compose_down, worktree)
            .await
            .map(drop)
    }

    /// Reads what the close must tear down and validates the checkout it will touch.
    async fn snapshot_close_target(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        worktree: WorktreeRemoval,
    ) -> Result<CloseTarget, ProtoError> {
        let (root_dir, registered_root, registered_worktree, project, worktree) = {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let project = if compose_down {
                let reserved = self.retired_compose_projects.read().await;
                ws.compose_teardown_project(&reserved)?
                    .map(|project| (project, ws.injected_env.clone()))
            } else {
                None
            };
            (
                ws.root_dir.clone(),
                ws.registered_checkout_root.clone(),
                ws.registered_worktree.clone(),
                project,
                if ws.worktree_removed {
                    WorktreeRemoval::Keep
                } else {
                    worktree
                },
            )
        };
        let force_worktree_removal = match worktree {
            WorktreeRemoval::Keep => None,
            WorktreeRemoval::Remove => Some(false),
            WorktreeRemoval::Force => Some(true),
        };
        let cleanup_root = if force_worktree_removal.is_some() || project.is_some() {
            self.validate_cleanup_root(
                workspace_id,
                root_dir,
                registered_root,
                registered_worktree.clone(),
                force_worktree_removal,
            )
            .await?
        } else {
            root_dir
        };
        Ok(CloseTarget {
            cleanup_root,
            registered_worktree,
            project,
            worktree,
        })
    }

    /// Detaches and stops the workspace panes, marking the close committed when any existed.
    async fn drain_workspace_panes(
        &self,
        workspace_id: WorkspaceId,
        persist: bool,
        committed: &mut bool,
    ) -> Result<(), ProtoError> {
        // Keep the workspace and its slot reserved until cleanup succeeds. On failure,
        // clients can inspect the remaining record and retry with the same workspace ID.
        let handles: Vec<_> = {
            let mut workspaces = self.workspaces.write().await;
            let ws = workspaces
                .get_mut(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let mut panes = self.panes.write().await;
            let handles: Vec<_> = ws
                .pane_ids
                .drain(..)
                .filter_map(|id| panes.remove(&id))
                .collect();
            if persist {
                // Cleanup can still fail. Keep dormant entries until the
                // workspace itself has been successfully removed.
                for handle in &handles {
                    ws.recovery.capture_exit(handle);
                    ws.recovery.remove(handle.id());
                }
                ws.default_panes.record_drained(&handles);
            }
            handles
        };
        self.jobs.stop_workspace(workspace_id).await;
        let had_panes = !handles.is_empty();
        *committed = had_panes;
        if persist && had_panes {
            self.persist_state().await;
        }
        for handle in handles {
            self.stop_workspace_pane(&handle).await;
        }
        Ok(())
    }

    /// Runs Compose teardown and worktree removal off the async runtime,
    /// recording each completed step on the workspace before the next one.
    async fn run_cleanup_steps(
        &self,
        workspace_id: WorkspaceId,
        target: CloseTarget,
        commands: WorkspaceCleanupCommands,
        guards: CloseGuards,
        committed: &mut bool,
    ) -> Result<CloseGuards, ProtoError> {
        let CloseTarget {
            cleanup_root,
            registered_worktree,
            project,
            worktree,
        } = target;
        let workspaces = self.workspaces.clone();
        let (result, cleaned, guards) = tokio::task::spawn_blocking(move || {
            // Hold both guards if the blocking operation outlives its caller.
            let mut cleaned = false;
            let result = (|| {
                if let Some((project, environment)) = project {
                    (commands.compose_down)(&cleanup_root, &project, &environment).map_err(|error| {
                        ProtoError::IoError(format!(
                            "panes stopped; workspace retained for retry after Compose teardown failed: {error}"
                        ))
                    })?;
                    // Record each completed step before attempting another side effect.
                    if let Some(ws) = workspaces.blocking_write().get_mut(&workspace_id) {
                        ws.compose_removed = true;
                    }
                    cleaned = true;
                }
                if worktree != WorktreeRemoval::Keep {
                    // Pane shutdown or Compose teardown may have changed HEAD since preflight.
                    ensure_commits_saved(&cleanup_root)?;
                    RegisteredWorktree::verify(registered_worktree.as_ref(), &cleanup_root)?;
                    (commands.remove_worktree)(&cleanup_root, worktree == WorktreeRemoval::Force)
                        .map_err(map_worktree_error)?;
                    if let Some(ws) = workspaces.blocking_write().get_mut(&workspace_id) {
                        ws.worktree_removed = true;
                    }
                    cleaned = true;
                }
                Ok(())
            })();
            (result, cleaned, guards)
        })
        .await
        .map_err(|error| {
            self.notify_if_committed(*committed);
            ProtoError::Internal(format!("workspace cleanup task failed: {error}"))
        })?;
        *committed |= cleaned;
        if let Err(error) = result {
            self.notify_if_committed(*committed);
            return Err(error);
        }
        Ok(guards)
    }

    /// Publishes the close: persists it, or for a shutdown close evicts in-memory state only.
    async fn finish_close(
        &self,
        workspace_id: WorkspaceId,
        persist: bool,
        committed: bool,
    ) -> Result<(), ProtoError> {
        if persist {
            if let Err(error) = self
                .commit_workspace_change(WorkspaceChange::Close(workspace_id))
                .await
            {
                if committed {
                    self.notify_membership();
                    return Err(ProtoError::IoError(format!(
                        "Workspace cleanup completed and the registration was retained for retry. {error}"
                    )));
                }
                return Err(error);
            }
        } else {
            let workspace = self.workspaces.write().await.remove(&workspace_id);
            self.with_nudges(|nudges| nudges.forget(workspace_id));
            if let Some(workspace) = workspace {
                workspace.widget_commands.close();
                let store = self.workbench_store.clone();
                let _ =
                    tokio::task::spawn_blocking(move || store.evict_workspace(workspace_id)).await;
            }
            self.project_setups
                .write()
                .await
                .forget_workspace(workspace_id);
            self.notify_membership();
        }
        Ok(())
    }

    /// Tells clients membership changed when a failed close already had visible effects.
    fn notify_if_committed(&self, committed: bool) {
        if committed {
            self.notify_membership();
        }
    }

    async fn validate_cleanup_root(
        &self,
        id: WorkspaceId,
        root_dir: PathBuf,
        registered_root: Option<PathBuf>,
        registered_worktree: Option<RegisteredWorktree>,
        force_worktree_removal: Option<bool>,
    ) -> Result<PathBuf, ProtoError> {
        let advice = if force_worktree_removal.is_some() {
            "Close without removing the worktree."
        } else {
            "Close without Compose teardown."
        };
        let Some(registered_root) = registered_root else {
            return Err(ProtoError::InvalidRequest(format!(
                "Workspace has no recorded checkout target. {advice} Reopen the workspace to register its current directory."
            )));
        };
        let siblings = if force_worktree_removal.is_some() {
            // Registration stays locked through removal. A team start must publish
            // its pane under that same lock before we can inspect the checkout.
            if self.panes.read().await.values().any(|pane| {
                pane.agent_launch_dir
                    .as_deref()
                    .is_some_and(|dir| dir.starts_with(&registered_root))
                    && pane.workspace_id() != id
                    && pane.exit_status().is_none()
            }) {
                return Err(ProtoError::InvalidRequest(format!(
                    "An agent in another workspace uses this checkout. {advice}"
                )));
            }
            self.checkout_users(Some(id)).await
        } else {
            Vec::new()
        };
        tokio::task::spawn_blocking(move || {
            let target = canonicalize(&root_dir).map_err(|error| {
                if force_worktree_removal.is_some() {
                    map_worktree_error(WorktreeError::NotAWorktree(root_dir))
                } else {
                    ProtoError::InvalidRequest(format!(
                        "Cannot resolve the workspace directory for Compose teardown: {error}. {advice}"
                    ))
                }
            })?;
            if target != registered_root {
                return Err(ProtoError::InvalidRequest(format!(
                    "Workspace checkout target changed since registration. {advice}"
                )));
            }
            if let Some(force) = force_worktree_removal {
                if let Some(sibling) = siblings.iter().find(|sibling| sibling.uses(&target)) {
                    return Err(ProtoError::InvalidRequest(format!(
                        "Workspace {:?} also uses this checkout. Close without removing the worktree.",
                        sibling.name
                    )));
                }
                worktree::validate_worktree_removal(&target, force).map_err(map_worktree_error)?;
                RegisteredWorktree::verify(registered_worktree.as_ref(), &target)?;
                ensure_commits_saved(&target)?;
            }
            Ok(target)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("workspace cleanup validation task failed: {error}")))?
    }

    /// Closes all active workspaces and their PTY panes during daemon shutdown
    /// without clearing persisted `state.json`.
    pub async fn close_all(&self) {
        self.stop_automation().await;
        self.refresh_recovery().await;
        let ws_ids: Vec<WorkspaceId> = self.workspaces.read().await.keys().copied().collect();
        for id in ws_ids {
            let _ = self
                .close_workspace_internal(
                    id,
                    WorkspaceCloseOptions {
                        compose_down: false,
                        worktree: WorktreeRemoval::Keep,
                        persist: false,
                    },
                    WorkspaceCleanupCommands::default(),
                    &mut false,
                )
                .await;
        }
    }
}

/// Force permits discarding file changes. Ordinary close has no confirmation for losing commits.
fn ensure_commits_saved(path: &Path) -> Result<(), ProtoError> {
    let count = unbranched_commits(path).map_err(|error| {
        ProtoError::Internal(format!(
            "Cannot verify worktree commits before removal: {error}"
        ))
    })?;
    if count > 0 {
        return Err(ProtoError::InvalidRequest(
            "The detached HEAD has commits that no local branch contains. Create a branch at HEAD or close without removing the worktree.".into(),
        ));
    }
    Ok(())
}

fn map_worktree_error(err: WorktreeError) -> ProtoError {
    match err {
        WorktreeError::PrimaryCheckout(_)
        | WorktreeError::NotAWorktree(_)
        | WorktreeError::LockedWorktree(_)
        | WorktreeError::DirtyWorktree(_) => ProtoError::InvalidRequest(err.to_string()),
        WorktreeError::GitFailed(_) => ProtoError::Internal(err.to_string()),
    }
}
