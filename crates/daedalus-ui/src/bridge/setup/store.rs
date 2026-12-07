use super::super::rpc::{RpcConnection, RpcError};
use super::super::{DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, UiEvent, UiEventSink};
use crate::assignments::Assignment;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::{ClientMessage, ProjectSetupBaseline, ResponsePayload, WorkspaceId};
use std::sync::Arc;

pub(super) enum SetupSaveError {
    Conflict,
    Other(String),
}

impl SetupSaveError {
    fn message(self) -> String {
        match self {
            Self::Conflict => "Pane setup changed on another client. Your draft is still open. Reopen Settings to review the saved setup.".into(),
            Self::Other(message) => message,
        }
    }
}

pub(super) async fn store_on_daemon(
    conn: &RpcConnection,
    workspace_id: WorkspaceId,
    entries: &[Assignment],
    expected: ProjectSetupBaseline,
) -> Result<Result<(), SetupSaveError>, RpcError> {
    if let Err(message) = daedalus_proto::validate_assignments(entries) {
        return Ok(Err(SetupSaveError::Other(message)));
    }
    if conn.supports("setup.save_and_launch") {
        let action = ActionRequest::SaveAndLaunch {
            workspace_id,
            expected,
            assignments: entries.to_vec(),
            launch: Vec::new(),
            cols: DEFAULT_PANE_COLS,
            rows: DEFAULT_PANE_ROWS,
        };
        return match conn.action(action).await {
            Ok(ActionValue::Setup(result)) if result.committed && result.outcomes.is_empty() => {
                Ok(Ok(()))
            }
            Ok(ActionValue::Setup(result)) if !result.committed => {
                Ok(Err(SetupSaveError::Conflict))
            }
            Ok(_) => Ok(Err(SetupSaveError::Other(
                "Unexpected reply while saving launch presets. Check the workspace settings."
                    .into(),
            ))),
            Err(RpcError::Proto(error)) => Ok(Err(SetupSaveError::Other(error.to_string()))),
            Err(error) => Err(error),
        };
    }
    match conn
        .call(ClientMessage::SetProjectSetup {
            workspace_id,
            assignments: entries.to_vec(),
            expected: Some(expected),
        })
        .await
    {
        Ok(ResponsePayload::Ok) => Ok(Ok(())),
        Ok(ResponsePayload::ProjectSetupConflict(_)) => Ok(Err(SetupSaveError::Conflict)),
        Ok(other) => Ok(Err(SetupSaveError::Other(format!(
            "Unexpected reply while saving settings: {other:?}"
        )))),
        Err(RpcError::Proto(err)) => Ok(Err(SetupSaveError::Other(err.to_string()))),
        Err(err) => Err(err),
    }
}

pub(in crate::bridge) async fn save_project_setup(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    request_id: u64,
) -> Result<(), RpcError> {
    let result =
        if conn.capabilities.project_setup_supported || conn.supports("setup.save_and_launch") {
            store_on_daemon(
                conn,
                workspace_id,
                &entries,
                ProjectSetupBaseline::default(),
            )
            .await?
            .map_err(|error| match error {
                SetupSaveError::Conflict => {
                    "Using the project setup already saved on the daemon.".into()
                }
                SetupSaveError::Other(message) => message,
            })
        } else {
            Err("This daemon does not support saving project settings.".into())
        };
    sink.emit(UiEvent::ProjectSetupMigrationFinished {
        workspace_id,
        request_id,
        result,
    });
    Ok(())
}

pub(in crate::bridge) async fn save_workspace_settings(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    expected: ProjectSetupBaseline,
    request_id: u64,
) -> Result<(), RpcError> {
    let result =
        if conn.capabilities.project_setup_supported || conn.supports("setup.save_and_launch") {
            store_on_daemon(conn, workspace_id, &entries, expected).await?
        } else {
            Err(SetupSaveError::Other(
                "This daemon does not support saving project settings.".into(),
            ))
        };
    let conflict = matches!(result, Err(SetupSaveError::Conflict));
    sink.emit(UiEvent::WorkspaceSettingsSaved {
        workspace_id,
        request_id,
        result: result.map_err(SetupSaveError::message),
    });
    if conflict {
        super::super::reconcile_membership(conn, sink).await?;
    }
    Ok(())
}
