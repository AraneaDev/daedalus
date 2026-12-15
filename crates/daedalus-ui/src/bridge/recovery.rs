use super::{
    PaneSelection, RpcConnection, RpcError, UiEvent, UiEventSink, split_rpc_error, typed_actions,
    workspace,
};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::{PaneId, ResponsePayload, WorkspaceId};
use std::sync::Arc;

pub(super) fn supported(conn: &RpcConnection) -> bool {
    [
        "recovery.list",
        "recovery.open",
        "recovery.history",
        "recovery.clear",
        "recovery.discard",
    ]
    .iter()
    .all(|id| conn.supports(id))
}

pub(super) async fn execute(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: ActionRequest,
    session: u64,
    navigation: u64,
) -> Result<(), RpcError> {
    use ActionRequest::*;
    let workspace_id = match &request {
        RecoveryList { workspace_id }
        | RecoveryGroup { workspace_id, .. }
        | RecoveryOpen { workspace_id, .. }
        | RecoveryDiscard { workspace_id, .. }
        | RecoveryHistory { workspace_id, .. }
        | RecoveryClear { workspace_id } => *workspace_id,
        _ => return Err(typed_actions::unexpected(request.id())),
    };
    if !supported(conn) {
        sink.emit(UiEvent::Recovery {
            workspace_id,
            session,
            result: Err("Recovery is unavailable on this daemon.".into()),
            notice: None,
        });
        return Ok(());
    }

    // A competing viewer can consume the offer. Refresh even on a rejection.
    let success = match request {
        RecoveryOpen { resume: true, .. } => Some("Agent launched · Esc to close"),
        RecoveryOpen { resume: false, .. } => Some("Shell opened · Esc to close"),
        RecoveryDiscard { .. } => Some("Saved terminal discarded"),
        RecoveryClear { .. } => Some("Saved history cleared"),
        RecoveryHistory { enabled: true, .. } => Some("History recording enabled"),
        RecoveryHistory { enabled: false, .. } => Some("Recording off · History erased"),
        _ => None,
    };
    let mut opened = Vec::new();
    let notice = if matches!(request, RecoveryGroup { .. }) {
        Some(
            match split_rpc_error(open_group(conn, sink, workspace_id, request, &mut opened).await)?
            {
                Ok(message) | Err(message) => message,
            },
        )
    } else if let Some(message) = success {
        Some(
            match split_rpc_error(mutate(conn, sink, workspace_id, request, navigation).await)? {
                Ok(()) => message.into(),
                Err(error) => error,
            },
        )
    } else {
        None
    };
    let mut refresh = None;
    let result =
        split_rpc_error(conn.action(RecoveryList { workspace_id }).await)?.and_then(|value| {
            match value {
                ActionValue::Recovery(mut state) => {
                    if !conn.supports("recovery.group") {
                        state.tasks = None;
                    }
                    if !opened.is_empty()
                        && let Some(tasks) = state.tasks.as_deref()
                    {
                        // A recovered pane has a new ID. Apply the refreshed layout
                        // before selecting the first visible success in this viewer.
                        let select =
                            opened
                                .iter()
                                .find(|id| !tasks.parked.contains(id))
                                .map(|id| {
                                    let task = tasks.tabs.iter().find(|tab| tab.panes.contains(id));
                                    super::TaskSelection::Focus(task.map(|tab| tab.id), Some(*id))
                                });
                        if super::tasks::trees_supported(conn) {
                            refresh = Some(select);
                        } else {
                            sink.emit(UiEvent::TerminalTasks {
                                workspace_id,
                                navigation,
                                select,
                                result: Ok(tasks.clone()),
                            });
                        }
                    }
                    Ok(state)
                }
                _ => Err("Unexpected recovery response.".into()),
            }
        });
    if let Some(select) = refresh {
        super::tasks::execute(
            conn,
            sink,
            TerminalTaskTrees { workspace_id },
            navigation,
            select,
        )
        .await?;
    }
    sink.emit(UiEvent::Recovery {
        workspace_id,
        session,
        result,
        notice,
    });
    Ok(())
}

async fn mutate(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    request: ActionRequest,
    navigation: u64,
) -> Result<(), RpcError> {
    let id = request.id();
    let open = matches!(request, ActionRequest::RecoveryOpen { .. });
    let ActionValue::Rpc(payload) = conn.action(request).await? else {
        return Err(typed_actions::unexpected(id));
    };
    match *payload {
        ResponsePayload::Ok if !open => Ok(()),
        ResponsePayload::PaneSpawned(summary) if open && summary.workspace_id == workspace_id => {
            workspace::publish_pane(
                conn,
                sink,
                summary,
                None,
                PaneSelection::IfCurrent(navigation),
            )
            .await
        }
        _ => Err(typed_actions::unexpected(id)),
    }
}

async fn open_group(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    request: ActionRequest,
    opened: &mut Vec<PaneId>,
) -> Result<String, RpcError> {
    let id = request.id();
    let ActionValue::Recovered(outcomes) = conn.action(request).await? else {
        return Err(typed_actions::unexpected(id));
    };
    let mut messages = Vec::new();
    for outcome in outcomes {
        let short = outcome.pane_id.short();
        match (outcome.pane, outcome.error) {
            (Some(pane), None) if pane.workspace_id == workspace_id => {
                messages.push(format!("#{short} · Shell opened"));
                opened.push(pane.id);
                if let Err(error) = split_rpc_error(
                    workspace::publish_pane(conn, sink, pane, None, PaneSelection::Preserve).await,
                )? {
                    messages.push(format!("#{short} · {error}"));
                }
            }
            (None, Some(reason)) => messages.push(format!("#{short} · {reason}")),
            _ => return Err(typed_actions::unexpected(id)),
        }
    }
    Ok(messages.join("\n"))
}
