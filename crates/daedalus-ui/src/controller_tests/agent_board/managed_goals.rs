use super::*;

#[test]
fn managed_goal_submission_preserves_the_selected_team_and_goal_id_on_retry() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_bus::Participant;
    use daedalus_proto::agent_plan::{self, Command};
    use daedalus_ui::agent_board::{Field, PlanAction};

    let mut w = Workbench::new();
    let ws = workspace("Managed goal");
    let id = ws.id;
    let other = workspace("Another workspace");
    let other_id = other.id;
    w.app.state.set_workspaces(vec![ws, other]);
    w.app.state.agent_board.plans_supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentPlan {
        ticket,
        request: ActionRequest::AgentPlanGet { workspace_id },
        ..
    } = w.command()
    else {
        panic!("opening the board should read the typed plan snapshot");
    };
    assert_eq!(workspace_id, id);

    let participant = |name: &str, online| Participant {
        name: name.into(),
        pane: PaneId::new(),
        online,
        client: None,
        model: None,
        nudges: true,
        last_output_at: None,
        role: None,
        auto_approve: false,
        branch: None,
        agent_state: None,
        last_line: None,
    };
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(agent_plan::Board {
            lead: Some("lead".into()),
            participants: vec![
                participant("lead", true),
                participant("builder", true),
                participant("offline", false),
            ],
            ..Default::default()
        })),
    });
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| { item.action == Some(Action::Plan(PlanAction::NewGoal)) })
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::NewGoal));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Field(Field::Goal, session))
    );
    w.app.commit_text("Deliver patch".into());
    w.app
        .activate_agent_board(Action::Plan(PlanAction::ToggleTeammate(
            session,
            "offline".into(),
        )));
    w.app.activate_agent_board(Action::Submit);

    let UiCommand::AgentPlan {
        ticket,
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
        ..
    } = w.command()
    else {
        panic!("submitting a goal should use the typed plan action");
    };
    assert_eq!(workspace_id, id);
    let Command::Create {
        goal, lead, team, ..
    } = &command
    else {
        panic!("expected the create command");
    };
    assert_eq!(goal, "Deliver patch");
    assert_eq!(lead, "lead");
    assert_eq!(team, &["builder"]);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Request interrupted.".into())),
    });
    w.app.activate_agent_board(Action::Submit);
    let UiCommand::AgentPlan {
        request: ActionRequest::AgentPlanApply { command: retry, .. },
        scope,
        ..
    } = w.command()
    else {
        panic!("retry should resubmit the same goal directly");
    };
    assert_eq!(command, retry);
    assert!(scope.is_current());
    w.app.state.select_workspace(other_id);
    assert!(!scope.is_current());
}

#[test]
fn a_retained_outcome_without_its_brief_can_seed_an_editable_follow_up() {
    use daedalus_proto::agent_bus::{Event, EventKind, Outcome};
    use daedalus_ui::agent_board::{Appearance, Field, Tab};

    let mut w = Workbench::new();
    let ws = workspace("Retained history");
    let id = ws.id;
    let task_id = uuid::Uuid::new_v4();
    let result = "Waiting for a decision\n\nKeep the investigation open.";
    w.app.state.set_workspaces(vec![ws]);
    let snapshot = Board {
        recent: vec![Event {
            sequence: 600,
            kind: EventKind::TaskFinished {
                task: task_id,
                name: "builder".into(),
                outcome: Outcome::Blocked,
                result: result.into(),
            },
            at_ms: 0,
        }],
        ..Default::default()
    };
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::Tab(Tab::Activity));
    let ticket = board_request(&w, id, Request::Timeline { after: 0 });
    let page = daedalus_proto::agent_bus::EventPage {
        cursor: 600,
        gap: true,
        events: snapshot.recent.clone(),
    };
    board_detail(
        &mut w,
        id,
        ticket,
        daedalus_proto::agent_bus::Reply::Timeline { page },
    );
    board_reply(&mut w, id, ticket, Ok(snapshot));
    w.app.activate_agent_board(Action::ResultDetails(600));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label.contains(&task_id.to_string()))
    );
    let layout = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1100., 780.),
        1.,
    );
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.action == Some(Action::ResultDetails(600))
                && item.appearance == Appearance::Selected)
    );
    let body: Vec<_> = layout
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::ResultBody)
        .collect();
    let [first, second] = body.as_slice() else {
        panic!("expected two visible result lines");
    };
    assert_eq!(first.label, "Waiting for a decision");
    assert_eq!(second.label, "Keep the investigation open.");
    assert_eq!(second.rect.y - first.rect.y, 2. * first.rect.height);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ResultDetails(600))
    );
    w.app.activate_agent_board(Action::ResultDetails(600));
    w.app.activate_agent_board(Action::FollowUp(600));
    let editor = w.app.state.agent_board.editor.as_mut().unwrap();
    assert_eq!(editor.context.as_deref(), Some(result));
    assert!(editor.value(Field::Goal).is_empty());
    editor.set_value(Field::Goal, "Resolve dependency".into());
    assert_eq!(editor.value(Field::Goal), "Resolve dependency");
}

#[test]
fn desktop_recovery_requires_writer_confirmation_and_preserves_the_attempt_id() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_bus::Participant;
    use daedalus_proto::agent_plan::{
        self, Artifact, ArtifactKind, Attempt, Command, PlanStatus, TaskResult, TaskStatus,
        WriteHold,
    };
    use daedalus_ui::agent_board::{EditorKind, PlanAction, PlanView};

    let mut w = Workbench::new();
    let ws = workspace("Interrupted writer");
    let pane = ws.panes[0].id;
    let mut plan = managed_plan(PlanStatus::Running, TaskStatus::Interrupted);
    let plan_id = plan.id;
    let attempt_id = uuid::Uuid::new_v4();
    plan.tasks[0].attempts.push(Attempt {
        id: attempt_id,
        assignee: "builder".into(),
        pane,
        outcome: None,
        result: Some(TaskResult {
            summary: "Patch available for a retry".into(),
            artifacts: vec![Artifact {
                kind: ArtifactKind::WorkspacePath,
                value: "src/lib.rs".into(),
            }],
        }),
        started_at_ms: 0,
    });
    let id = start_managed_board(
        &mut w,
        ws,
        agent_plan::Board {
            active: Some(plan),
            participants: vec![
                Participant {
                    name: "builder".into(),
                    pane,
                    online: false,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                },
                Participant {
                    name: "reviewer".into(),
                    pane: PaneId::new(),
                    online: false,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                },
                Participant {
                    name: "unselected".into(),
                    pane: PaneId::new(),
                    online: true,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                },
            ],
            write_holds: vec![WriteHold {
                pane,
                can_confirm: true,
            }],
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Overview)));
    assert!(
        rendered_board(&w).items.iter().all(|item| {
            item.action != Some(Action::Edit(EditorKind::ConfirmPlanStopped(pane)))
        })
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Task(
            plan_id,
            "patch".into(),
        ))));
    let layout = rendered_board(&w);
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.label.contains("src/lib.rs"))
    );
    let recovery = layout
        .items
        .iter()
        .find_map(|item| match &item.action {
            Some(action @ Action::Edit(EditorKind::RecoverPlan { .. })) => Some(action.clone()),
            _ => None,
        })
        .unwrap();
    w.app.activate_agent_board(recovery);
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let choices = rendered_board(&w);
    assert!(
        choices
            .items
            .iter()
            .all(|item| !item.label.contains("unselected"))
    );
    assert!(choices.items.iter().any(|item| {
        item.label.contains("reviewer")
            && item.label.contains("Offline")
            && item.action
                == Some(Action::Plan(PlanAction::SelectAssignee(
                    session,
                    Some("reviewer".into()),
                )))
    }));
    assert!(
        choices
            .items
            .iter()
            .all(|item| item.action != Some(Action::Submit))
    );
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle(), "writer recovery must wait for confirmation");
    w.app
        .activate_agent_board(Action::Plan(PlanAction::SelectAssignee(
            session,
            Some("reviewer".into()),
        )));
    w.app
        .activate_agent_board(Action::Plan(PlanAction::ConfirmStopped(session)));
    w.app.activate_agent_board(Action::Submit);
    let UiCommand::AgentPlan {
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
        ..
    } = w.command()
    else {
        panic!("recovery should send a typed plan command");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(
        command,
        Command::Recover {
            plan_id,
            task_id: "patch".into(),
            attempt_id,
            assignee: Some("reviewer".into()),
            confirm_stopped: true,
        }
    );
}
