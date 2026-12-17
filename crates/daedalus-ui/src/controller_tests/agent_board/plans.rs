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
        ..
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
        ..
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
    let shows = |board: &daedalus_ui::agent_board::BoardLayout| {
        board
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&action))
    };
    // Needs you items past the first few scroll inside the band.
    let mut board = rendered_board(w);
    while !shows(&board)
        && let Some(scroll) = board
            .needs_you_scroll
            .as_ref()
            .filter(|scroll| scroll.offset < scroll.max_offset)
    {
        w.app.state.agent_board.needs_you_offset = scroll.offset + scroll.page_step();
        board = rendered_board(w);
    }
    assert!(shows(&board), "board has no visible control for {action:?}");
    w.app.activate_agent_board(action);
}

fn open(w: &mut Workbench, view: PlanView) {
    use daedalus_ui::agent_board::{Drawer, GoalView};
    // The header goal line opens the goal history while no goal is active.
    let history = Action::OpenDrawer(Drawer::Goal(GoalView::History));
    if view == PlanView::Overview && w.app.state.agent_board.goal_line_action() == history {
        click(w, history);
    } else if view == PlanView::Overview {
        w.app
            .activate_agent_board(Action::Plan(PlanAction::Open(view)));
    } else {
        click(w, Action::Plan(PlanAction::Open(view)));
    }
}

/// The goal drawer's plan table, row by row, with empty cells left out.
fn table_rows(w: &Workbench) -> Vec<Vec<String>> {
    let mut rows: Vec<(f32, Vec<String>)> = Vec::new();
    for item in rendered_board(w).items {
        if !matches!(
            item.appearance,
            Appearance::TableHeading | Appearance::TableCell
        ) {
            continue;
        }
        match rows.last_mut() {
            Some((y, cells)) if *y == item.rect.y => cells.push(item.label),
            _ => rows.push((item.rect.y, vec![item.label])),
        }
    }
    rows.into_iter().map(|(_, cells)| cells).collect()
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

/// How many controls or cells read exactly `label`: the count the old "Done · 3" headings gave.
fn count_of(w: &Workbench, label: &str) -> usize {
    rendered_board(w)
        .items
        .iter()
        .filter(|item| item.label == label)
        .count()
}

fn participant(name: &str, pane: PaneId, online: bool) -> Participant {
    Participant {
        name: name.into(),
        pane,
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
    }
}

#[test]
fn refresh_in_plans_reports_a_failed_plan_read_after_the_board_reply() {
    let mut w = Workbench::new();
    let ws = workspace("Plan refresh feedback");
    let id = start_managed_board(&mut w, ws, agent_plan::Board::default());
    show_standalone_snapshot(&mut w, id, Board::default());
    open(&mut w, PlanView::Overview);
    click(&mut w, Action::CheckBoard);
    let read = board_request(&w, id, Request::Board);
    let plan = plan_read(&w, id);
    board_reply(&mut w, id, read, Ok(Board::default()));
    assert!(shown(&w, "Refreshing board…"));
    assert!(!shown(&w, "Board refreshed."));
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket: plan,
        result: Box::new(Err("Plan unavailable.".into())),
    });
    assert!(shown(&w, "Could not refresh goal plans. Plan unavailable."));
    assert!(!shown(&w, "Board refreshed."));
}

#[test]
fn board_revision_review_keeps_decisions_visible_below_task_details() {
    use daedalus_ui::{agent_board::layout, layout::Rect};
    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let mut dependent = plan.tasks[0].clone();
    dependent.spec.id = "review".into();
    dependent.spec.goal = "Review the patch".into();
    dependent.spec.assignee = "reviewer".into();
    dependent.spec.access = TaskAccess::Read;
    dependent.spec.dependencies = vec!["patch".into()];
    plan.tasks.push(dependent);
    let ws = workspace("Revision review");
    let pane = ws.panes[0].id;
    let board = agent_plan::Board {
        active: Some(plan.clone()),
        participants: vec![
            participant("builder", pane, false),
            participant("reviewer", pane, true),
        ],
        ..Default::default()
    };
    start_managed_board(&mut w, ws, board);
    open(&mut w, PlanView::Plan(plan.id));
    // The review shows its pill and the plan as a table: "#", "Task", "Agent", "Access",
    // "After", where "After" names the rows a task waits for.
    assert!(shown(&w, &daedalus_proto::board_copy::goal_pill(&plan)));
    let cells = table_rows(&w);
    assert_eq!(cells[0], ["#", "Task", "Agent", "Access", "After"]);
    assert_eq!(cells[1], ["1", "Write the patch", "builder", "Write"]);
    assert_eq!(
        cells[2],
        ["2", "Review the patch", "reviewer", "Read-only", "1"]
    );
    open(&mut w, PlanView::Task(plan.id, "patch".into()));
    w.app.state.agent_board.work_offset = 1000.;
    let view = layout(&w.app.state, Rect::new(0., 0., 390., 360.), 1.);
    let footer = view.editor_footer.expect("visible revision actions");
    for title in ["Approve revision 2", "Send back…"] {
        let control = view
            .items
            .iter()
            .find(|item| item.label == title)
            .expect(title);
        assert!(control.rect.y >= footer.y && control.rect.bottom() <= 360.);
    }
    assert!(
        view.items
            .iter()
            .all(|item| item.label != "New goal" && item.label != "Propose task")
    );
}

#[test]
fn send_back_requires_a_note_and_refresh_preserves_it_for_a_new_review() {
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
    w.app.commit_text("Preserve my feedback".into());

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
    let editor = w.app.state.agent_board.editor.as_mut().unwrap();
    assert_eq!(editor.value(Field::Note), "Preserve my feedback");
    editor.set_value(Field::Note, "Add a test for retries".into());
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
        daedalus_ui::agent_board::plan_queries::lead_command(id),
        format!("daedalus-ctl agent plan status --workspace {id}"),
    );
}

#[test]
fn blocked_write_can_retry_while_another_task_uses_the_same_pane() {
    let mut w = Workbench::new();
    let ws = workspace("Shared writer");
    let pane = ws.panes[0].id;
    let mut plan = managed_plan(PlanStatus::Running, TaskStatus::Blocked);
    let plan_id = plan.id;
    let attempt_id = uuid::Uuid::new_v4();
    let mut running = plan.tasks[0].clone();
    running.spec.id = "format".into();
    running.spec.goal = "Format files".into();
    running.status = TaskStatus::Running;
    let attempt = Attempt {
        id: uuid::Uuid::new_v4(),
        assignee: "builder".into(),
        pane,
        outcome: None,
        result: None,
        started_at_ms: 0,
    };
    running.attempts.push(attempt.clone());
    plan.tasks.push(running);
    plan.tasks[0].attempts.push(Attempt {
        id: attempt_id,
        outcome: Some(Outcome::Blocked),
        result: Some(TaskResult {
            summary: "Missing input".into(),
            artifacts: vec![],
        }),
        ..attempt
    });
    let board = agent_plan::Board {
        active: Some(plan),
        participants: vec![participant("builder", pane, true)],
        write_holds: vec![WriteHold {
            pane,
            can_confirm: false,
        }],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board);
    w.app.state.agent_board.supported = true;
    w.app.state.agent_board.snapshot = Some(Board::default());
    let recovery = attention_action(&mut w, "Review recovery");
    assert!(!shown(&w, "Previous write terminal"));
    click(&mut w, recovery);
    click_label(&mut w, "Retry or reassign");
    click(&mut w, Action::Submit);
    plan_write(
        &w,
        id,
        Command::Recover {
            plan_id,
            task_id: "patch".into(),
            attempt_id,
            assignee: None,
            confirm_stopped: false,
        },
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
        started_at_ms: 0,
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
    assert_eq!(count_of(&w, "In progress"), 1);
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
    // Re-pinned: the state headings carried a count; the goal's pill and its one task name the state.
    assert_eq!(count_of(&w, "Cancelled"), 2);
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
    assert!(shown(&w, "Open an Agent"));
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
            started_at_ms: 0,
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
            started_at_ms: 0,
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
        started_at_ms: 0,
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
    // Each row carries its state under it.
    for status in ["Done", "Blocked", "Waiting for writer"] {
        assert_eq!(count_of(&w, status), 1, "{status}");
    }
    assert!(
        table_rows(&w)
            .iter()
            .any(|row| row[1..4] == ["Review the exact commit", "reviewer", "Read-only"])
    );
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
    assert_eq!(count_of(&w, "Waiting for assignee"), 1);

    let available = refresh(&mut w, id);
    plan.tasks[1].status = TaskStatus::Ready;
    board.participants[0].online = true;
    board.active = Some(plan.clone());
    snapshot(&mut w, id, available, board.clone());
    assert_eq!(count_of(&w, "Ready"), 1);

    let read = refresh(&mut w, id);
    plan.status = PlanStatus::Completed;
    plan.tasks[1].status = TaskStatus::Done;
    plan.tasks[2].status = TaskStatus::Done;
    board.active = None;
    board.write_holds.clear();
    board.history = vec![plan];
    snapshot(&mut w, id, read, board);
    assert!(shown(&w, "Completed · Revision 2"));
    assert_eq!(count_of(&w, "Done"), 3);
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
    board_reply(
        &mut w,
        id,
        standalone,
        Ok(Board {
            orchestrator: Some("reviewer".into()),
            ..Board::default()
        }),
    );
    load_timeline(
        &mut w,
        id,
        Board {
            orchestrator: Some("reviewer".into()),
            ..Board::default()
        },
    );
    // The header goal line is a button sized to its label, not a full-width bar.
    let items = rendered_board(&w).items;
    let goal_line = items
        .iter()
        .find(|item| item.action == Some(w.app.state.agent_board.goal_line_action()))
        .unwrap();
    assert_eq!(goal_line.label, "No active goal");
    assert!(goal_line.rect.width <= 160.);
    open(&mut w, PlanView::Overview);
    assert!(shown(&w, "No goals yet."));
    assert!(rendered_board(&w).items.iter().any(|item| {
        // The drawer's Close fits its label.
        item.action == Some(Action::CloseDrawer) && item.label == "Close" && item.rect.width <= 128.
    }));
    click(&mut w, Action::CloseDrawer);
    click(&mut w, Action::Plan(PlanAction::NewGoal));
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.plan_lead, "reviewer");
    assert_eq!(draft.plan_team, ["lead", "builder"]);
    let session = draft.session;
    w.app.commit_text("Verify reconnect".into());
    let lead_picker = Action::Plan(PlanAction::GoalLeadPicker(session));
    let field_height = rendered_board(&w)
        .items
        .iter()
        .find(|item| item.action == Some(lead_picker.clone()))
        .unwrap()
        .rect
        .height;
    assert_eq!(field_height, 34.);
    click(&mut w, lead_picker.clone());
    click(
        &mut w,
        Action::Plan(PlanAction::SelectLead(session, "lead".into())),
    );
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.plan_team, ["builder"]);
    click(&mut w, lead_picker);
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
    assert!(shown(&w, "Teammate · builder · offline"));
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
    open(&mut w, PlanView::Overview);
    click(&mut w, Action::CloseDrawer);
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
                .all(|item| item.visible_rect().bottom() <= bounds.bottom())
        );
        assert!(page.items.iter().any(|item| item.label == "Close"));
        seen.extend(page.items.iter().map(|item| item.label.clone()));
        let scroll = page.drawer_scroll.as_ref().unwrap();
        if scroll.offset >= scroll.max_offset {
            break;
        }
        assert!(scroll.scrollbar.is_some());
        w.app.state.agent_board.drawer_offset = scroll.offset + scroll.page_step();
    }
    assert!(seen.iter().any(|label| label == "Approve revision 2"));
    assert!(seen.iter().any(|label| label == "Write the patch"));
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
    load_timeline(&mut w, id, Board::default());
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
        claimed_at_ms: None,
        created_at_ms: 0,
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

    // Claim next is in the agent's drawer.
    open_agent_drawer(&mut w, id, &worker.name, standalone.clone());
    let claim = Request::Claim { name: worker.name };
    click(&mut w, Action::Request(claim.clone()));
    let ticket = board_request(&w, id, claim);
    open(&mut w, PlanView::Overview);

    task.claimed = true;
    standalone.tasks = vec![task.clone()];
    board_detail(&mut w, id, ticket, Reply::Claimed { task: Some(task) });
    board_reply(&mut w, id, ticket, Ok(standalone));
    assert!(w.app.state.agent_board.details.is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDrawer));
    click(&mut w, Action::CloseDrawer);
    assert!(shown(&w, "Review terminal output"));
    assert!(shown(&w, "In progress · 1"));
}

/// The Needs you control whose label contains `label`, scrolling the band to it.
fn attention_action(w: &mut Workbench, label: &str) -> Action {
    let shows = |board: &daedalus_ui::agent_board::BoardLayout| {
        board.items.iter().any(|item| {
            board.region_of(item) == daedalus_ui::agent_board::Region::NeedsYou
                && item.label == label
        })
    };
    w.app.state.agent_board.needs_you_offset = 0.;
    // Every decision, not just the first three.
    w.app.state.agent_board.needs_you_expanded = true;
    let mut board = rendered_board(w);
    while !shows(&board)
        && let Some(scroll) = board
            .needs_you_scroll
            .as_ref()
            .filter(|scroll| scroll.offset < scroll.max_offset)
    {
        w.app.state.agent_board.needs_you_offset = scroll.offset + scroll.page_step();
        board = rendered_board(w);
    }
    w.app.state.agent_board.needs_you_offset = 0.;
    let actions: Vec<_> = board
        .items
        .iter()
        .filter(|item| board.region_of(item) == daedalus_ui::agent_board::Region::NeedsYou)
        .filter(|item| item.label == label)
        .cloned()
        .filter_map(|item| item.action)
        .collect();
    assert_eq!(
        actions.len(),
        1,
        "expected one attention control for {label}"
    );
    actions.into_iter().next().unwrap()
}

#[test]
fn board_decision_queue_keeps_approvals_above_the_standalone_recipient_filter() {
    let scenarios: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    let scenario = &scenarios["board_decision_queue"];
    let seed = &scenario["seed"];
    let expected = &scenario["expected"];
    let mut w = Workbench::new();
    let ws = workspace("Decision queue");
    let lead = participant(
        seed["participants"][0].as_str().unwrap(),
        ws.panes[0].id,
        true,
    );
    let worker = participant(
        seed["participants"][1].as_str().unwrap(),
        ws.panes[1].id,
        true,
    );
    let reviewer = participant(
        seed["participants"][2].as_str().unwrap(),
        PaneId::new(),
        true,
    );
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    plan.goal = seed["goal"].as_str().unwrap().into();
    let next = format!(
        "Next · {}",
        daedalus_proto::board_copy::you_review_revision(plan.revision)
    );
    start_managed_board(
        &mut w,
        ws,
        agent_plan::Board {
            active: Some(plan),
            participants: vec![lead.clone(), worker.clone(), reviewer.clone()],
            ..Default::default()
        },
    );
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: lead.name.clone(),
        to: worker.name.clone(),
        goal: seed["proposal"].as_str().unwrap().into(),
        done_when: "Check for missing steps".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let queued = Task {
        id: uuid::Uuid::new_v4(),
        to: reviewer.name.clone(),
        goal: seed["queued"].as_str().unwrap().into(),
        ..proposal.clone()
    };
    let panel = &mut w.app.state.agent_board;
    panel.supported = true;
    panel.snapshot = Some(Board {
        orchestrator: Some(lead.name.clone()),
        participants: vec![lead, worker, reviewer],
        proposals: vec![proposal.clone()],
        tasks: vec![queued.clone()],
        ..Default::default()
    });

    assert_eq!(
        rendered_board(&w)
            .items
            .iter()
            .filter(|item| item.label == proposal.goal)
            .count(),
        1,
        "each proposal should appear only in the workspace decision queue"
    );
    let filter = seed["recipientFilter"].as_str().unwrap();
    w.app
        .activate_agent_board(Action::FilterWork(Some(filter.into())));
    assert!(shown(
        &w,
        &daedalus_proto::board_copy::showing_tasks_for(filter)
    ));
    assert!(shown(&w, expected["decisionSection"].as_str().unwrap()));
    // The work reads by stage, one column each.
    for column in expected["workColumns"].as_array().unwrap() {
        let heading = format!("{} · ", column.as_str().unwrap());
        assert!(
            rendered_board(&w).items.iter().any(|item| item.appearance
                == daedalus_ui::agent_board::Appearance::ColumnHeading
                && item.label.starts_with(&heading)),
            "{heading}"
        );
    }
    // The header goal line opens the goals now.
    let active = w
        .app
        .state
        .agent_board
        .plans
        .board
        .as_ref()
        .unwrap()
        .active
        .as_ref();
    assert!(shown(&w, &daedalus_proto::board_copy::goal_line(active)));
    // Work shows the three columns; the goal's next step is in the goal drawer.
    assert!(!shown(&w, &next));
    assert!(shown(&w, &queued.goal));
    attention_action(&mut w, "Review");
    let review = attention_action(&mut w, "Review task");
    click(&mut w, review.clone());
    assert!(shown(&w, &proposal.done_when));
    click(&mut w, Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused, Some(review));
    open(&mut w, PlanView::Overview);
    assert!(shown(&w, &next));
}

#[test]
fn attention_items_route_and_deduplicate() {
    use daedalus_ui::agent_board::Details;

    let mut w = Workbench::new();
    let ws = workspace("Agent attention");
    let writer = ws.panes[0].id;
    let live_writer = ws.panes[1].id;
    let retained = PaneId::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Inspect the checkout".into(),
        done_when: "Post a summary".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let queued = Task {
        id: uuid::Uuid::new_v4(),
        ..proposal.clone()
    };
    let mut plan_board = agent_plan::Board {
        active: Some(plan.clone()),
        participants: vec![participant("builder", writer, false)],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, plan_board.clone());
    let panel = &mut w.app.state.agent_board;
    panel.supported = true;
    panel.refresh_at = Some(Instant::now() + std::time::Duration::from_secs(60));
    panel.snapshot = Some(Board {
        proposals: vec![proposal.clone()],
        tasks: vec![
            queued.clone(),
            Task {
                id: uuid::Uuid::new_v4(),
                claimed: true,
                ..proposal.clone()
            },
        ],
        participants: vec![
            participant("builder", writer, false),
            participant("someone else", live_writer, true),
        ],
        ..Default::default()
    });

    assert!(shown(&w, "Needs you"));
    w.app
        .activate_agent_board(Action::FilterWork(Some("someone else".into())));
    assert!(!shown(&w, "Review recovery"));
    let task = attention_action(&mut w, "Review task");
    let revision = attention_action(&mut w, "Review");
    let reconnect = attention_action(&mut w, "Reconnect participant");
    assert!(shown(&w, "2 active assignments"));
    let actions: Vec<_> = rendered_board(&w)
        .items
        .into_iter()
        .filter_map(|item| item.action)
        .collect();
    let order = |target: &Action| actions.iter().position(|action| action == target).unwrap();
    // The revision leads, then the proposals, then the agents to reconnect.
    assert!(order(&revision) < order(&task) && order(&task) < order(&reconnect));
    click(&mut w, task.clone());
    assert_eq!(
        w.app.state.agent_board.details,
        Some(Details::Task(proposal.id))
    );
    assert!(shown(&w, "Post a summary"));
    click(&mut w, Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused, Some(task.clone()));
    w.app.activate_agent_board(Action::FilterWork(None));
    click(&mut w, task);
    let wide = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1440., 780.),
        1.,
    );
    let other = Action::TaskDetails(queued.id);
    assert!(
        wide.items
            .iter()
            .any(|item| item.action.as_ref() == Some(&other))
    );
    w.app.activate_agent_board(other.clone());
    click(&mut w, Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused, Some(other));

    click(&mut w, reconnect.clone());
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().kind,
        EditorKind::Reconnect("builder".into())
    );
    click(&mut w, Action::CancelEdit);
    // Cancelling an editor opened from Needs you returns focus there and leaves no opener behind.
    assert_eq!(w.app.state.agent_board.focused, Some(reconnect.clone()));
    assert_eq!(w.app.state.agent_board.drawer_return, None);
    assert!(w.app.state.agent_board.drawer_return_below.is_empty());
    click(&mut w, revision.clone());
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan_id))
    );
    assert!(shown(&w, "Approve revision 2"));
    open(&mut w, PlanView::Task(plan_id, "patch".into()));
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan_id))
    );
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    assert_eq!(w.app.state.agent_board.focused, Some(revision.clone()));
    assert_eq!(w.app.state.agent_board.plans.view, None);

    plan.revision += 1;
    plan_board.active = Some(plan.clone());
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, plan_board.clone());
    w.app.activate_agent_board(revision);
    assert_eq!(w.app.state.agent_board.plans.view, None);
    let updated_revision = attention_action(&mut w, "Review");
    click(&mut w, updated_revision);
    assert!(shown(&w, "Approve revision 3"));
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);

    plan.status = PlanStatus::Running;
    plan.tasks[0].status = TaskStatus::Interrupted;
    let attempt = Attempt {
        id: uuid::Uuid::new_v4(),
        assignee: "builder".into(),
        pane: writer,
        outcome: None,
        result: None,
        started_at_ms: 0,
    };
    plan.tasks[0].attempts.push(attempt.clone());
    let mut waiting = plan.tasks[0].clone();
    waiting.spec.id = "wait".into();
    waiting.spec.goal = "Wait for a prerequisite".into();
    waiting.status = TaskStatus::WaitingOnPrerequisites;
    plan.tasks.push(waiting);
    plan_board.active = Some(plan.clone());
    plan_board.write_holds = vec![
        WriteHold {
            pane: writer,
            can_confirm: true,
        },
        WriteHold {
            pane: retained,
            can_confirm: true,
        },
        WriteHold {
            pane: live_writer,
            can_confirm: false,
        },
    ];
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, plan_board.clone());
    // A task waiting on its prerequisites is work, not a decision.
    let board = rendered_board(&w);
    assert!(!board.items.iter().any(|item| {
        item.label == "Wait for a prerequisite"
            && board.region_of(item) == daedalus_ui::agent_board::Region::NeedsYou
    }));
    let recovery = attention_action(&mut w, "Review recovery");
    let hold = attention_action(&mut w, "Confirm terminal stopped");
    click(&mut w, recovery.clone());
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Task(plan_id, "patch".into()))
    );
    click(
        &mut w,
        Action::Edit(EditorKind::RecoverPlan {
            plan_id,
            task_id: "patch".into(),
            attempt_id: attempt.id,
            needs_confirmation: true,
        }),
    );
    click(&mut w, Action::CancelEdit);
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    click(&mut w, hold);
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().kind,
        EditorKind::ConfirmPlanStopped(retained)
    );
    click(&mut w, Action::CancelEdit);

    plan.tasks[0].attempts.push(Attempt {
        id: uuid::Uuid::new_v4(),
        ..attempt
    });
    plan_board.active = Some(plan);
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, plan_board);
    w.app.activate_agent_board(recovery);
    assert_eq!(w.app.state.agent_board.plans.view, None);
    assert!(w.idle());

    let writer_terminal = attention_action(&mut w, "Open terminal");
    click(&mut w, writer_terminal);
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));
    assert_eq!(w.app.state.focused_pane_id(), Some(live_writer));
}

#[test]
fn managed_attention_retains_last_snapshot_and_focus_when_refresh_fails() {
    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    let mut board = agent_plan::Board {
        active: Some(plan.clone()),
        ..Default::default()
    };
    let id = start_managed_board(
        &mut w,
        workspace("Attention refresh failure"),
        board.clone(),
    );
    w.app.state.agent_board.supported = true;
    w.app.state.agent_board.refresh_at = Some(Instant::now() + std::time::Duration::from_secs(60));
    w.app.state.agent_board.snapshot = Some(Board::default());
    let revision = attention_action(&mut w, "Review");
    click(&mut w, revision.clone());
    let detail_focus = w.app.state.agent_board.focused.clone();
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan_id))
    );

    let ticket = refresh(&mut w, id);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Plan read failed".into())),
    });
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan_id))
    );
    assert_eq!(w.app.state.agent_board.focused, detail_focus);
    assert!(shown(&w, "Approve revision 2"));
    assert!(shown(&w, "Plan read failed"));
    click(&mut w, Action::CloseDrawer);
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&revision));
    assert_eq!(attention_action(&mut w, "Review"), revision);
    assert!(shown(&w, "Goal plans · Plan read failed"));

    plan.revision = 3;
    board.active = Some(plan);
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, board);
    assert!(!shown(&w, "Plan read failed"));
    assert!(!shown(&w, "Revision 2 awaits approval."));
    let updated = attention_action(&mut w, "Review");
    click(&mut w, updated);
    assert!(shown(&w, "Approve revision 3"));
}

#[test]
fn attention_focus_returns_to_the_available_tasks_control() {
    use daedalus_ui::{agent_board, layout::Rect};

    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let mut board = agent_plan::Board {
        active: Some(plan.clone()),
        ..Default::default()
    };
    let id = start_managed_board(&mut w, workspace("Attention keyboard focus"), board.clone());
    w.app.state.agent_board.supported = true;
    w.app.state.agent_board.refresh_at = Some(Instant::now() + std::time::Duration::from_secs(60));
    w.app.state.agent_board.snapshot = Some(Board::default());
    let control = attention_action(&mut w, "Review");
    let access_tree = |w: &Workbench| {
        let layout = w.app.layout_for(ViewportMetrics {
            size: winit::dpi::PhysicalSize::new(720, 780),
            scale_factor: 1.,
            cell: (8., 18.),
        });
        accessibility::workbench_tree_with_layout(
            &w.app.state,
            720.,
            780.,
            1.,
            &mut accessibility::TerminalControls::default(),
            None,
            Some(&layout),
        )
    };
    w.app.focus_agent_board(control.clone());
    let tree = access_tree(&w);
    let (node_id, node) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Review") && node.description().is_some())
        .unwrap();
    assert_eq!(
        node.description(),
        Some(
            format!(
                "{}. {}",
                daedalus_proto::board_copy::revision_title(
                    plan.revision,
                    plan.tasks.len(),
                    &plan.lead
                ),
                plan.goal
            )
            .as_str()
        ),
    );
    assert_eq!(tree.focus, *node_id);
    plan.goal.push_str(" with a teammate");
    board.active = Some(plan.clone());
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, board.clone());
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&control));
    assert_eq!(access_tree(&w).focus, *node_id);

    click(&mut w, control.clone());
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&control));
    // A short phone: the decision's buttons wrap under its text and the column scrolls.
    let bounds = Rect::new(0., 0., 420., 400.);
    let tasks = agent_board::layout(&w.app.state, bounds, 1.5);
    let attention = tasks
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&control))
        .unwrap();
    let title = tasks
        .items
        .iter()
        .find(|item| item.appearance == Appearance::AttentionTitle)
        .unwrap();
    let reason = tasks
        .items
        .iter()
        .find(|item| item.label == plan.goal)
        .unwrap();
    assert!(title.rect.bottom() <= reason.rect.y);
    assert!(reason.rect.bottom() <= attention.rect.y);
    assert!(attention.rect.right() <= bounds.right());
    assert!(
        tasks
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&control))
    );
    assert!(tasks.work_scroll.as_ref().unwrap().scrollbar.is_some());

    click(&mut w, control);
    let mut labels = Vec::new();
    let back = loop {
        let review = agent_board::layout(&w.app.state, bounds, 1.5);
        let back = review
            .items
            .iter()
            .find(|item| item.label == "Close")
            .and_then(|item| item.action.clone())
            .expect("Close remains visible");
        assert!(
            review
                .items
                .iter()
                .all(|item| item.visible_rect().bottom() <= bounds.bottom())
        );
        labels.extend(review.items.into_iter().map(|item| item.label));
        let scroll = review.drawer_scroll.as_ref().unwrap();
        if scroll.offset >= scroll.max_offset {
            break back;
        }
        assert!(scroll.scrollbar.is_some());
        w.app.state.agent_board.drawer_offset = scroll.offset + scroll.page_step();
    };
    assert!(
        !labels
            .iter()
            .any(|label| matches!(label.as_str(), "Previous" | "Next"))
    );
    assert!(labels.iter().any(|label| label == "Approve revision 2"));
    plan.status = PlanStatus::Running;
    board.active = Some(plan);
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, board);
    w.app.activate_agent_board(back);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(w.app.state.agent_board.region_focus())
    );
    assert!(
        !rendered_board(&w)
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Attention(_))))
    );
}

#[test]
fn attention_marks_a_missing_writer_terminal_unavailable() {
    let mut w = Workbench::new();
    let ws = workspace("Attention writer close");
    let pane = ws.panes[0].id;
    let mut board = agent_plan::Board {
        write_holds: vec![WriteHold {
            pane,
            can_confirm: false,
        }],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    w.app.state.agent_board.supported = true;
    w.app.state.agent_board.refresh_at = Some(Instant::now() + std::time::Duration::from_secs(60));
    w.app.state.agent_board.snapshot = Some(Board::default());
    let control = attention_action(&mut w, "Open terminal");
    w.app.focus_agent_board(control.clone());
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: pane });
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(w.app.state.agent_board.region_focus())
    );
    let metrics = ViewportMetrics {
        size: (440, 780).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        440.,
        780.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    let (_, button) = tree
        .nodes
        .iter()
        // The writer's row, not an agent card's Open terminal.
        .find(|(_, node)| node.label() == Some("Open terminal") && node.description().is_some())
        .unwrap();
    assert!(button.is_disabled());
    assert!(!button.supports_action(accesskit::Action::Click));
    assert!(!button.supports_action(accesskit::Action::Focus));
    assert!(
        button
            .description()
            .unwrap()
            .contains("Terminal unavailable")
    );
    w.app.activate_agent_board(control);
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));

    board.write_holds[0].can_confirm = true;
    let ticket = refresh(&mut w, id);
    snapshot(&mut w, id, ticket, board);
    let confirm = attention_action(&mut w, "Confirm terminal stopped");
    click(&mut w, confirm);
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().kind,
        EditorKind::ConfirmPlanStopped(pane)
    );
}

/// Activates the control labelled `text`, preferring the open drawer's over the board's.
fn click_label(w: &mut Workbench, text: &str) {
    let board = rendered_board(w);
    let labelled = || board.items.iter().filter(|item| item.label == text);
    let action = labelled()
        .find(|item| board.region_of(item) == daedalus_ui::agent_board::Region::Drawer)
        .or_else(|| labelled().next())
        .and_then(|item| item.action.clone())
        .unwrap_or_else(|| panic!("expected control {text}"));
    w.app.activate_agent_board(action);
}

fn show_standalone_snapshot(w: &mut Workbench, id: WorkspaceId, board: Board) {
    w.app.state.agent_board.supported = true;
    w.app.poll_agent_board(Instant::now());
    let ticket = poll_read(w, id);
    board_reply(w, id, ticket, Ok(board.clone()));
    if w.app.state.agent_board.timeline_loading {
        load_timeline(w, id, board);
    }
}

fn refresh_goal_plan(w: &mut Workbench, id: WorkspaceId) -> uuid::Uuid {
    let panel = &mut w.app.state.agent_board;
    panel.refresh_at = panel
        .plans
        .refresh_at
        .map(|at| at + std::time::Duration::from_secs(60));
    refresh(w, id)
}

fn lose_goal_create_reply(w: &mut Workbench, id: WorkspaceId) -> (uuid::Uuid, uuid::Uuid) {
    click_label(w, "New goal");
    w.app.commit_text("Recover the submitted goal".into());
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    click_label(w, "Create goal");
    let write = plan_write(
        w,
        id,
        Command::Create {
            plan_id: session,
            goal: "Recover the submitted goal".into(),
            lead: "lead".into(),
            team: vec![],
        },
    );
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket: write,
        result: Box::new(Err("The Create reply timed out.".into())),
    });
    assert!(shown(w, "The Create reply timed out."));
    (session, write)
}

#[test]
fn lost_create_reply_recovers_only_the_current_submitted_goal() {
    for close_draft in [false, true] {
        let mut w = Workbench::new();
        let ws = workspace("Lost goal response");
        let mut board = agent_plan::Board {
            participants: vec![participant("lead", ws.panes[0].id, true)],
            ..Default::default()
        };
        let id = start_managed_board(&mut w, ws, board.clone());
        let (session, write) = lose_goal_create_reply(&mut w, id);
        let mut plan = managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready);
        plan.team.clear();
        plan.tasks.clear();
        if close_draft {
            click(&mut w, Action::CancelEdit);
            assert!(w.app.state.agent_board.editor.is_none());
            let ticket = refresh_goal_plan(&mut w, id);
            snapshot(&mut w, id, ticket, board.clone());
            click_label(&mut w, "New goal");
            w.app.commit_text("A replacement draft".into());
        } else {
            board.active = Some(plan.clone());
            let ticket = refresh_goal_plan(&mut w, id);
            snapshot(&mut w, id, ticket, board.clone());
            assert!(shown(&w, "Another goal is active"));
            assert!(!shown(&w, "Copy lead brief"));
            assert_eq!(
                w.app.state.agent_board.editor.as_ref().unwrap().session,
                session
            );
        }

        plan.id = session;
        plan.goal = "Recover the submitted goal".into();
        board.active = Some(plan);
        let ticket = refresh_goal_plan(&mut w, id);
        snapshot(&mut w, id, write, board.clone());
        snapshot(&mut w, WorkspaceId::new(), ticket, board.clone());
        assert!(w.app.state.agent_board.editor.is_some());
        snapshot(&mut w, id, ticket, board);
        assert!(w.idle());
        if close_draft {
            let editor = w.app.state.agent_board.editor.as_ref().unwrap();
            assert_ne!(editor.session, session);
            assert_eq!(editor.value(Field::Goal), "A replacement draft");
            assert!(!shown(&w, "Copy lead brief"));
        } else {
            assert!(w.app.state.agent_board.editor.is_none());
            let plans = &w.app.state.agent_board.plans;
            assert_eq!(plans.view, Some(PlanView::Plan(session)));
            assert!(plans.error.is_none());
            assert!(!plans.write_error);
            assert!(shown(&w, "Open lead terminal"));
            assert!(shown(&w, "Copy lead brief"));
        }
    }
}

#[test]
fn lost_create_reply_opens_the_matching_archived_goal_without_a_lead_handoff() {
    let mut w = Workbench::new();
    let ws = workspace("Archived goal response");
    let mut board = agent_plan::Board {
        participants: vec![participant("lead", ws.panes[0].id, true)],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    let (session, _) = lose_goal_create_reply(&mut w, id);
    let mut archived = managed_plan(PlanStatus::Completed, TaskStatus::Done);
    archived.id = session;
    archived.goal = "Recover the submitted goal".into();
    board.history = vec![archived];
    board.active = Some(managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready));

    let ticket = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, ticket, board);

    let panel = &w.app.state.agent_board;
    assert!(panel.editor.is_none());
    assert_eq!(panel.plans.view, Some(PlanView::Plan(session)));
    assert!(panel.plans.error.is_none());
    assert!(shown(&w, "Recover the submitted goal"));
    assert!(!shown(&w, "Open lead terminal"));
    assert!(!shown(&w, "Copy lead brief"));
    assert!(w.idle());
}

#[test]
fn lost_create_reply_waits_until_the_goal_draft_is_restored() {
    let mut w = Workbench::new();
    let mut ws = workspace("Restore the submitted goal");
    let lead = ws.panes[0].id;
    let spare = PaneId::new();
    ws.panes.push(daedalus_proto::PaneSummary {
        id: spare,
        ..ws.panes[0].clone()
    });
    let mut board = agent_plan::Board {
        participants: vec![participant("lead", lead, true)],
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, board.clone());
    show_standalone_snapshot(
        &mut w,
        id,
        Board {
            participants: board.participants.clone(),
            ..Default::default()
        },
    );
    let (session, _) = lose_goal_create_reply(&mut w, id);
    click_label(&mut w, "Add existing terminal");

    let mut plan = managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready);
    plan.id = session;
    plan.goal = "Recover the submitted goal".into();
    plan.team.clear();
    plan.tasks.clear();
    board.active = Some(plan);
    let ticket = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, ticket, board.clone());
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().kind,
        EditorKind::Join(spare)
    );
    assert!(!shown(&w, "Copy lead brief"));

    click_label(&mut w, "Back");
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        session
    );
    w.app.poll_agent_board(Instant::now());
    let ticket = plan_read(&w, id);
    snapshot(&mut w, id, ticket, board);
    assert!(w.idle());
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(shown(&w, "Copy lead brief"));
}

#[test]
fn register_existing_terminal_preserves_the_goal_editor() {
    let mut w = Workbench::new();
    let mut ws = workspace("Goal with existing terminals");
    let lead = ws.panes[0].id;
    let new_agent = || daedalus_proto::PaneSummary {
        id: PaneId::new(),
        ..ws.panes[0].clone()
    };
    let builder = new_agent();
    let reviewer = new_agent();
    let observer = new_agent();
    let offline = new_agent();
    ws.panes.extend([
        builder.clone(),
        reviewer.clone(),
        observer.clone(),
        offline.clone(),
    ]);
    let participants = vec![
        participant("lead", lead, true),
        participant("builder", builder.id, true),
        participant("offline", offline.id, false),
    ];
    let mut plan_board = agent_plan::Board {
        lead: Some("lead".into()),
        participants: participants.clone(),
        ..Default::default()
    };
    let mut board = Board {
        orchestrator: Some("lead".into()),
        participants,
        ..Default::default()
    };
    let id = start_managed_board(&mut w, ws, plan_board.clone());
    show_standalone_snapshot(&mut w, id, board.clone());
    let offline_terminal = daedalus_ui::agent_board::pane_name(&w.app.state, offline.id);
    assert!(
        !rendered_board(&w)
            .items
            .iter()
            .any(|item| { item.action == Some(Action::Edit(EditorKind::Join(offline.id))) })
    );
    click(
        &mut w,
        Action::Edit(EditorKind::Reconnect("offline".into())),
    );
    assert!(shown(&w, &offline_terminal));
    click(&mut w, Action::CancelEdit);
    click_label(&mut w, "New goal");
    assert!(!shown(
        &w,
        &format!("Add existing terminal · {offline_terminal}")
    ));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.commit_text("Verify the release".into());
    let assert_draft = |w: &Workbench| {
        let draft = w.app.state.agent_board.editor.as_ref().unwrap();
        assert_eq!(draft.session, session);
        assert_eq!(draft.kind, EditorKind::NewGoal);
        assert_eq!(draft.value(Field::Goal), "Verify the release");
        assert_eq!(draft.plan_lead, "lead");
        assert_eq!(draft.plan_team, ["builder"]);
    };
    assert_draft(&w);

    let add_reviewer = format!(
        "Add existing terminal · {}",
        daedalus_ui::agent_board::pane_name(&w.app.state, reviewer.id)
    );
    click_label(&mut w, &add_reviewer);
    w.app.commit_text("reviewer".into());
    click_label(&mut w, "Add to board");
    let join = Request::Join {
        name: "reviewer".into(),
        pane: reviewer.id,
        model: None,
        client: None,
        deliver_brief: true,
    };
    let failed = board_request(&w, id, join.clone());
    board_reply(&mut w, id, failed, Err("Terminal is busy".into()));
    assert!(shown(&w, "Terminal is busy"));
    let panel = &w.app.state.agent_board;
    assert_eq!(
        panel.editor.as_ref().unwrap().value(Field::Name),
        "reviewer"
    );
    click_label(&mut w, "Back");
    assert_draft(&w);

    click(&mut w, Action::CheckBoard);
    let checked = board_request(&w, id, Request::Board);
    let plan_refresh = plan_read(&w, id);
    board_reply(&mut w, id, checked, Ok(board.clone()));
    // A refresh reads the conversation too.
    answer_poll(&mut w, id, board.clone());
    snapshot(&mut w, id, plan_refresh, plan_board.clone());
    click_label(&mut w, &add_reviewer);
    w.app.commit_text("reviewer".into());
    click_label(&mut w, "Add to board");
    let write = board_request(&w, id, join);
    board
        .participants
        .push(participant("reviewer", reviewer.id, true));
    board_reply(&mut w, id, write, Ok(board.clone()));
    assert_draft(&w);
    plan_board.participants = board.participants.clone();
    let refreshed = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, refreshed, plan_board);
    assert!(shown(&w, "Teammate · reviewer"));
    assert_draft(&w);

    click_label(&mut w, "Add existing terminal");
    w.app.commit_text("observer".into());
    click_label(&mut w, "Add to board");
    let late = board_request(
        &w,
        id,
        Request::Join {
            name: "observer".into(),
            pane: observer.id,
            model: None,
            client: None,
            deliver_brief: true,
        },
    );
    click_label(&mut w, "Back");
    w.app.activate_agent_board(Action::SetField(
        Field::Goal,
        session,
        "Verify the release and report".into(),
    ));
    board
        .participants
        .push(participant("observer", observer.id, true));
    board_reply(&mut w, id, late, Ok(board));
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.session, session);
    assert_eq!(draft.value(Field::Goal), "Verify the release and report");
}

#[test]
fn goal_draft_survives_a_competing_plan_and_offline_roster() {
    let mut w = Workbench::new();
    let ws = workspace("Goal competing changes");
    let pane = ws.panes[0].id;
    let other = workspace("Independent goal");
    let other_id = other.id;
    let other_pane = other.panes[0].id;
    let mut plan_board = agent_plan::Board::default();
    let mut board = Board::default();
    let id = start_managed_board(&mut w, ws.clone(), plan_board.clone());
    w.app.state.set_workspaces(vec![ws, other]);
    show_standalone_snapshot(&mut w, id, board.clone());
    click_label(&mut w, "New goal");
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.commit_text("Document the rollout".into());
    click_label(&mut w, "Add existing terminal");
    w.app.commit_text("builder".into());
    click_label(&mut w, "Add to board");
    let first_join = board_request(
        &w,
        id,
        Request::Join {
            name: "builder".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: true,
        },
    );
    board.participants = vec![participant("builder", pane, true)];
    board_reply(&mut w, id, first_join, Ok(board.clone()));
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.session, session);
    assert!(draft.plan_lead.is_empty());
    assert!(draft.plan_team.is_empty());
    plan_board.participants = board.participants.clone();
    let read = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, read, plan_board.clone());
    click_label(&mut w, "Lead · Select an online lead");
    click_label(&mut w, "Lead · builder");

    plan_board.participants[0].online = false;
    let competing = managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready);
    assert_ne!(competing.id, session);
    plan_board.active = Some(competing);
    let read = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, read, plan_board.clone());
    assert!(shown(&w, "Another goal is active"));
    assert!(shown(&w, "Lead · builder · offline"));
    assert!(shown(&w, "Select an online lead"));
    assert!(!shown(&w, "Open lead terminal"));
    assert!(!shown(&w, "Copy lead brief"));
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.session, session);
    assert_eq!(draft.value(Field::Goal), "Document the rollout");
    assert_eq!(draft.plan_lead, "builder");
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());

    plan_board.active = None;
    let read = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, read, plan_board.clone());
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    assert!(shown(&w, "Select a lead and teammates with online panes."));

    plan_board.participants[0].online = true;
    let read = refresh_goal_plan(&mut w, id);
    snapshot(&mut w, id, read, plan_board.clone());
    click_label(&mut w, "Create goal");
    let create = Command::Create {
        plan_id: session,
        goal: "Document the rollout".into(),
        lead: "builder".into(),
        team: Vec::new(),
    };
    let unconfirmed = plan_write(&w, id, create.clone());
    snapshot(&mut w, id, unconfirmed, plan_board.clone());
    assert!(shown(&w, "The daemon did not confirm this goal."));
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        session
    );
    assert!(!shown(&w, "Copy lead brief"));
    click_label(&mut w, "Create goal");
    let write = plan_write(&w, id, create);
    let mut confirmed = managed_plan(PlanStatus::WaitingForPlan, TaskStatus::Ready);
    confirmed.id = session;
    confirmed.goal = "Document the rollout".into();
    confirmed.lead = "builder".into();
    confirmed.team.clear();
    confirmed.tasks.clear();
    assert_eq!(
        daedalus_ui::agent_board::plan_queries::lead_brief(id, &confirmed),
        format!(
            "Document the rollout\nWorkspace: {id}\nPlan: {session}\n\ndaedalus-ctl agent plan status --workspace {id}"
        )
    );
    plan_board.active = Some(confirmed);
    snapshot(&mut w, id, write, plan_board);
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(session))
    );
    assert!(shown(&w, "Open lead terminal"));
    assert!(shown(&w, "Copy lead brief"));
    click_label(&mut w, "Open lead terminal");
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));

    w.app.state.select_workspace(other_id);
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let other_board = board_request(&w, other_id, Request::Board);
    let other_plan = plan_read(&w, other_id);
    board_reply(&mut w, other_id, other_board, Ok(Board::default()));
    load_timeline(&mut w, other_id, Board::default());
    snapshot(&mut w, other_id, other_plan, agent_plan::Board::default());
    assert!(!shown(&w, "Copy lead brief"));
    click_label(&mut w, "New goal");
    click_label(&mut w, "Add existing terminal");
    w.app.commit_text("retired".into());
    click_label(&mut w, "Add to board");
    let retired = board_request(
        &w,
        other_id,
        Request::Join {
            name: "retired".into(),
            pane: other_pane,
            model: None,
            client: None,
            deliver_brief: true,
        },
    );

    w.app.state.select_workspace(id);
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let current = board_request(&w, id, Request::Board);
    let current_plan = plan_read(&w, id);
    board_reply(&mut w, other_id, retired, Err("Old Join failed".into()));
    assert_eq!(w.app.state.agent_board.pending, Some(current));
    assert!(w.app.state.agent_board.editor.is_none());
    assert!(w.app.state.agent_board.suspended_goal.is_none());
    assert!(!shown(&w, "Old Join failed"));
    board_reply(&mut w, id, current, Ok(board));
    snapshot(&mut w, id, current_plan, agent_plan::Board::default());
}

#[test]
fn wide_new_goal_keeps_tasks_beside_an_independently_scrollable_draft() {
    use daedalus_ui::agent_board::{Details, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Goal beside tasks");
    let lead = ws.panes[0].id;
    let roster: Vec<_> = (0..20)
        .map(|index| participant(&format!("agent-{index}"), PaneId::new(), true))
        .collect();
    start_managed_board(
        &mut w,
        ws,
        agent_plan::Board {
            participants: roster,
            ..Default::default()
        },
    );
    let tasks: Vec<_> = (0..24)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "reviewer".into(),
            goal: format!("Inspect change {index}"),
            done_when: "Checks pass".into(),
            artifacts: Vec::new(),
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect();
    let task = Action::TaskDetails(tasks[0].id);
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        goal: "Review pending change".into(),
        ..tasks[0].clone()
    };
    let proposal_id = proposal.id;
    let panel = &mut w.app.state.agent_board;
    panel.supported = true;
    panel.snapshot = Some(Board {
        orchestrator: Some("lead".into()),
        participants: vec![participant("lead", lead, true)],
        proposals: vec![proposal],
        tasks,
        ..Default::default()
    });
    w.app
        .activate_agent_board(Action::Plan(PlanAction::NewGoal));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let goal = Action::Field(Field::Goal, session);
    w.app.commit_text("Review the platform build".into());
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        session
    );

    let wide = Rect::new(0., 0., 1440., 460.);

    w.app.state.agent_board.editor.as_mut().unwrap().error = Some("Enter a goal".into());
    let board = layout(&w.app.state, wide, 1.);
    let draft = board.drawer_scroll.as_ref().unwrap();
    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::Drawer,
        draft,
        draft.offset + 6.,
    );
    let moved = layout(&w.app.state, wide, 1.);
    assert_eq!(moved.drawer_scroll.unwrap().offset, draft.offset + 6.);
    assert_eq!(w.app.state.agent_board.focused, Some(goal.clone()));
    w.app.agent_board_text(" today");
    let editor = w.app.state.agent_board.editor.as_mut().unwrap();
    assert_eq!(editor.value(Field::Goal), "Review the platform build today");
    editor.set_value(Field::Goal, "Review the platform build".into());

    let board = layout(&w.app.state, wide, 1.);
    let list = board.work_scroll.as_ref().expect("task list");
    let draft = board.drawer_scroll.as_ref().expect("goal inspector");
    assert!(list.actions.contains(&task));
    assert!(draft.actions.contains(&goal));
    assert!(!list.actions.contains(&goal));
    assert!(list.viewport.right() < draft.viewport.x);
    assert!(list.max_offset > 0. && draft.max_offset > 0.);
    let original_draft_offset = draft.offset;
    // Create goal sits directly under the fields, in the draft's own scroll.
    assert!(board.editor_footer.is_none());
    assert!(draft.actions.contains(&Action::Submit));

    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::Work,
        list,
        list.max_offset,
    );
    let board = layout(&w.app.state, wide, 1.);
    let draft = board.drawer_scroll.as_ref().unwrap();
    assert_eq!(board.work_scroll.as_ref().unwrap().offset, list.max_offset);
    assert_eq!(draft.offset, original_draft_offset);
    assert_eq!(w.app.state.agent_board.focused, Some(goal.clone()));
    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::Drawer,
        draft,
        draft.max_offset,
    );
    let scrolled = layout(&w.app.state, wide, 1.);
    assert_eq!(
        scrolled.work_scroll.as_ref().unwrap().offset,
        list.max_offset
    );
    assert_eq!(
        scrolled.drawer_scroll.as_ref().unwrap().offset,
        draft.max_offset
    );
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CancelEdit));

    w.app.activate_agent_board(goal.clone());
    let compact = layout(&w.app.state, Rect::new(0., 0., 440., 780.), 1.);
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.action == Some(goal.clone()))
    );
    assert!(
        !compact
            .items
            .iter()
            .any(|item| item.action == Some(task.clone()))
    );
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Goal),
        "Review the platform build"
    );

    w.app
        .activate_agent_board(Action::SetField(Field::Goal, session, String::new()));
    w.app.state.agent_board.focused = Some(Action::Submit);
    w.app.state.agent_board.drawer_offset = draft.max_offset;
    w.app.activate_agent_board(Action::Submit);
    let feedback = layout(&w.app.state, wide, 1.);
    // The refusal shows right above Create goal, which keeps focus.
    let viewport = feedback.drawer_scroll.as_ref().unwrap().viewport;
    let error = w
        .app
        .state
        .agent_board
        .editor
        .as_ref()
        .unwrap()
        .error
        .clone();
    assert!(feedback.items.iter().any(|item| {
        Some(&item.label) == error.as_ref()
            && viewport.contains(item.rect.x, item.rect.y)
            && viewport.contains(item.rect.x, item.rect.bottom() - 1.)
    }));
    assert_eq!(
        feedback.work_scroll.as_ref().unwrap().offset,
        list.max_offset
    );
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .error
            .is_some()
    );

    w.app.state.agent_board.focused = Some(task.clone());
    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::Work,
        list,
        list.max_offset,
    );
    assert_eq!(w.app.state.agent_board.focused, Some(Action::Toggle));

    // Needs you sits above the work, beside the draft.
    let attention = layout(&w.app.state, wide, 1.)
        .items
        .into_iter()
        .find_map(|item| {
            item.action
                .filter(|action| matches!(action, Action::Attention(_)))
        })
        .unwrap();
    w.app.activate_agent_board(attention);
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(
        w.app.state.agent_board.details,
        Some(Details::Task(proposal_id))
    );
}

#[test]
fn goal_lead_picker_collapses_after_selection_and_updates_teammates() {
    let mut w = Workbench::new();
    let ws = workspace("Goal roster");
    let lead = ws.panes[0].id;
    start_managed_board(
        &mut w,
        ws,
        agent_plan::Board {
            participants: vec![
                participant("builder", lead, true),
                participant("reviewer", PaneId::new(), true),
            ],
            ..Default::default()
        },
    );
    click_label(&mut w, "New goal");
    assert!(!shown(&w, "Lead · reviewer"));
    click_label(&mut w, "Lead · builder");
    assert!(shown(&w, "Lead · reviewer"));
    assert!(w.app.agent_board_key(
        &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape),
        None,
        false
    ));
    assert!(!shown(&w, "Lead · reviewer"));
    click_label(&mut w, "Lead · builder");
    click_label(&mut w, "Lead · reviewer");
    assert!(!shown(&w, "Lead · builder"));
    assert!(shown(&w, "Lead · reviewer"));
    assert!(shown(&w, "Teammate · builder"));
    assert!(!shown(&w, "Teammate · reviewer"));
    let draft = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(draft.plan_lead, "reviewer");
    assert!(draft.plan_team.is_empty());
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.label == "Teammate · builder"
            && item.appearance == Appearance::Checkbox { checked: false }
    }));
    click_label(&mut w, "Teammate · builder");
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.label == "Teammate · builder"
            && item.appearance == Appearance::Checkbox { checked: true }
    }));
}

#[test]
fn goal_errors_read_as_failures_and_empty_tasks_name_the_next_step() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Appearance;

    let mut w = Workbench::new();
    let ws = workspace("Goal failures");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![Participant {
                name: "lead".into(),
                pane,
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
            }],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    w.app.state.agent_board.plans_supported = true;
    w.app.state.agent_board.plans.error = Some("The plan service is unavailable.".into());
    let items = rendered_board(&w).items;
    let error = items
        .iter()
        .find(|item| item.label == "The plan service is unavailable.")
        .expect("the goal error is shown");
    // In the error colour, announced as an alert rather than muted text.
    assert_eq!(error.appearance, Appearance::SectionStatus { failed: true });
    assert!(items.iter().any(|item| {
        item.label == "Nothing queued. Use Propose task to add work."
            && item.appearance == Appearance::Explanation
    }));
    let layout = w.app.layout_for(ViewportMetrics {
        size: (1450, 840).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree_with_layout(
        &w.app.state,
        1450.,
        840.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("The plan service is unavailable."))
        .unwrap();
    assert_eq!(node.role(), accesskit::Role::Alert);
    assert_eq!(node.live(), Some(accesskit::Live::Assertive));
}

#[test]
fn cancelling_a_plan_editor_leaves_the_goal_line_as_the_goal_drawers_opener() {
    let mut w = Workbench::new();
    let plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    let board = agent_plan::Board {
        active: Some(plan),
        ..Default::default()
    };
    start_managed_board(&mut w, workspace("Plan editor focus"), board);
    let goal_line = w.app.state.agent_board.goal_line_action();
    click(&mut w, goal_line.clone());
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan_id))
    );
    click(
        &mut w,
        Action::Edit(EditorKind::SendPlanBack {
            plan_id,
            revision: 2,
        }),
    );
    assert!(w.app.state.agent_board.editor.is_some());
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    assert!(w.app.state.agent_board.editor.is_none());
    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    assert_eq!(w.app.state.agent_board.plans.view, None);
    assert_eq!(w.app.state.agent_board.focused, Some(goal_line));
}
