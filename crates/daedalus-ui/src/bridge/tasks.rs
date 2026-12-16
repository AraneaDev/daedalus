use super::TaskSelection;
use super::{
    PaneSelection, RpcConnection, RpcError, UiEvent, UiEventSink, split_rpc_error, typed_actions,
    workspace,
};
use daedalus_proto::{
    ResponsePayload,
    actions_v2::{ActionRequest, ActionValue},
};
use std::sync::Arc;

pub(super) fn trees_supported(conn: &RpcConnection) -> bool {
    conn.supports("terminal.task_trees") && conn.supports("terminal.save_task_trees")
}

pub(super) async fn execute(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: ActionRequest,
    navigation: u64,
    select: Option<TaskSelection>,
) -> Result<(), RpcError> {
    use ActionRequest::*;
    let workspace_id = match &request {
        TerminalTasks { workspace_id }
        | TerminalPlacePane { workspace_id, .. }
        | TerminalMovePane { workspace_id, .. }
        | TerminalRecords { workspace_id }
        | TerminalSaveRecords { workspace_id, .. }
        | TerminalTaskTrees { workspace_id }
        | TerminalSaveTaskTrees { workspace_id, .. }
        | TerminalSaveTasks { workspace_id, .. }
        | TerminalNewShell { workspace_id, .. } => *workspace_id,
        _ => return Err(typed_actions::unexpected(request.id())),
    };
    let shell = matches!(request, TerminalNewShell { .. });
    let records = matches!(request, TerminalRecords { .. } | TerminalSaveRecords { .. });
    let saved = matches!(request, TerminalSaveRecords { .. });
    let placing = matches!(request, TerminalPlacePane { .. });
    let reply = split_rpc_error(conn.action(request).await)?;
    // Keep this viewer on its workspace. Apply the refreshed layout through
    // normal focus reconciliation even when membership did not change.
    let reply = if placing && matches!(reply, Ok(ActionValue::PanePlaced { .. })) {
        let read = if trees_supported(conn) {
            TerminalTaskTrees { workspace_id }
        } else {
            TerminalTasks { workspace_id }
        };
        split_rpc_error(conn.action(read).await)?
    } else {
        reply
    };
    if records {
        let result = reply.and_then(|value| match value {
            ActionValue::Records(records) => Ok(records),
            _ => Err("Unexpected terminal records response.".into()),
        });
        sink.emit(UiEvent::TerminalRecords {
            workspace_id,
            navigation,
            saved,
            result,
        });
        return Ok(());
    }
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
            task: match select {
                Some(TaskSelection::Focus(task, _)) => task,
                _ => None,
            },
            result,
        });
    } else {
        if let Ok(ActionValue::TaskTrees(layout)) = reply {
            sink.emit(UiEvent::TerminalTaskTrees {
                workspace_id,
                navigation,
                select,
                layout,
            });
            return Ok(());
        }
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
