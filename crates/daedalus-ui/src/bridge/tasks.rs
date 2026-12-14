use super::{
    PaneSelection, RpcConnection, RpcError, UiEvent, UiEventSink, split_rpc_error, typed_actions,
    workspace,
};
use daedalus_proto::{
    PaneId, ResponsePayload,
    actions_v2::{ActionRequest, ActionValue},
};
use std::sync::Arc;
use uuid::Uuid;

pub(super) async fn execute(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: ActionRequest,
    navigation: u64,
    select: Option<(Option<Uuid>, Option<PaneId>)>,
) -> Result<(), RpcError> {
    use ActionRequest::*;
    let workspace_id = match &request {
        TerminalTasks { workspace_id }
        | TerminalSaveTasks { workspace_id, .. }
        | TerminalNewShell { workspace_id, .. } => *workspace_id,
        _ => return Err(typed_actions::unexpected(request.id())),
    };
    let shell = matches!(request, TerminalNewShell { .. });
    let reply = split_rpc_error(conn.action(request).await)?;
    if shell {
        let result = match reply {
            Ok(ActionValue::Rpc(payload)) => match *payload {
                ResponsePayload::PaneSpawned(summary) if summary.workspace_id == workspace_id => {
                    let pane = summary.id;
                    workspace::publish_pane(conn, sink, summary, None, PaneSelection::Preserve)
                        .await?;
                    Ok(pane)
                }
                _ => Err("Unexpected shell response.".into()),
            },
            Ok(_) => Err("Unexpected shell response.".into()),
            Err(error) => Err(error),
        };
        sink.emit(UiEvent::TaskShell {
            workspace_id,
            navigation,
            task: select.and_then(|s| s.0),
            result,
        });
    } else {
        let result = reply.and_then(|value| match value {
            ActionValue::Tasks(tasks) => Ok(tasks),
            _ => Err("Unexpected task response.".into()),
        });
        sink.emit(UiEvent::TerminalTasks {
            workspace_id,
            navigation,
            select,
            result,
        });
    }
    Ok(())
}
