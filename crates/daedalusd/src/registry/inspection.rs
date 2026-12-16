use super::{Registry, WorkspaceRecord};
use crate::pane_actor::PaneHandle;
use crate::worktree;
use daedalus_proto::{FailureTrace, PaneId, PaneRole, ProtoError, WorkspaceId, WorkspaceInfo};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

impl Registry {
    pub async fn list_workspaces(&self) -> Vec<WorkspaceInfo> {
        let mut snapshot: Vec<(WorkspaceInfo, Vec<PaneHandle>)> = {
            let ws_map = self.workspaces.read().await;
            let pane_map = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            ws_map
                .values()
                .map(|ws| ws.snapshot_handles(&pane_map, &reserved))
                .collect()
        };

        let order = self.project_order.read().await;
        snapshot.sort_by_cached_key(|(info, _)| super::project_order::list_position(info, &order));
        drop(order);

        let mut out = Vec::with_capacity(snapshot.len());
        for (info, handles) in snapshot {
            let mut info = Self::with_pane_summaries(info, handles).await;
            self.attach_project_setup(&mut info).await;
            out.push(info);
        }
        out
    }

    pub async fn workspace_for_directory(
        &self,
        root_dir: PathBuf,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let canonical = Self::canonicalize_target(None, Some(&root_dir)).await;
        let (info, handles) = {
            let workspaces = self.workspaces.read().await;
            let id = Self::resolve_workspace_in_map(
                &workspaces,
                None,
                Some(&root_dir),
                canonical.as_deref(),
            )?;
            let ws = &workspaces[&id];
            let panes = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            ws.snapshot_handles(&panes, &reserved)
        };
        let mut info = Self::with_pane_summaries(info, handles).await;
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    pub(super) async fn with_pane_summaries(
        mut info: WorkspaceInfo,
        handles: Vec<PaneHandle>,
    ) -> WorkspaceInfo {
        for handle in handles {
            if let Ok(mut summary) = handle.summary().await {
                // Membership was captured under the registry read lock. A move can
                // commit while the actor is answering this older snapshot.
                summary.workspace_id = info.id;
                info.panes.push(summary);
            }
        }
        info
    }

    pub(crate) async fn workspace_state(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let (workspace, handles) = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            workspace.snapshot_handles(&panes, &reserved)
        };
        let mut workspace = Self::with_pane_summaries(workspace, handles).await;
        self.attach_project_setup(&mut workspace).await;
        Ok(workspace)
    }

    pub(super) async fn canonicalize_target(
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        match (workspace_id, root_dir) {
            (None, Some(dir)) => {
                let dir_clone = dir.to_path_buf();
                tokio::task::spawn_blocking(move || {
                    std::fs::canonicalize(&dir_clone)
                        .ok()
                        .map(daedalus_proto::strip_windows_verbatim_prefix)
                })
                .await
                .ok()
                .flatten()
            }
            _ => None,
        }
    }

    pub(super) fn resolve_workspace_in_map(
        ws_map: &HashMap<WorkspaceId, WorkspaceRecord>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<&Path>,
        canonical_target: Option<&Path>,
    ) -> Result<WorkspaceId, ProtoError> {
        if let Some(id) = workspace_id {
            if !ws_map.contains_key(&id) {
                return Err(ProtoError::WorkspaceNotFound(id));
            }
            Ok(id)
        } else if let Some(target_dir) = root_dir {
            find_longest_prefix_workspace(ws_map, target_dir, canonical_target).ok_or_else(|| {
                ProtoError::InvalidRequest(format!(
                    "no workspace matches root_dir: {}",
                    target_dir.display()
                ))
            })
        } else {
            Err(ProtoError::InvalidRequest(
                "either workspace_id or root_dir must be provided".to_string(),
            ))
        }
    }

    pub async fn preview_image(
        &self,
        id: WorkspaceId,
        path: String,
    ) -> Result<daedalus_proto::rpc::ImagePreview, ProtoError> {
        let root = self
            .workspaces
            .read()
            .await
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .canonical_root_dir
            .clone();
        tokio::task::spawn_blocking(move || crate::preview::load(&root, &path))
            .await
            .map_err(|e| ProtoError::Internal(e.to_string()))?
    }

    pub async fn get_failure_trace(
        &self,
        pane_id: PaneId,
    ) -> Result<Option<FailureTrace>, ProtoError> {
        let handle = self.get_pane(pane_id).await?;
        let Some(mut trace) = handle.failure_trace().await? else {
            return Ok(None);
        };

        let checkout_root = self
            .workspaces
            .read()
            .await
            .get(&handle.workspace_id())
            .map(|ws| {
                ws.registered_checkout_root
                    .as_ref()
                    .unwrap_or(&ws.canonical_root_dir)
                    .clone()
            });
        let captured_dir = trace.cwd.clone();
        if let Some(root) = checkout_root
            && let Ok((git_branch, git_diff_stat)) = tokio::task::spawn_blocking(move || {
                worktree::workspace_git_failure_context(&root, captured_dir.as_deref())
            })
            .await
        {
            trace.git_branch = git_branch;
            trace.git_diff_stat = git_diff_stat;
        }

        trace.runner_assignment = handle
            .assignment()
            .filter(|assignment| assignment.role == PaneRole::Runner)
            .cloned();

        Ok(Some(trace))
    }
}

fn find_longest_prefix_workspace(
    ws_map: &HashMap<WorkspaceId, WorkspaceRecord>,
    target_dir: &Path,
    canonical_target: Option<&Path>,
) -> Option<WorkspaceId> {
    ws_map
        .values()
        .filter_map(|ws| {
            // Compare both paths in the same namespace. A raw prefix can point to a
            // different workspace when the target contains a symlink or `..`.
            let (target, root) = match canonical_target {
                Some(target) => (target, &ws.canonical_root_dir),
                None => (target_dir, &ws.root_dir),
            };
            target.starts_with(root).then(|| {
                (
                    root.components().count(),
                    std::cmp::Reverse(ws.slot_index),
                    ws.id,
                )
            })
        })
        .max_by_key(|(depth, slot, _)| (*depth, *slot))
        .map(|(_, _, id)| id)
}
