use crate::client::{ClientError, DaemonClient};
use daedalus_proto::{ClientMessage, PongInfo, ResponsePayload};
use std::io::Write;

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
