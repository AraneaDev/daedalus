use super::UiEvent;
use super::background_rpc::BackgroundRpc;
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId, rpc::ImagePreview};
use std::path::Path;
use std::time::Duration;
use tokio::task::{Id, JoinSet};
use uuid::Uuid;

pub(super) struct ImageRequest {
    pub workspace_id: WorkspaceId,
    pub pane_id: PaneId,
    pub token: Uuid,
    pub path: String,
}

pub(super) fn start(
    jobs: &mut JoinSet<UiEvent>,
    endpoint: &Path,
    auth_token: Option<&str>,
    request: ClientMessage,
    pane_id: PaneId,
    token: Uuid,
) -> Id {
    let rpc = BackgroundRpc::new(endpoint, auth_token);
    jobs.spawn(async move {
        let result = fetch(rpc, request).await;
        UiEvent::ImagePreview {
            pane_id,
            token,
            result,
        }
    })
    .id()
}

async fn fetch(rpc: BackgroundRpc, request: ClientMessage) -> Result<ImagePreview, String> {
    rpc.read(
        "image preview",
        request,
        Duration::from_secs(30),
        |response| match response {
            ResponsePayload::ImagePreview(image) => Some(image).filter(ImagePreview::valid),
            _ => None,
        },
        "Invalid preview received.",
        "Image preview timed out.",
    )
    .await
}
