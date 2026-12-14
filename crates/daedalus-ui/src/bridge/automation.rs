use super::{RpcConnection, RpcError, UiEvent, UiEventSink, split_rpc_error, typed_actions};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn supported(conn: &RpcConnection) -> bool {
    [
        "automation.status",
        "automation.rule",
        "automation.lifetime",
    ]
    .iter()
    .all(|id| conn.supports(id))
}

pub(super) async fn execute(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: ActionRequest,
    session: u64,
    connection: Uuid,
) -> Result<(), RpcError> {
    let workspace_id = match &request {
        ActionRequest::AutomationStatus { workspace_id }
        | ActionRequest::AutomationRule { workspace_id, .. }
        | ActionRequest::AutomationLifetime { workspace_id, .. } => *workspace_id,
        _ => return Err(typed_actions::unexpected(request.id())),
    };
    let result = if connection != conn.session_id || !supported(conn) {
        Err("Automation unavailable. Reopen workspace actions.".into())
    } else {
        split_rpc_error(conn.action(request).await)?.and_then(|value| match value {
            ActionValue::Automation(state) => Ok(state),
            _ => Err("Unexpected automation response.".into()),
        })
    };
    sink.emit(UiEvent::Automation {
        workspace_id,
        session,
        connection,
        result,
    });
    Ok(())
}
