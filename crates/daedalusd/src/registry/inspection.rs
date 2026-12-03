use super::Registry;
use crate::worktree;
use daedalus_proto::{FailureTrace, PaneId, ProtoError, WorkspaceId};

impl Registry {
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

        Ok(Some(trace))
    }
}
