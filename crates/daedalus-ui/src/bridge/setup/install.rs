use super::super::rpc::{RpcConnection, RpcError};
use super::super::typed_actions;
use super::super::workspace::emit_spawned_pane;
use super::super::{DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, PaneSelection, UiEvent, UiEventSink};
use super::launch::{snapshot, spawn};
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::{ClientMessage, PaneRole, ResponsePayload, WorkspaceId};
use std::sync::Arc;

pub(in crate::bridge) async fn install(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    argv: Vec<String>,
) -> Result<(), RpcError> {
    if argv.first().is_none_or(|value| value.trim().is_empty())
        || argv.iter().any(|value| value.contains('\0'))
    {
        sink.emit(UiEvent::SetupInstallerFailed {
            workspace_id,
            message: "Choose a valid installer command.".into(),
        });
        return Ok(());
    }
    let result = if conn.supports("setup.install") {
        let action = ActionRequest::Install {
            workspace_id,
            argv,
            cols: DEFAULT_PANE_COLS,
            rows: DEFAULT_PANE_ROWS,
        };
        match conn.action(action).await.and_then(typed_actions::rpc_value) {
            Ok(ResponsePayload::PaneSpawned(summary)) => Ok(summary),
            Ok(_) => Err(typed_actions::unexpected("setup.install")),
            Err(error) => Err(error),
        }
    } else {
        spawn(
            conn,
            workspace_id,
            PaneRole::Runner,
            Some(argv),
            DEFAULT_PANE_COLS,
            DEFAULT_PANE_ROWS,
        )
        .await
    };
    match result {
        Ok(summary) => {
            let pane_id = summary.id;
            emit_spawned_pane(conn, sink, summary, None, PaneSelection::Unspecified);
            sink.emit(UiEvent::SetupInstallerStarted {
                workspace_id,
                pane_id,
            });
            snapshot(conn, sink, pane_id).await?;
            // A fast installer can exit before SpawnPane registers the terminal in the UI.
            // Reconcile once after registration. Subsequent exits arrive via the subscription.
            if let ResponsePayload::Workspaces(workspaces) =
                conn.call(ClientMessage::ListWorkspaces).await?
                && let Some(pane) = workspaces
                    .iter()
                    .find(|ws| ws.id == workspace_id)
                    .and_then(|ws| ws.panes.iter().find(|pane| pane.id == pane_id))
                && let daedalus_proto::PaneStatus::Exited { code } = pane.status
            {
                sink.emit(UiEvent::SetupInstallerFinished(pane_id, code));
            }
        }
        Err(RpcError::Proto(err)) => sink.emit(UiEvent::SetupInstallerFailed {
            workspace_id,
            message: err.to_string(),
        }),
        Err(err) => return Err(err),
    }
    Ok(())
}
