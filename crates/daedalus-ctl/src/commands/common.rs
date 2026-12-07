use crate::client::{ClientError, DaemonClient};
use crate::unexpected_response;
use daedalus_proto::{ClientMessage, FailureTrace, PaneId, PongInfo, ResponsePayload};
use std::io::Write;
use uuid::Uuid;

pub(super) fn print_persistence_warning(warning: Option<&str>) {
    if let Some(message) = warning {
        // The daemon has already acknowledged the operation.
        let _ = writeln!(std::io::stderr().lock(), "{message}");
    }
}

pub(super) async fn supports_v2(
    client: &mut DaemonClient,
    action: Option<&str>,
) -> Result<bool, ClientError> {
    Ok(v2_capabilities(client, action).await?.is_some())
}

pub(super) async fn v2_capabilities(
    client: &mut DaemonClient,
    action: Option<&str>,
) -> Result<Option<PongInfo>, ClientError> {
    Ok(match client.request(ClientMessage::Ping).await? {
        ResponsePayload::Pong(info)
            if !info.action_v2_ids.is_empty()
                && action.is_none_or(|id| info.action_v2_ids.iter().any(|entry| entry == id)) =>
        {
            Some(info)
        }
        _ => None,
    })
}

/// Requests the last failure trace captured for a pane.
pub(super) async fn fetch_failure_trace(
    client: &mut DaemonClient,
    pane_id: Uuid,
) -> Result<Option<FailureTrace>, ClientError> {
    match client
        .request(ClientMessage::GetFailureTrace {
            pane_id: PaneId(pane_id),
        })
        .await?
    {
        ResponsePayload::FailureTrace(trace) => Ok(trace),
        other => Err(unexpected_response(other)),
    }
}
