use crate::registry::Registry;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::{
    ActionCall, ActionReply, ActionRequest, ActionValue, BoardSummary, SessionInspection,
    WorkspaceInspection,
};
use daedalus_proto::{ProtoError, ResponsePayload, WorkspaceId};

pub(super) async fn execute(
    registry: &Registry,
    call: ActionCall,
    origin: ActionOrigin,
) -> Result<ActionReply, ProtoError> {
    let id = call.request.id();
    let mutates = call.request.mutates();
    registry
        .deduplicate_action(&call, origin, || async {
            // Put the read watermark before the snapshot so a concurrent change
            // remains visible to clients that resume from this reply's cursor.
            let read_cursor = registry.action_cursor().await;
            let (result, workspace, committed) =
                execute_domain(registry, call.request.clone(), call.session_id, origin).await?;
            let cursor = if committed {
                registry.record_action(workspace, id, origin).await
            } else if mutates {
                registry.action_cursor().await
            } else {
                read_cursor
            };
            Ok(ActionReply { result, cursor })
        })
        .await
}

async fn execute_domain(
    registry: &Registry,
    request: ActionRequest,
    session: Option<uuid::Uuid>,
    origin: ActionOrigin,
) -> Result<(ActionValue, Option<WorkspaceId>, bool), ProtoError> {
    match request {
        ActionRequest::InspectSession {} => {
            let session_id = session.filter(|id| !id.is_nil()).ok_or_else(|| {
                ProtoError::InvalidRequest("Provide a non-nil UI session_id.".into())
            })?;
            Ok((
                ActionValue::Session(SessionInspection { session_id, origin }),
                None,
                false,
            ))
        }
        ActionRequest::InspectWorkspace { workspace_id } => {
            use daedalus_proto::agent_bus::{Reply, Request};
            let mut workspace = registry
                .list_workspaces()
                .await
                .into_iter()
                .find(|workspace| workspace.id == workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            workspace.injected_env.clear();
            let workbench = registry.workbench(workspace_id).await?;
            let Reply::Board(board) = registry.agent_bus(workspace_id, Request::Board).await?
            else {
                return Err(ProtoError::Internal("Unexpected agent board reply.".into()));
            };
            let result = ActionValue::Workspace(Box::new(WorkspaceInspection {
                workspace,
                workbench_revision: workbench.revision,
                board: BoardSummary {
                    orchestrator: board.orchestrator,
                    approval_mode: board.mode,
                    participants: board.participants.len(),
                    proposals: board.proposals.len(),
                    tasks: board.tasks.len(),
                },
            }));
            Ok((result, Some(workspace_id), false))
        }
        ActionRequest::CreateWorkspaceOnly {
            name,
            root_dir,
            env,
        } => {
            let mut workspace = registry.create_workspace(name, root_dir, env).await?;
            workspace.injected_env.clear();
            let id = workspace.id;
            Ok((
                ResponsePayload::WorkspaceCreated(workspace).into(),
                Some(id),
                true,
            ))
        }
        ActionRequest::LaunchRunner {
            workspace_id,
            expected,
            cols,
            rows,
        } => {
            let pane = registry
                .launch_runner_assignment(workspace_id, &expected.id, Some(&expected), cols, rows)
                .await?;
            Ok((
                ResponsePayload::PaneSpawned(pane).into(),
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::WorkspaceList {} => {
            let mut entries = registry.list_workspaces().await;
            for workspace in &mut entries {
                workspace.injected_env.clear();
            }
            Ok((ResponsePayload::Workspaces(entries).into(), None, false))
        }
        ActionRequest::WorkspaceState { workspace_id } => {
            let mut workspace = registry
                .list_workspaces()
                .await
                .into_iter()
                .find(|workspace| workspace.id == workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            workspace.injected_env.clear();
            Ok((
                ResponsePayload::WorkspaceResolved(workspace).into(),
                Some(workspace_id),
                false,
            ))
        }
        _ => Err(ProtoError::InvalidRequest(
            "The v2 action is unavailable.".into(),
        )),
    }
}
