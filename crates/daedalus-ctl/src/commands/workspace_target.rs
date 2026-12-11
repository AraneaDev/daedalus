use crate::client::{ClientError, DaemonClient};
use crate::unexpected_response;
use clap::Args;
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(super) struct Target {
    #[arg(long, global = true, conflicts_with = "dir")]
    workspace: Option<uuid::Uuid>,
    #[arg(long, global = true, conflicts_with = "workspace")]
    dir: Option<PathBuf>,
}

impl Target {
    pub async fn resolve_in_pane(
        mut self,
        client: &mut DaemonClient,
    ) -> Result<WorkspaceId, ClientError> {
        if self.workspace.is_none()
            && self.dir.is_none()
            && let Some(id) = std::env::var_os("DAEDALUS_WORKSPACE_ID")
        {
            self.workspace = Some(
                id.to_str()
                    .and_then(|value| value.parse().ok())
                    .ok_or("DAEDALUS_WORKSPACE_ID must contain a workspace UUID")?,
            );
        }
        self.resolve(client).await
    }

    pub async fn resolve(self, client: &mut DaemonClient) -> Result<WorkspaceId, ClientError> {
        if let Some(id) = self.workspace {
            return Ok(WorkspaceId(id));
        }
        match client
            .request(ClientMessage::ResolveWorkspaceDirectory {
                root_dir: client.resolve_directory(self.dir)?,
            })
            .await?
        {
            ResponsePayload::WorkspaceResolved(workspace) => Ok(workspace.id),
            response => Err(unexpected_response(response)),
        }
    }
}
