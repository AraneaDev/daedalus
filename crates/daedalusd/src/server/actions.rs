use crate::registry::{Registry, WorktreeRemoval};
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::{
    ActionCall, ActionKind, ActionReply, ActionRequest, ActionValue, BoardSummary,
    SessionInspection, WorkspaceInspection,
};
use daedalus_proto::agent_plan::{Claim, Command, TaskStatus};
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
    let kind = call.request.kind();
    if kind.is_client_local()
        || matches!(
            kind,
            ActionKind::ListClientSessions | ActionKind::ClientRequestStatus
        )
    {
        let cursor = registry.action_cursor().await;
        let result = registry.execute_client_local(call, origin)?;
        return Ok(ActionReply { result, cursor });
    }
    let mutates = call.request.mutates();
    let claim_workspace = match &call.request {
        ActionRequest::AgentPlanApply {
            workspace_id,
            command: Command::Claim { .. },
        } => Some(*workspace_id),
        _ => None,
    };
    let reply = registry
        .deduplicate_action(&call, origin, || async {
            if let ActionRequest::CloseWorkspace {
                workspace_id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
            } = &call.request
            {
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
                registry.record_action(workspace, kind, origin).await
            } else if mutates {
                registry.action_cursor().await
            } else {
                read_cursor
            };
            Ok(ActionReply { result, cursor })
        })
        .await?;
    if let Some(workspace) = claim_workspace
        && let ActionValue::Rpc(value) = &reply.result
        && let ResponsePayload::AgentPlan(plan_reply) = value.as_ref()
        && let Some(claim) = &plan_reply.claim
    {
        revalidate_claim(registry, workspace, claim).await?;
    }
    Ok(reply)
}

/// A cached acknowledgement cannot authorize work after the attempt is revoked.
async fn revalidate_claim(
    registry: &Registry,
    workspace: WorkspaceId,
    claim: &Claim,
) -> Result<(), ProtoError> {
    let (current, _) = registry.agent_plan(workspace, None).await?;
    let still_active = current.board.active.is_some_and(|plan| {
        plan.id == claim.plan_id
            && plan.tasks.iter().any(|task| {
                task.spec.id == claim.task.id
                    && task.status == TaskStatus::Running
                    && task
                        .attempts
                        .last()
                        .is_some_and(|attempt| attempt.id == claim.attempt_id)
            })
    });
    if !still_active {
        return Err(ProtoError::InvalidRequest(
            "This task claim is no longer active. Read the current plan before continuing.".into(),
        ));
    }
    Ok(())
}

pub(super) async fn close_workspace(
    registry: &Registry,
    workspace_id: WorkspaceId,
    compose_down: bool,
    remove_worktree: bool,
    force_remove_worktree: bool,
    origin: ActionOrigin,
) -> Result<ActionReply, ProtoError> {
    let worktree = WorktreeRemoval::from_flags(remove_worktree, force_remove_worktree)?;
    let (result, committed) = registry
        .close_workspace_tracked(workspace_id, compose_down, worktree)
        .await;
    let cursor = if committed {
        registry
            .record_action(Some(workspace_id), ActionKind::CloseWorkspace, origin)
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
                ActionValue::Session(SessionInspection {
                    session_id,
                    origin,
                    persistence_health: registry.persistence_health(),
                }),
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
        ActionRequest::LaunchAssignment {
            workspace_id,
            expected,
            cols,
            rows,
        } => {
            let pane = registry
                .launch_saved_assignment(workspace_id, expected, cols, rows)
                .await?;
            Ok((
                ResponsePayload::PaneSpawned(pane).into(),
                Some(workspace_id),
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
        ActionRequest::AgentPlanGet { workspace_id } => {
            let (reply, _) = registry.agent_plan(workspace_id, None).await?;
            Ok((
                ResponsePayload::AgentPlan(reply).into(),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::AgentPlanApply {
            workspace_id,
            command,
        } => {
            let (reply, committed) = registry
                .agent_plan(workspace_id, Some((command, origin)))
                .await?;
            Ok((
                ResponsePayload::AgentPlan(reply).into(),
                Some(workspace_id),
                committed,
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
        // Until the team registry exists, every team action is refused the same way.
        ActionRequest::TeamStart { .. }
        | ActionRequest::TeamStop { .. }
        | ActionRequest::AgentStart { .. }
        | ActionRequest::AgentRequestStart { .. }
        | ActionRequest::AgentRequestDecline { .. }
        | ActionRequest::TeamWorktrees { .. }
        | ActionRequest::TeamWorktreeRemove { .. }
        | ActionRequest::TeamWorktreeRemoveClean { .. }
        | ActionRequest::TeamShapes {}
        | ActionRequest::TeamShapeSave { .. }
        | ActionRequest::TeamShapeDelete { .. } => Err(ProtoError::InvalidRequest(
            "Teams are not available yet.".into(),
        )),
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::PaneRole;
    use daedalus_proto::agent_bus::Request;
    use daedalus_proto::agent_plan::Command;
    use uuid::Uuid;

    #[tokio::test]
    async fn force_without_remove_leaves_legacy_workspace_registered() {
        let directory = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
        );
        let workspace = registry
            .create_workspace(
                "Close test".into(),
                directory.path().into(),
                Default::default(),
            )
            .await
            .unwrap();
        let before = registry.action_cursor().await;
        assert!(matches!(
            close_workspace(
                &registry,
                workspace.id,
                false,
                false,
                true,
                ActionOrigin::HumanAuthenticated
            )
            .await,
            Err(ProtoError::InvalidRequest(_))
        ));
        assert_eq!(registry.list_workspaces().await[0].id, workspace.id);
        assert_eq!(registry.action_cursor().await, before);
        registry.close_all().await;
    }

    #[tokio::test]
    async fn typed_plan_actions_attribute_only_committed_updates_and_omit_goal_contents() {
        let directory = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
        );
        let workspace_id = registry
            .create_workspace(
                "Plan test".into(),
                directory.path().into(),
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        let lead = registry
            .spawn_pane(
                workspace_id,
                PaneRole::Agent,
                None,
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        registry
            .agent_bus(
                workspace_id,
                Request::Join {
                    name: "lead".into(),
                    pane: lead,
                    model: None,
                    client: None,
                    deliver_brief: false,
                },
            )
            .await
            .unwrap();

        let before = registry.action_cursor().await;
        let command = Command::Create {
            plan_id: Uuid::new_v4(),
            goal: "A private goal".into(),
            lead: "lead".into(),
            team: vec![],
        };
        let call = || ActionCall {
            session_id: None,
            request_id: Some(Uuid::new_v4()),
            request: ActionRequest::AgentPlanApply {
                workspace_id,
                command: command.clone(),
            },
        };
        assert!(matches!(
            execute(&registry, call(), ActionOrigin::AutomationAuthenticated).await,
            Err(ProtoError::Unauthorized(_))
        ));
        let accepted = execute(&registry, call(), ActionOrigin::Http)
            .await
            .unwrap();
        let replay = execute(&registry, call(), ActionOrigin::HumanAuthenticated)
            .await
            .unwrap();
        assert_eq!(accepted, replay);
        let read = ActionCall {
            session_id: None,
            request_id: None,
            request: ActionRequest::AgentPlanGet { workspace_id },
        };
        let read = execute(&registry, read, ActionOrigin::AutomationAuthenticated)
            .await
            .unwrap();
        assert_eq!(read.cursor, accepted.cursor);
        assert_eq!(read.result, accepted.result);
        let page = registry.action_events_v2(Some(before)).await;
        assert_eq!(page.events.len(), 1);
        let event = &page.events[0];
        assert_eq!(event.action, "agent.plan.apply");
        assert_eq!(event.origin, ActionOrigin::Http);
        assert!(!serde_json::to_string(event).unwrap().contains("private"));

        use daedalus_proto::agent_plan::{TaskAccess, TaskSpec};
        let Command::Create { plan_id, .. } = command else {
            unreachable!()
        };
        let call = |command| ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request: ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
        };
        let propose = Command::Propose {
            plan_id,
            base_revision: 0,
            lead: "lead".into(),
            tasks: vec![TaskSpec {
                id: "review".into(),
                assignee: "lead".into(),
                goal: "Review".into(),
                done_when: "Verdict recorded".into(),
                dependencies: vec![],
                access: TaskAccess::Read,
                expected_outputs: vec![],
            }],
        };
        execute(&registry, call(propose), ActionOrigin::Http)
            .await
            .unwrap();
        execute(
            &registry,
            call(Command::Approve {
                plan_id,
                revision: 1,
            }),
            ActionOrigin::Http,
        )
        .await
        .unwrap();
        let claim = call(Command::Claim {
            plan_id,
            assignee: "lead".into(),
        });
        let original = execute(&registry, claim.clone(), ActionOrigin::Http)
            .await
            .unwrap();
        let intact_retry = execute(&registry, claim.clone(), ActionOrigin::Http)
            .await
            .unwrap();
        assert_eq!(intact_retry, original);
        execute(
            &registry,
            call(Command::Cancel {
                plan_id,
                revision: 1,
                reason: "Cancelled by owner".into(),
            }),
            ActionOrigin::Http,
        )
        .await
        .unwrap();
        let revoked = execute(&registry, claim, ActionOrigin::Http)
            .await
            .unwrap_err();
        assert!(revoked.to_string().contains("no longer active"));
        registry.close_pane(lead).await.unwrap();
    }
}
