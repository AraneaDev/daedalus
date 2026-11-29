use super::*;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_bus::{Outcome, Participant, Reply};
use daedalus_proto::agent_plan::{
    self, Approval, Artifact, ArtifactKind, Attempt, Command, PlanStatus, Recovery, TaskAccess,
    TaskResult, TaskStatus, WriteHold,
};
use daedalus_ui::agent_board::{Appearance, EditorKind, Field, PlanAction, PlanView};

fn plan_read(w: &Workbench, id: WorkspaceId) -> uuid::Uuid {
    let UiCommand::AgentPlan {
        ticket,
        request: ActionRequest::AgentPlanGet { workspace_id },
    } = w.command()
    else {
        panic!("expected a typed board read");
    };
    assert_eq!(workspace_id, id);
    ticket
}

fn plan_write(w: &Workbench, id: WorkspaceId, expected: Command) -> uuid::Uuid {
    let UiCommand::AgentPlan {
        ticket,
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
    } = w.command()
    else {
        panic!("expected a typed plan mutation");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(command, expected);
    ticket
}

fn snapshot(w: &mut Workbench, id: WorkspaceId, ticket: uuid::Uuid, board: agent_plan::Board) {
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(board)),
    });
}

fn refresh(w: &mut Workbench, id: WorkspaceId) -> uuid::Uuid {
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    plan_read(w, id)
}

fn click(w: &mut Workbench, action: Action) {
    assert!(
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&action)),
        "board has no visible control for {action:?}"
    );
    w.app.activate_agent_board(action);
}

fn open(w: &mut Workbench, view: PlanView) {
    click(w, Action::Plan(PlanAction::Open(view)));
}

fn shown(w: &Workbench, expected: &str) -> bool {
    rendered_board(w)
        .items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .contains(expected)
}

fn participant(name: &str, pane: PaneId, online: bool) -> Participant {
    Participant {
        name: name.into(),
        pane,
        online,
    }
}

#[test]
fn send_back_requires_a_note_and_refresh_retires_a_superseded_draft() {
    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let mut board = agent_plan::Board {
        active: Some(plan.clone()),
        ..Default::default()
    };
    let id = start_managed_board(&mut w, workspace("Revision feedback"), board.clone());
    let plan_id = plan.id;
    assert!(shown(&w, "Review revision 2"));
    open(&mut w, PlanView::Plan(plan_id));
    open(&mut w, PlanView::Task(plan_id, "patch".into()));
    assert!(shown(&w, "Proposed · patch · Write"));
    open(&mut w, PlanView::Plan(plan_id));
    let first = EditorKind::SendPlanBack {
        plan_id,
        revision: 2,
    };
    click(&mut w, Action::Edit(first.clone()));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Field(Field::Note, session))
    );
    assert!(shown(&w, "Send revision 2 back"));
    click(&mut w, Action::Submit);
    assert!(w.idle());
    assert!(shown(&w, "Enter revision note"));

    let read = refresh(&mut w, id);
    plan.revision = 3;
    board.active = Some(plan.clone());
    snapshot(&mut w, id, read, board.clone());
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(shown(&w, "The goal changed"));
    assert!(shown(&w, "Approve revision 3"));
    w.app.activate_agent_board(Action::Edit(first));
    assert!(w.app.state.agent_board.editor.is_none());

    click(
        &mut w,
        Action::Edit(EditorKind::SendPlanBack {
            plan_id,
            revision: 3,
        }),
    );
    w.app.commit_text("Add a test for retries".into());
    click(&mut w, Action::Submit);
    assert!(shown(&w, "Saving plan changes"));
    let write = plan_write(
        &w,
        id,
        Command::SendBack {
            plan_id,
            revision: 3,
            note: "Add a test for retries".into(),
        },
    );
    plan.status = PlanStatus::WaitingForPlan;
    plan.feedback = Some("Add a test for retries".into());
    board.active = Some(plan);
    snapshot(&mut w, id, write, board);
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(shown(&w, "Revision feedback · Add a test for retries"));
    assert!(shown(&w, "daedalus-ctl agent plan status"));
    assert!(shown(&w, "Copy lead command"));
    assert!(!shown(&w, "Approve revision"));
    assert_eq!(
        daedalus_ui::agent_board::plans::lead_command(id),
        format!("daedalus-ctl agent plan status --workspace {id}"),
    );
}

#[test]
fn cancellation_preserves_history_and_stopped_writer_requires_explicit_confirmation() {
    let mut w = Workbench::new();
    let ws = workspace("Cancel active writer");
    let pane = ws.panes[0].id;
    let mut plan = managed_plan(PlanStatus::Running, TaskStatus::Running);
    let plan_id = plan.id;
    plan.approval = Some(Approval {
        revision: 2,
        origin: ActionOrigin::HumanAuthenticated,
    });
    plan.tasks[0].attempts.push(Attempt {
        id: uuid::Uuid::new_v4(),
        assignee: "builder".into(),
        pane,
        outcome: None,
        result: None,
    });
    let mut board = agent_plan::Board {
        active: Some(plan.clone()),
        participants: vec![participant("builder", pane, true)],
        write_holds: vec![WriteHold {
            pane,
            can_confirm: false,
        }],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    open(&mut w, PlanView::Plan(plan_id));
    assert!(shown(&w, "Revision 2 approved by Authenticated operator"));
    assert!(shown(&w, "In progress · 1"));
    click(
        &mut w,
        Action::Edit(EditorKind::CancelPlan {
            plan_id,
            revision: 2,
        }),
    );
    assert!(shown(&w, "Cancelling stops scheduling and invalidates"));
    click(&mut w, Action::Submit);
    assert!(w.idle());
    assert!(shown(&w, "Enter cancellation reason"));
    w.app.commit_text("Pause checkout writes".into());
    click(&mut w, Action::Submit);
    let write = plan_write(
        &w,
        id,
        Command::Cancel {
            plan_id,
            revision: 2,
            reason: "Pause checkout writes".into(),
        },
    );
    board.active = None;
    plan.status = PlanStatus::Cancelled;
    plan.cancellation_reason = Some("Pause checkout writes".into());
    plan.tasks[0].status = TaskStatus::Cancelled;
    board.history = vec![plan];
    snapshot(&mut w, id, write, board.clone());
    assert!(shown(&w, "Cancellation reason · Pause checkout writes"));
    assert!(shown(&w, "Cancelled · 1"));
    assert!(!shown(&w, "Cancel goal"));
    open(&mut w, PlanView::Overview);
    assert!(shown(&w, "Recent goals"));
    assert!(shown(&w, "Cancelled · Deliver and review a patch"));
    assert!(shown(&w, "Open writer pane"));
    assert!(!shown(&w, "Review stopped pane"));
    open(&mut w, PlanView::Plan(plan_id));
    open(&mut w, PlanView::Overview);

    let read = refresh(&mut w, id);
    board.participants[0].online = false;
    board.write_holds[0].can_confirm = true;
    snapshot(&mut w, id, read, board.clone());
    click(&mut w, Action::Edit(EditorKind::ConfirmPlanStopped(pane)));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    assert!(!shown(&w, "Resume write scheduling"));
    click(&mut w, Action::Plan(PlanAction::ConfirmStopped(session)));
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.action == Some(Action::Plan(PlanAction::ConfirmStopped(session)))
            && item.appearance == Appearance::Selected
    }));
    click(&mut w, Action::Submit);
    let write = plan_write(&w, id, Command::ConfirmStopped { pane });
    board.write_holds.clear();
    snapshot(&mut w, id, write, board);
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(!shown(&w, "Write task recovery"));
    assert!(shown(&w, "Register an open Agent terminal"));
}

#[test]
fn running_and_completed_plans_expose_state_groups_and_prerequisite_results() {
    let mut w = Workbench::new();
    let ws = workspace("Exact handoff");
    let pane = ws.panes[0].id;
    let builder_pane = PaneId::new();
    let retiring_pane = PaneId::new();
    let mut plan = managed_plan(PlanStatus::Running, TaskStatus::Done);
    let plan_id = plan.id;
    let old = uuid::Uuid::new_v4();
    plan.tasks[0].attempts = vec![
        Attempt {
            id: old,
            assignee: "builder".into(),
            pane: builder_pane,
            outcome: None,
            result: None,
        },
        Attempt {
            id: uuid::Uuid::new_v4(),
            assignee: "builder".into(),
            pane: builder_pane,
            outcome: Some(Outcome::Completed),
            result: Some(TaskResult {
                summary: "Patch and tests ready".into(),
                artifacts: vec![
                    Artifact {
                        kind: ArtifactKind::GitCommit,
                        value: "123456789abc".into(),
                    },
                    Artifact {
                        kind: ArtifactKind::TestSummary,
                        value: "All 17 passed".into(),
                    },
                ],
            }),
        },
    ];
    plan.tasks[0].recoveries = vec![Recovery {
        attempt_id: old,
        assignee: "builder".into(),
        origin: ActionOrigin::Http,
    }];
    let mut review = plan.tasks[0].clone();
    review.spec.id = "review".into();
    review.spec.assignee = "reviewer".into();
    review.spec.goal = "Review the exact commit".into();
    review.spec.done_when = "Record an approval verdict".into();
    review.spec.access = TaskAccess::Read;
    review.spec.dependencies = vec!["patch".into()];
    review.spec.expected_outputs.clear();
    review.status = TaskStatus::Blocked;
    review.recoveries.clear();
    review.attempts = vec![Attempt {
        id: uuid::Uuid::new_v4(),
        assignee: "reviewer".into(),
        pane,
        outcome: Some(Outcome::Blocked),
        result: Some(TaskResult {
            summary: "Manual check needed".into(),
            artifacts: vec![],
        }),
    }];
    let mut format_task = plan.tasks[0].clone();
    format_task.spec.id = "format".into();
    format_task.spec.goal = "Format the checkout".into();
    format_task.status = TaskStatus::WaitingForWriter;
    format_task.attempts.clear();
    format_task.recoveries.clear();
    plan.tasks.extend([review, format_task]);
    let mut board = agent_plan::Board {
        active: Some(plan.clone()),
        participants: vec![
            participant("reviewer", pane, true),
            participant("builder", builder_pane, true),
        ],
        write_holds: vec![WriteHold {
            pane: retiring_pane,
            can_confirm: false,
        }],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    open(&mut w, PlanView::Plan(plan_id));
    assert!(shown(&w, "Done · 1"));
    assert!(shown(&w, "Blocked · 1"));
    assert!(shown(&w, "Waiting for writer · 1"));
    assert!(shown(&w, "Read-only · reviewer · Review the exact commit"));
    open(&mut w, PlanView::Task(plan_id, "review".into()));
    assert!(shown(&w, "Record an approval verdict"));
    assert!(shown(&w, "Git commit · 123456789abc"));
    assert!(shown(&w, "Tests · All 17 passed"));
    assert!(shown(&w, "Manual check needed"));
    w.app.state.focus_role_shortcut(PaneRole::Service);
    assert_ne!(w.app.state.focused_pane_id(), Some(pane));
    click(&mut w, Action::Focus(pane));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));
    w.app.open_agent_board();
    open(&mut w, PlanView::Task(plan_id, "patch".into()));
    assert!(shown(&w, "1 · builder · Superseded"));
    assert!(shown(&w, "2 · builder · Done"));
    assert!(shown(&w, "Recovery · builder · Browser"));

    open(&mut w, PlanView::Plan(plan_id));
    let retry = refresh(&mut w, id);
    plan.tasks[1].recoveries = vec![Recovery {
        attempt_id: plan.tasks[1].attempts[0].id,
        assignee: "reviewer".into(),
        origin: ActionOrigin::DesktopDeclared,
    }];
    plan.tasks[1].status = TaskStatus::WaitingForAssignee;
    board.participants[0].online = false;
    board.active = Some(plan.clone());
    snapshot(&mut w, id, retry, board.clone());
    assert!(shown(&w, "Waiting for assignee · 1"));

    let available = refresh(&mut w, id);
    plan.tasks[1].status = TaskStatus::Ready;
    board.participants[0].online = true;
    board.active = Some(plan.clone());
    snapshot(&mut w, id, available, board.clone());
    assert!(shown(&w, "Ready · 1"));

    let read = refresh(&mut w, id);
    plan.status = PlanStatus::Completed;
    plan.tasks[1].status = TaskStatus::Done;
    plan.tasks[2].status = TaskStatus::Done;
    board.active = None;
    board.write_holds.clear();
    board.history = vec![plan];
    snapshot(&mut w, id, read, board);
    assert!(shown(&w, "Completed · Revision 2"));
    assert!(shown(&w, "Done · 3"));
}

#[test]
fn reconnect_discards_retired_reads_and_preserves_new_goal_choices() {
    let mut w = Workbench::new();
    let ws = workspace("Reconnect goal draft");
    let lead = ws.panes[0].id;
    let reviewer = PaneId::new();
    let builder = PaneId::new();
    let mut board = agent_plan::Board {
        participants: vec![
            participant("lead", lead, true),
            participant("reviewer", reviewer, true),
            participant("builder", builder, true),
        ],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    w.app.state.agent_board.supported = true;
    w.app.poll_agent_board(Instant::now());
    let standalone = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, standalone, Ok(Board::default()));
    assert!(shown(&w, "Workspace plans"));
    click(&mut w, Action::Plan(PlanAction::NewGoal));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.commit_text("Verify reconnect".into());
    click(
        &mut w,
        Action::Plan(PlanAction::SelectLead(session, "reviewer".into())),
    );
    click(
        &mut w,
        Action::Plan(PlanAction::ToggleTeammate(session, "lead".into())),
    );

    // Keep the negotiated plan lane active across a transport reconnect.
    w.app.state.agent_board.supported = false;
    let retired = refresh(&mut w, id);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(shown(&w, "Reconnect to review workspace plans"));
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_agent_board(Instant::now());
    let read = plan_read(&w, id);
    assert_ne!(retired, read);
    snapshot(&mut w, id, retired, agent_plan::Board::default());
    assert!(w.app.state.agent_board.plans.board.is_none());
    board.participants[2].online = false;
    snapshot(&mut w, id, read, board.clone());
    assert!(shown(&w, "Remove offline teammate builder"));
    assert!(!shown(&w, "Create goal"));
    click(
        &mut w,
        Action::Plan(PlanAction::ToggleTeammate(session, "builder".into())),
    );
    assert!(shown(&w, "Create goal"));

    click(&mut w, Action::Submit);
    let write = plan_write(
        &w,
        id,
        Command::Create {
            plan_id: session,
            goal: "Verify reconnect".into(),
            lead: "reviewer".into(),
            team: vec!["lead".into()],
        },
    );
    let mut plan = managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready);
    plan.id = session;
    plan.goal = "Verify reconnect".into();
    plan.lead = "reviewer".into();
    plan.team = vec!["lead".into()];
    plan.revision = 0;
    plan.tasks.clear();
    board.active = Some(plan);
    snapshot(&mut w, id, write, board);
    assert!(shown(&w, "Waiting for plan · Revision 0"));
    click(&mut w, Action::Plan(PlanAction::Open(PlanView::Overview)));
    click(&mut w, Action::Plan(PlanAction::Close));
    assert!(w.app.state.agent_board.plans.view.is_none());
}

#[test]
fn narrow_plan_pages_keep_task_labels_and_navigation_visible() {
    use daedalus_ui::{agent_board, layout::Rect};

    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    plan.goal = "审阅".repeat(30);
    let id = start_managed_board(
        &mut w,
        workspace("Narrow plan review"),
        agent_plan::Board {
            active: Some(plan),
            ..Default::default()
        },
    );
    open(&mut w, PlanView::Plan(plan_id));
    let bounds = Rect::new(0., 0., 280., 260.);
    let mut seen = Vec::new();
    loop {
        let page = agent_board::layout(&w.app.state, bounds, 1.);
        assert!(
            page.items
                .iter()
                .all(|item| item.rect.bottom() <= bounds.bottom())
        );
        assert!(page.items.iter().any(|item| item.label == "Back"));
        if w.app.state.agent_board.first > 0 {
            assert!(
                page.items
                    .iter()
                    .any(|item| { matches!(item.action, Some(Action::Page(step)) if step < 0) })
            );
        }
        seen.extend(page.items.iter().map(|item| item.label.clone()));
        let Some(step) = page.items.iter().find_map(|item| match item.action {
            Some(Action::Page(step)) if step > 0 => Some(step as usize),
            _ => None,
        }) else {
            break;
        };
        let panel = &mut w.app.state.agent_board;
        let next = (panel.first + step).min(page.max_first);
        assert!(next > panel.first, "Next must advance the visible rows");
        panel.first = next;
    }
    assert!(seen.iter().any(|label| label == "Approve revision 2"));
    assert!(
        seen.iter()
            .any(|label| label == "Write · builder · Write the patch")
    );
    open(&mut w, PlanView::Overview);
    open(&mut w, PlanView::Plan(plan_id));
    open(&mut w, PlanView::Task(plan_id, "patch".into()));

    let read = refresh(&mut w, id);
    snapshot(&mut w, id, read, agent_plan::Board::default());
    assert!(shown(&w, "This task is no longer available"));
    open(&mut w, PlanView::Plan(plan_id));
    assert!(shown(&w, "This plan is no longer available"));
}

#[test]
fn daemon_without_plan_support_closes_the_plan_editor_and_keeps_standalone_board() {
    let mut w = Workbench::new();
    let pane = PaneId::new();
    let id = start_managed_board(
        &mut w,
        workspace("Legacy daemon"),
        agent_plan::Board {
            participants: vec![participant("lead", pane, true)],
            ..Default::default()
        },
    );
    w.app
        .handle_daemon_event(UiEvent::AgentPlanCapability(true));
    click(&mut w, Action::Plan(PlanAction::NewGoal));
    assert!(w.app.state.agent_board.editor.is_some());
    w.app
        .handle_daemon_event(UiEvent::AgentPlanCapability(false));
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(w.app.state.agent_board.plans.board.is_none());
    w.app.state.agent_board.supported = true;
    w.app.poll_agent_board(Instant::now());
    let legacy = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, legacy, Ok(Board::default()));
    assert!(shown(&w, "Agent Board"));
    assert!(!shown(&w, "New goal"));
    assert!(w.idle());
}

#[test]
fn opening_plans_keeps_a_late_standalone_claim_out_of_the_plan_view() {
    let mut w = Workbench::new();
    let ws = workspace("Tasks and plans");
    let id = ws.id;
    let worker = participant("builder", ws.panes[0].id, true);
    let mut task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: worker.name.clone(),
        goal: "Review terminal output".into(),
        done_when: "Send the result".into(),
        artifacts: vec![],
        claimed: false,
    };
    let mut standalone = Board {
        participants: vec![worker.clone()],
        tasks: vec![task.clone()],
        ..Board::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, standalone.clone());

    w.app.state.agent_board.plans_supported = true;
    w.app.poll_agent_board(Instant::now());
    let read = plan_read(&w, id);
    snapshot(
        &mut w,
        id,
        read,
        agent_plan::Board {
            participants: vec![worker.clone()],
            ..Default::default()
        },
    );

    let claim = Request::Claim { name: worker.name };
    click(&mut w, Action::Request(claim.clone()));
    let ticket = board_request(&w, id, claim);
    open(&mut w, PlanView::Overview);

    task.claimed = true;
    standalone.tasks = vec![task.clone()];
    board_detail(&mut w, id, ticket, Reply::Claimed { task: Some(task) });
    board_reply(&mut w, id, ticket, Ok(standalone));
    assert!(w.app.state.agent_board.details.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Plan(PlanAction::Close))
    );
    click(&mut w, Action::Plan(PlanAction::Close));
    assert!(shown(&w, "Review terminal output"));
    assert!(shown(&w, "In progress · 1"));
}
