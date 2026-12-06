use super::{UiEvent, background_rpc};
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
    let endpoint = endpoint.to_path_buf();
    let auth_token = auth_token.map(str::to_owned);
    jobs.spawn(async move {
        let result = fetch(&endpoint, auth_token.as_deref(), request).await;
        UiEvent::ImagePreview {
            pane_id,
            token,
            result,
        }
    })
    .id()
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
