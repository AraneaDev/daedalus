use super::persistence::WorkspaceChange;
use super::{Registry, canonicalize};
use crate::isolation;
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
        let mut committed = false;
        let result = self
            .close_workspace_internal(
                workspace_id,
                WorkspaceCloseOptions {
                    compose_down,
                    worktree,
                    persist: true,
                },
                WorkspaceCleanupCommands::default(),
                &mut committed,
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
        let WorkspaceCloseOptions {
            compose_down,
            worktree,
            persist,
        } = options;
        let remove_worktree = worktree != WorktreeRemoval::Keep;
        let force_remove_worktree = worktree == WorktreeRemoval::Force;
        let create_guard = if remove_worktree || compose_down {
            Some(self.create_lock.clone().lock_owned().await)
        } else {
            None
        };
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let (root_dir, registered_root, project, remove_worktree) = {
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
                project,
                remove_worktree && !ws.worktree_removed,
            )
        };
        let cleanup_root = if remove_worktree || project.is_some() {
            self.validate_cleanup_root(
                workspace_id,
                root_dir,
                registered_root,
                remove_worktree.then_some(force_remove_worktree),
            )
            .await?
        } else {
            root_dir
        };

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
                ws.default_panes.record_drained(&handles);
            }
            handles
        };
        let had_panes = !handles.is_empty();
        *committed = had_panes;
        for handle in handles {
            self.stop_workspace_pane(&handle).await;
        }

        let (create_guard, _lifecycle) = if project.is_some() || remove_worktree {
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
                    if remove_worktree {
                        (commands.remove_worktree)(&cleanup_root, force_remove_worktree)
                            .map_err(map_worktree_error)?;
                        if let Some(ws) = workspaces.blocking_write().get_mut(&workspace_id) {
                            ws.worktree_removed = true;
                        }
                        cleaned = true;
                    }
                    Ok(())
                })();
                (result, cleaned, (create_guard, lifecycle))
            })
            .await
            .map_err(|error| {
                if *committed {
                    self.notify_membership();
                }
                ProtoError::Internal(format!("workspace cleanup task failed: {error}"))
            })?;
            *committed |= cleaned;
            if let Err(error) = result {
                if *committed {
                    self.notify_membership();
                }
                return Err(error);
            }
            guards
        } else {
            (create_guard, lifecycle)
        };
        // Cleanup has recorded its effects. Other registrations can proceed
        // while this workspace publishes its close and evicts cached state.
        drop(create_guard);

        if persist {
            if let Err(error) = self
                .commit_workspace_change(WorkspaceChange::Close(workspace_id))
                .await
            {
                if *committed {
                    self.notify_membership();
                    return Err(ProtoError::IoError(format!(
                        "Workspace cleanup completed and the registration was retained for retry. {error}"
                    )));
                }
                return Err(error);
            }
        } else {
            let workspace = self.workspaces.write().await.remove(&workspace_id);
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
        *committed = true;
        Ok(())
    }

    async fn validate_cleanup_root(
        &self,
        id: WorkspaceId,
        root_dir: PathBuf,
        registered_root: Option<PathBuf>,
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
            }
            Ok(target)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("workspace cleanup validation task failed: {error}")))?
    }

    /// Closes all active workspaces and their PTY panes during daemon shutdown
    /// without clearing persisted `state.json`.
    pub async fn close_all(&self) {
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

fn map_worktree_error(err: WorktreeError) -> ProtoError {
    match err {
        WorktreeError::PrimaryCheckout(_)
        | WorktreeError::NotAWorktree(_)
        | WorktreeError::LockedWorktree(_)
        | WorktreeError::DirtyWorktree(_) => ProtoError::InvalidRequest(err.to_string()),
        WorktreeError::GitFailed(_) => ProtoError::Internal(err.to_string()),
    }
}
