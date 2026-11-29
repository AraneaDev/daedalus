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
    if call.session_id.is_some_and(|id| id.is_nil()) {
        return Err(ProtoError::InvalidRequest(
            "The UI session_id must be non-nil.".into(),
        ));
    }
    let id = call.request.id();
    if daedalus_proto::actions_v2::client_local::is_operation(id)
        || matches!(id, "client.sessions.list" | "client.request.status")
    {
        let cursor = registry.action_cursor().await;
        let result = registry.client_local.execute(call, origin)?;
        return Ok(ActionReply { result, cursor });
    }
    let mutates = call.request.mutates();
    registry
        .deduplicate_action(&call, origin, || async {
            if let ActionRequest::CloseWorkspace {
                workspace_id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
            } = &call.request
            {
                if *force_remove_worktree && !remove_worktree {
                    return Err(ProtoError::InvalidRequest(
                        "Force removal requires requesting worktree removal.".into(),
                    ));
                }
                return close_workspace(
                    registry,
                    *workspace_id,
                    *compose_down,
                    *remove_worktree,
                    *force_remove_worktree,
                    origin,
                )
                .await;
            }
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

pub(super) async fn close_workspace(
    registry: &Registry,
    workspace_id: WorkspaceId,
    compose_down: bool,
    remove_worktree: bool,
    force_remove_worktree: bool,
    origin: ActionOrigin,
) -> Result<ActionReply, ProtoError> {
    let (result, committed) = registry
        .close_workspace_tracked(
            workspace_id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        )
        .await;
    let cursor = if committed {
        registry
            .record_action(Some(workspace_id), "workspace.close", origin)
            .await
    } else {
        registry.action_cursor().await
    };
    result?;
    Ok(ActionReply {
        result: ResponsePayload::Ok.into(),
        cursor,
    })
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
            let mut workspace = registry.workspace_state(workspace_id).await?;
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
        ActionRequest::WidgetInvoke {
            workspace_id,
            widget,
            revision,
            action_id,
        } => {
            let (result, committed) = registry
                .invoke_widget_action_reviewed(workspace_id, &widget, revision, &action_id)
                .await?;
            Ok((
                ResponsePayload::WidgetAction(result).into(),
                Some(workspace_id),
                committed,
            ))
        }
        request
            if matches!(
                request.id().split_once('.').map(|(domain, _)| domain),
                Some("settings" | "widget" | "sharing" | "agent" | "status")
            ) || request.id() == "workspace.activity" =>
        {
            registry.execute_settings_action(request).await
        }
        request => registry.execute_workspace_action(request, session).await,
    }
}
