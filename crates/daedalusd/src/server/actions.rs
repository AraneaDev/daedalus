mod review;
use crate::registry::{Registry, TeamWorktreeRemoval, WorktreeRemoval};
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
    if !is_person(origin)
        && (kind == ActionKind::NotificationShow
            || matches!(&call.request, ActionRequest::FeedbackDraft { origin, .. } if origin != "agent"))
    {
        return Err(ProtoError::Unauthorized(
            "A custom notification or person draft requires human authorization.".into(),
        ));
    }
    if kind == ActionKind::PaneView {
        require_terminal_person(origin)?;
    }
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
                remove_clean_team_worktrees,
                reviewed_team_worktrees,
            } = &call.request
            {
                return close_workspace(
                    registry,
                    *workspace_id,
                    CloseFlags {
                        compose_down: *compose_down,
                        remove_worktree: *remove_worktree,
                        force_remove_worktree: *force_remove_worktree,
                        remove_clean_team_worktrees: *remove_clean_team_worktrees,
                        reviewed_team_worktrees: reviewed_team_worktrees.as_deref(),
                    },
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

/// What a close asks for besides closing.
pub(super) struct CloseFlags<'a> {
    pub(super) compose_down: bool,
    pub(super) remove_worktree: bool,
    pub(super) force_remove_worktree: bool,
    pub(super) remove_clean_team_worktrees: bool,
    pub(super) reviewed_team_worktrees: Option<&'a [daedalus_proto::agent_team::ReviewedWorktree]>,
}

/// Every close, typed or legacy, comes through here, so a running team is always stopped
/// before the workspace goes.
pub(super) async fn close_workspace(
    registry: &Registry,
    workspace_id: WorkspaceId,
    flags: CloseFlags<'_>,
    origin: ActionOrigin,
) -> Result<ActionReply, ProtoError> {
    let worktree = WorktreeRemoval::from_flags(flags.remove_worktree, flags.force_remove_worktree)?;
    let (result, committed) = registry
        .close_workspace_with_team(
            workspace_id,
            flags.compose_down,
            worktree,
            flags.remove_clean_team_worktrees,
            flags.reviewed_team_worktrees,
        )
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
    if matches!(
        request,
        ActionRequest::RecoveryList { .. }
            | ActionRequest::RecoveryGroup { .. }
            | ActionRequest::RecoveryOpen { .. }
            | ActionRequest::RecoveryDiscard { .. }
            | ActionRequest::RecoveryHistory { .. }
            | ActionRequest::RecoveryClear { .. }
    ) && !is_person(origin)
    {
        return Err(ProtoError::Unauthorized(
            "Only the person can access terminal recovery.".into(),
        ));
    }
    match request {
        ActionRequest::CommitAll {
            workspace_id,
            pane_id,
            revision,
            message,
            confirmed,
        } => {
            if !matches!(
                origin,
                ActionOrigin::Http | ActionOrigin::HumanAuthenticated
            ) || session.is_none()
                || !confirmed
            {
                return Err(ProtoError::Unauthorized(
                    "Commit all requires a local human session and explicit confirmation.".into(),
                ));
            }
            let value =
                review::commit(registry, workspace_id, pane_id, &revision, &message).await?;
            Ok((value, Some(workspace_id), true))
        }
        ActionRequest::ListChanges {
            workspace_id,
            pane_id,
        } => {
            let value = review::read(
                registry,
                origin,
                workspace_id,
                pane_id,
                review::Read::Changes,
            )
            .await?;
            Ok((value, Some(workspace_id), false))
        }
        ActionRequest::PreviewDiff {
            workspace_id,
            pane_id,
            revision,
            path,
            section,
        } => {
            let value = review::read(
                registry,
                origin,
                workspace_id,
                pane_id,
                review::Read::Diff {
                    revision,
                    path,
                    section,
                },
            )
            .await?;
            Ok((value, Some(workspace_id), false))
        }
        ActionRequest::ListFiles {
            workspace_id,
            pane_id,
            relative,
            offset,
        } => {
            let value = review::read(
                registry,
                origin,
                workspace_id,
                pane_id,
                review::Read::List { relative, offset },
            )
            .await?;
            Ok((value, Some(workspace_id), false))
        }
        ActionRequest::PreviewFile {
            workspace_id,
            pane_id,
            relative,
        } => {
            let value = review::read(
                registry,
                origin,
                workspace_id,
                pane_id,
                review::Read::Preview(relative),
            )
            .await?;
            Ok((value, Some(workspace_id), false))
        }
        ActionRequest::AutomationSaved { workspace_id } => {
            require_person(origin)?;
            Ok((
                ActionValue::Automation(registry.saved_automation_status(workspace_id).await?),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::AutomationStatus { workspace_id } => Ok((
            ActionValue::Automation(registry.automation_status(workspace_id).await?),
            Some(workspace_id),
            false,
        )),
        ActionRequest::AutomationRule { workspace_id, rule } => {
            require_person(origin)?;
            registry.set_automation_rule(workspace_id, rule).await?;
            Ok((
                ActionValue::Automation(registry.automation_status(workspace_id).await?),
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::AutomationLifetime {
            workspace_id,
            helper,
            stop_with_parent,
        } => {
            require_person(origin)?;
            registry
                .set_helper_lifetime(workspace_id, helper, stop_with_parent)
                .await?;
            Ok((
                ActionValue::Automation(registry.automation_status(workspace_id).await?),
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::TerminalPlacePane {
            workspace_id,
            pane_id,
            revision,
            destination,
        } => {
            require_terminal_person(origin)?;
            let target = registry
                .place_pane(workspace_id, pane_id, revision, destination)
                .await?;
            Ok((
                ActionValue::PanePlaced {
                    workspace_id: target,
                },
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::TerminalMovePane {
            workspace_id,
            pane_id,
            revision,
            destination,
            destination_revision,
        } => {
            require_terminal_person(origin)?;
            let layout = registry
                .move_pane(
                    workspace_id,
                    pane_id,
                    revision,
                    destination,
                    destination_revision,
                )
                .await?;
            Ok((ActionValue::TaskTrees(layout), Some(workspace_id), true))
        }
        ActionRequest::TerminalRecords { workspace_id } => {
            require_terminal_person(origin)?;
            Ok((
                ActionValue::Records(registry.terminal_records(workspace_id).await?),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::TerminalSaveRecords {
            workspace_id,
            revision,
            pane_id,
            labels,
            kept,
            remove,
        } => {
            require_terminal_person(origin)?;
            let records = registry
                .save_terminal_records(workspace_id, revision, pane_id, labels, kept, remove)
                .await?;
            Ok((ActionValue::Records(records), Some(workspace_id), true))
        }
        ActionRequest::TerminalTaskTrees { workspace_id } => {
            require_terminal_person(origin)?;
            Ok((
                ActionValue::TaskTrees(registry.terminal_task_trees(workspace_id).await?),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::TerminalSaveTaskTrees {
            workspace_id,
            layout,
        } => {
            require_terminal_person(origin)?;
            let saved = registry
                .save_task_layout(workspace_id, layout.tasks, Some(layout.trees))
                .await?;
            Ok((ActionValue::TaskTrees(saved), Some(workspace_id), true))
        }
        ActionRequest::TerminalTasks { workspace_id } => {
            require_terminal_person(origin)?;
            Ok((
                ActionValue::Tasks(registry.terminal_tasks(workspace_id).await?),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::TerminalSaveTasks {
            workspace_id,
            tasks,
        } => {
            require_terminal_person(origin)?;
            let saved = registry.save_terminal_tasks(workspace_id, tasks).await?;
            Ok((ActionValue::Tasks(saved), Some(workspace_id), true))
        }
        ActionRequest::TerminalNewShell {
            workspace_id,
            sibling,
            cwd,
            cols,
            rows,
        } => {
            require_terminal_person(origin)?;
            let pane = registry
                .new_shell(workspace_id, sibling, cwd, cols, rows, session)
                .await?;
            Ok((
                ResponsePayload::PaneSpawned(pane).into(),
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::TerminalPasteImage {
            workspace_id,
            pane_id,
            png,
        } => {
            require_terminal_person(origin)?;
            registry.paste_image(workspace_id, pane_id, png).await?;
            Ok((ResponsePayload::Ok.into(), Some(workspace_id), true))
        }
        ActionRequest::RecoveryList { workspace_id } => Ok((
            ActionValue::Recovery(registry.recovery_list(workspace_id).await?),
            Some(workspace_id),
            false,
        )),
        ActionRequest::RecoveryGroup {
            workspace_id,
            selected,
            cols,
            rows,
        } => {
            let outcomes = registry
                .recovery_group(workspace_id, selected, cols, rows)
                .await?;
            let changed = outcomes.iter().any(|outcome| outcome.pane.is_some());
            Ok((
                ActionValue::Recovered(outcomes),
                Some(workspace_id),
                changed,
            ))
        }
        ActionRequest::RecoveryOpen {
            workspace_id,
            pane_id,
            resume,
            cols,
            rows,
        } => {
            let pane = registry
                .recovery_open(workspace_id, pane_id, resume, cols, rows)
                .await?;
            Ok((
                ResponsePayload::PaneSpawned(pane).into(),
                Some(workspace_id),
                true,
            ))
        }
        ActionRequest::RecoveryDiscard {
            workspace_id,
            pane_id,
        } => {
            registry.recovery_discard(workspace_id, pane_id).await?;
            Ok((ResponsePayload::Ok.into(), Some(workspace_id), true))
        }
        ActionRequest::RecoveryHistory {
            workspace_id,
            enabled,
        } => {
            let changed = registry
                .recovery_history(workspace_id, Some(enabled))
                .await?;
            Ok((ResponsePayload::Ok.into(), Some(workspace_id), changed))
        }
        ActionRequest::RecoveryClear { workspace_id } => {
            let changed = registry.recovery_history(workspace_id, None).await?;
            Ok((ResponsePayload::Ok.into(), Some(workspace_id), changed))
        }
        ActionRequest::TerminalSetPinned {
            workspace_id,
            pane_id,
            pinned,
        } => {
            if !is_person(origin) {
                return Err(ProtoError::Unauthorized(
                    "Only the person can pin or unpin terminals.".into(),
                ));
            }
            let changed = registry
                .set_pane_pinned(workspace_id, pane_id, pinned)
                .await?;
            Ok((ResponsePayload::Ok.into(), Some(workspace_id), changed))
        }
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
        ActionRequest::TeamStart {
            workspace_id,
            name,
            agents,
            goal,
            extra_agents,
            cols,
            rows,
        } => {
            require_person(origin)?;
            let reply = registry
                .team_start(workspace_id, name, agents, goal, extra_agents, (cols, rows))
                .await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::AgentStart {
            workspace_id,
            agents,
            cols,
            rows,
        } => {
            require_person(origin)?;
            let reply = registry
                .agents_start(workspace_id, agents, (cols, rows))
                .await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::AgentRequestStart {
            workspace_id,
            request,
            agent,
            cols,
            rows,
        } => {
            require_person(origin)?;
            let reply = registry
                .agent_request_start(workspace_id, request, agent, (cols, rows))
                .await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::AgentRequestDecline {
            workspace_id,
            request,
            reason,
        } => {
            require_person(origin)?;
            let reply = registry
                .agent_request_decline(workspace_id, request, reason)
                .await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::TeamStop { workspace_id } => {
            require_person(origin)?;
            let reply = registry.team_stop(workspace_id).await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::TeamWorktrees { workspace_id } => {
            let reply = registry.team_worktrees(workspace_id).await?;
            Ok((
                ResponsePayload::AgentTeam(reply).into(),
                Some(workspace_id),
                false,
            ))
        }
        ActionRequest::TeamWorktreeRemove {
            workspace_id,
            path,
            reviewed_worktree,
            confirmed_changes,
            close_agent,
            delete_branch,
            confirm_unmerged,
        } => {
            require_person(origin)?;
            let reply = registry
                .team_worktree_remove(
                    workspace_id,
                    path,
                    TeamWorktreeRemoval {
                        reviewed_worktree,
                        confirmed_changes,
                        close_agent,
                        delete_branch,
                        confirm_unmerged,
                    },
                )
                .await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::TeamWorktreeRemoveClean { workspace_id } => {
            require_person(origin)?;
            let reply = registry.team_worktree_remove_clean(workspace_id).await?;
            Ok(team_reply(reply, workspace_id))
        }
        ActionRequest::TeamShapes {} => Ok((
            ResponsePayload::AgentTeam(registry.team_shapes()).into(),
            None,
            false,
        )),
        ActionRequest::TeamShapeSave { shape } => {
            require_person(origin)?;
            let reply = registry.team_shape_save(shape).await?;
            Ok((ResponsePayload::AgentTeam(reply).into(), None, true))
        }
        ActionRequest::TeamShapeDelete { name } => {
            require_person(origin)?;
            let reply = registry.team_shape_delete(&name).await?;
            Ok((ResponsePayload::AgentTeam(reply).into(), None, true))
        }
        ActionRequest::AgentSend { ref from, .. } => {
            require_person_to_send_as_person(from, origin)?;
            registry.execute_settings_action(request).await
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

/// Whether `origin` is the person. The origins are the ones plan approval accepts.
fn require_terminal_person(origin: ActionOrigin) -> Result<(), ProtoError> {
    if !is_person(origin) {
        return Err(ProtoError::Unauthorized(
            "Only the person can organize terminals or paste images.".into(),
        ));
    }
    Ok(())
}

fn is_person(origin: ActionOrigin) -> bool {
    matches!(
        origin,
        ActionOrigin::DaemonRpc | ActionOrigin::Http | ActionOrigin::HumanAuthenticated
    )
}

/// Team actions are the person's: an agent or an automation never starts, stops or changes a
/// team.
fn require_person(origin: ActionOrigin) -> Result<(), ProtoError> {
    if is_person(origin) {
        Ok(())
    } else {
        Err(ProtoError::Unauthorized(
            "Only the person can start, stop or change agent teams.".into(),
        ))
    }
}

/// A message from the person comes from the person: an agent or an automation sends under its
/// own name. Checked on the typed `agent.send` and on the agent bus request alike.
pub(super) fn require_person_to_send_as_person(
    from: &str,
    origin: ActionOrigin,
) -> Result<(), ProtoError> {
    if from != daedalus_proto::agent_bus::PERSON || is_person(origin) {
        Ok(())
    } else {
        Err(ProtoError::Unauthorized(
            "Only the person can send as the person.".into(),
        ))
    }
}

fn team_reply(
    reply: daedalus_proto::agent_team::Reply,
    workspace_id: WorkspaceId,
) -> (ActionValue, Option<WorkspaceId>, bool) {
    (
        ResponsePayload::AgentTeam(reply).into(),
        Some(workspace_id),
        true,
    )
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
    async fn phase_01_files_require_owner_and_live_pane() {
        let directory = tempfile::tempdir().unwrap();
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            tokio::sync::broadcast::channel(8).0,
        );
        let workspace_id = WorkspaceId::new();
        let pane_id = daedalus_proto::PaneId::new();
        for request in [
            ActionRequest::ListChanges {
                workspace_id,
                pane_id,
            },
            ActionRequest::PreviewDiff {
                workspace_id,
                pane_id,
                revision: "abc".into(),
                path: "secret".into(),
                section: daedalus_proto::actions_v2::DiffSection::Untracked,
            },
            ActionRequest::ListFiles {
                workspace_id,
                pane_id,
                relative: None,
                offset: 0,
            },
            ActionRequest::PreviewFile {
                workspace_id,
                pane_id,
                relative: "secret".into(),
            },
        ] {
            let call = ActionCall {
                request,
                session_id: None,
                request_id: None,
            };
            assert!(matches!(
                execute(
                    &registry,
                    call.clone(),
                    ActionOrigin::AutomationAuthenticated
                )
                .await,
                Err(ProtoError::Unauthorized(_))
            ));
            assert_eq!(
                execute(&registry, call, ActionOrigin::Http)
                    .await
                    .unwrap_err(),
                ProtoError::PaneNotFound(pane_id)
            );
        }
    }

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
                CloseFlags {
                    compose_down: false,
                    remove_worktree: false,
                    force_remove_worktree: true,
                    remove_clean_team_worktrees: false,
                    reviewed_team_worktrees: None,
                },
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

    #[tokio::test]
    async fn interactive_viewer_limits_automation_to_declared_agent_drafts() {
        use daedalus_proto::actions_v2::client_local::{ClientCommand, ClientType};
        let directory = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
        );
        let session = Uuid::new_v4();
        let client = registry.register_desktop(session).unwrap();
        registry
            .client_local_command(
                client.owner,
                ClientType::Desktop,
                ClientCommand::PollInteractive,
            )
            .await
            .unwrap();
        let send = |request| {
            execute(
                &registry,
                ActionCall {
                    request_id: Some(Uuid::new_v4()),
                    session_id: Some(session),
                    request,
                },
                ActionOrigin::AutomationAuthenticated,
            )
        };
        let draft = |origin: &str| ActionRequest::FeedbackDraft {
            origin: origin.into(),
            text: "Review".into(),
        };
        assert!(matches!(
            send(draft("person")).await,
            Err(ProtoError::Unauthorized(_))
        ));
        assert!(matches!(
            send(ActionRequest::NotificationShow {
                event_id: "id".into(),
                title: "Build".into(),
                body: "Passed".into(),
                corner: None,
                sound: None,
            })
            .await,
            Err(ProtoError::Unauthorized(_))
        ));
        assert!(send(draft("agent")).await.is_ok());
    }

    #[tokio::test]
    async fn person_actions_are_refused_for_automation() {
        let directory = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
        );
        let workspace_id = registry
            .create_workspace("Team".into(), directory.path().into(), Default::default())
            .await
            .unwrap()
            .id;
        let requests = [
            ActionRequest::AutomationSaved { workspace_id },
            ActionRequest::AutomationLifetime {
                workspace_id,
                helper: daedalus_proto::PaneId::new(),
                stop_with_parent: true,
            },
            ActionRequest::AutomationRule {
                workspace_id,
                rule: daedalus_proto::actions_v2::AutomationRule {
                    saved: None,
                    id: Uuid::new_v4(),
                    source: daedalus_proto::PaneId::new(),
                    trigger: "blocked".into(),
                    action: "record".into(),
                    target: None,
                    enabled: true,
                },
            },
            ActionRequest::TeamStart {
                workspace_id,
                name: "Team".into(),
                agents: Vec::new(),
                goal: None,
                extra_agents: 2,
                cols: 80,
                rows: 24,
            },
            ActionRequest::AgentStart {
                workspace_id,
                agents: Vec::new(),
                cols: 80,
                rows: 24,
            },
            ActionRequest::AgentRequestStart {
                workspace_id,
                request: Uuid::new_v4(),
                agent: None,
                cols: 80,
                rows: 24,
            },
            ActionRequest::AgentRequestDecline {
                workspace_id,
                request: Uuid::new_v4(),
                reason: None,
            },
            ActionRequest::TeamStop { workspace_id },
            ActionRequest::TeamWorktreeRemove {
                workspace_id,
                path: directory.path().join("worktree"),
                reviewed_worktree: None,
                confirmed_changes: Vec::new(),
                close_agent: false,
                delete_branch: false,
                confirm_unmerged: false,
            },
            ActionRequest::TeamWorktreeRemoveClean { workspace_id },
            ActionRequest::TeamShapeSave {
                shape: daedalus_proto::agent_team::TeamShape {
                    name: "Mine".into(),
                    rows: Vec::new(),
                },
            },
            ActionRequest::TeamShapeDelete {
                name: "Mine".into(),
            },
        ];
        // Every person-only team action, so dropping a check from one of them fails here.
        let mut ids: Vec<_> = requests.iter().map(ActionRequest::id).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            [
                "agent.request.decline",
                "agent.request.start",
                "agent.start",
                "automation.lifetime",
                "automation.rule",
                "automation.saved",
                "team.shape.delete",
                "team.shape.save",
                "team.start",
                "team.stop",
                "team.worktree.remove",
                "team.worktree.remove_clean",
            ]
        );
        for request in requests {
            let id = request.id();
            for origin in [
                ActionOrigin::AutomationAuthenticated,
                ActionOrigin::DesktopDeclared,
                ActionOrigin::CliDeclared,
                ActionOrigin::DaemonBackground,
                ActionOrigin::LocalHook,
            ] {
                let call = ActionCall {
                    request_id: Some(Uuid::new_v4()),
                    session_id: None,
                    request: request.clone(),
                };
                assert_eq!(
                    execute(&registry, call, origin).await,
                    Err(ProtoError::Unauthorized(
                        "Only the person can start, stop or change agent teams.".into()
                    )),
                    "{id} from {origin:?}"
                );
            }
            // The person gets past the check to the action's own answer.
            let call = ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: None,
                request,
            };
            assert!(
                !matches!(
                    execute(&registry, call, ActionOrigin::HumanAuthenticated).await,
                    Err(ProtoError::Unauthorized(_))
                ),
                "{id} from the person"
            );
        }
        registry.close_all().await;
    }

    #[tokio::test]
    async fn only_the_person_sends_as_the_person() {
        use daedalus_proto::ClientMessage;
        use daedalus_proto::agent_bus::PERSON;
        let directory = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
        );
        let workspace_id = registry
            .create_workspace("Send".into(), directory.path().into(), Default::default())
            .await
            .unwrap()
            .id;
        let builder = registry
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
                    name: "builder".into(),
                    pane: builder,
                    model: None,
                    client: None,
                    deliver_brief: false,
                },
            )
            .await
            .unwrap();
        let typed = || ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request: ActionRequest::AgentSend {
                workspace_id,
                from: PERSON.into(),
                to: "builder".into(),
                text: "From the person".into(),
            },
        };
        let legacy = || ClientMessage::AgentBus {
            workspace_id,
            request: Request::Send {
                from: PERSON.into(),
                to: "builder".into(),
                text: "From the person".into(),
            },
        };
        let filter = super::super::subscription::Subscription::default();
        let refused: Result<(), ProtoError> = Err(ProtoError::Unauthorized(
            "Only the person can send as the person.".into(),
        ));
        for origin in [
            ActionOrigin::AutomationAuthenticated,
            ActionOrigin::DesktopDeclared,
            ActionOrigin::CliDeclared,
            ActionOrigin::DaemonBackground,
            ActionOrigin::LocalHook,
        ] {
            assert_eq!(
                execute(&registry, typed(), origin).await.map(|_| ()),
                refused,
                "agent.send from {origin:?}"
            );
            assert_eq!(
                super::super::dispatch::dispatch_request(&registry, &filter, legacy(), origin)
                    .await
                    .map(|_| ()),
                refused,
                "agent bus send from {origin:?}"
            );
        }
        for origin in [
            ActionOrigin::DaemonRpc,
            ActionOrigin::Http,
            ActionOrigin::HumanAuthenticated,
        ] {
            execute(&registry, typed(), origin).await.unwrap();
            super::super::dispatch::dispatch_request(&registry, &filter, legacy(), origin)
                .await
                .unwrap();
        }
        registry.close_pane(builder).await.unwrap();
        registry.close_all().await;
    }
}

#[cfg(all(test, unix))]
mod recovery_tests;
