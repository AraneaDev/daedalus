use super::{UiEvent, background_rpc, rpc::RpcConnection};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId, rpc::ImagePreview};
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinSet;
use tracing::warn;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Lane {
    jobs: JoinSet<UiEvent>,
    pending: Option<ImageRequest>,
}

struct ImageRequest {
    workspace_id: WorkspaceId,
    pane_id: PaneId,
    token: Uuid,
    path: String,
}

impl Lane {
    pub(super) fn enqueue(
        &mut self,
        conn: &RpcConnection,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        token: Uuid,
        path: String,
    ) -> Option<UiEvent> {
        if !(conn.capabilities.image_preview_supported || conn.supports("terminal.preview_image")) {
            return Some(UiEvent::ImagePreview {
                pane_id,
                token,
                result: Err("This daemon does not support workspace image previews.".into()),
            });
        }
        self.pending = Some(ImageRequest {
            workspace_id,
            pane_id,
            token,
            path,
        });
        None
    }

    pub(super) fn start_pending(
        &mut self,
        conn: &RpcConnection,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) {
        if !self.jobs.is_empty() {
            return;
        }
        let Some(ImageRequest {
            workspace_id,
            pane_id,
            token,
            path,
        }) = self.pending.take()
        else {
            return;
        };
        let request = conn.prepare_background(ClientMessage::PreviewImage { workspace_id, path });
        let endpoint = endpoint.to_path_buf();
        let auth_token = auth_token.map(str::to_owned);
        self.jobs.spawn(async move {
            let result = fetch(&endpoint, auth_token.as_deref(), request).await;
            UiEvent::ImagePreview {
                pane_id,
                token,
                result,
            }
        });
    }

    pub(super) fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub(super) async fn complete(&mut self) -> Option<UiEvent> {
        match self.jobs.join_next().await? {
            Ok(event) => Some(event),
            Err(error) => {
                warn!(%error, "image preview task failed");
                None
            }
        }
    }
}

async fn fetch(
    endpoint: &Path,
    auth_token: Option<&str>,
    request: ClientMessage,
) -> Result<ImagePreview, String> {
    let response = tokio::time::timeout(
        Duration::from_secs(30),
        background_rpc::request(endpoint, auth_token, "image preview", request),
    )
    .await
    .map_err(|_| "Image preview timed out.".to_string())??;
    match response {
        ResponsePayload::ImagePreview(image) if image.valid() => Ok(image),
        _ => Err("Invalid preview received.".into()),
    }
}
