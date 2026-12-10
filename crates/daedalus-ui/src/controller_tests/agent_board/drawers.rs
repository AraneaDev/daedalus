//! The task, goal and agent drawers, and the policy popover.

use super::*;
use daedalus_proto::agent_bus::{PERSON, Participant};
use daedalus_proto::agent_plan::{self, PlanStatus, TaskSpec, TaskStatus};
use daedalus_proto::board_copy;
use daedalus_ui::agent_board::{
    BoardLayout, DraftMode, GoalView, Item, PlanAction, PlanView, TeamAction,
};
use winit::keyboard::{Key, NamedKey};

fn member(name: &str, pane: daedalus_proto::PaneId, online: bool) -> Participant {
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

fn task(to: &str, goal: &str, claimed: bool) -> Task {
    Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: to.into(),
        goal: goal.into(),
        done_when: "Checks pass".into(),
        artifacts: Vec::new(),
        claimed,
        claimed_at_ms: None,
        created_at_ms: 0,
    }
}

/// A board with an online orchestrator and an agent called builder, online or not.
fn team(w: &Workbench, builder_online: bool) -> Board {
    let lead = w.app.state.workspaces[0].panes[0];
    Board {
        orchestrator: Some("lead".into()),
        participants: vec![
            member("lead", lead, true),
            member("builder", daedalus_proto::PaneId::new(), builder_online),
        ],
        ..Board::default()
    }
}

fn labels_in(board: &BoardLayout, rect: daedalus_ui::layout::Rect) -> Vec<&Item> {
    board
        .items
        .iter()
        .filter(|item| rect.contains(item.rect.x + 0.5, item.rect.y + 0.5))
        .collect()
}

fn shown(w: &Workbench, label: &str) -> bool {
    rendered_board(w)
        .items
        .iter()
        .any(|item| item.label == label)
}

/// The ticket of the terminal read in the commands sent so far; other reads are dropped.
fn tail_read(w: &Workbench) -> uuid::Uuid {
    w.commands
        .try_iter()
        .find_map(|command| match command {
            UiCommand::AgentTerminalTail { ticket, .. } => Some(ticket),
            _ => None,
        })
        .expect("the agent drawer reads its terminal")
}

#[test]
fn the_task_drawer_keeps_one_primary_decision_in_a_fixed_footer() {
    let mut w = Workbench::new();
    let ws = workspace("Fixed footer");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut proposal = task("builder", "Review the release notes", false);
    proposal.done_when = "Check each note against the release log. ".repeat(35);
    let mut board = team(&w, true);
    board.proposals = vec![proposal.clone()];
    show_board(&mut w, id, board);
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Task(proposal.id)));

    // A short window, so the brief scrolls.
    let rendered = |w: &Workbench| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., 1440., 480.),
            1.,
        )
    };
    let first = rendered(&w);
    let footer = first.editor_footer.expect("the decisions sit in a footer");
    let decisions = labels_in(&first, footer);
    let primary: Vec<_> = decisions
        .iter()
        .filter(|item| matches!(item.appearance, Appearance::Approval | Appearance::Primary))
        .collect();
    assert_eq!(primary.len(), 1, "one primary decision");
    assert_eq!(primary[0].label, board_copy::APPROVE_TASK);
    // The primary decision is last, at the end of the row; the others keep their labels'
    // width beside it.
    assert!(
        decisions
            .iter()
            .all(|item| item.rect.x <= primary[0].rect.x)
    );
    for item in &decisions {
        assert!(
            item.rect.width < 200.,
            "{} is sized to its label",
            item.label
        );
    }

    let scroll = first.drawer_scroll.as_ref().expect("the brief scrolls");
    assert!(scroll.max_offset > 0.);
    w.app.state.agent_board.drawer_offset = scroll.max_offset;
    let scrolled = rendered(&w);
    assert_eq!(
        scrolled.drawer_scroll.as_ref().unwrap().offset,
        scroll.max_offset
    );
    assert_eq!(scrolled.editor_footer, Some(footer), "the footer stays put");
    let approve = |board: &BoardLayout| {
        board
            .items
            .iter()
            .find(|item| item.action == Some(Action::Approve(proposal.id)))
            .unwrap()
            .rect
    };
    assert_eq!(approve(&scrolled), approve(&first));
}

#[test]
fn the_task_drawer_footer_follows_the_task_stage() {
    let mut w = Workbench::new();
    let ws = workspace("Footer by stage");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposal = task("builder", "Proposed work", false);
    let queued = task("builder", "Queued work", false);
    let claimed = task("builder", "Claimed work", true);
    let mut board = team(&w, true);
    board.proposals = vec![proposal.clone()];
    board.tasks = vec![queued.clone(), claimed.clone()];
    show_board(&mut w, id, board);
    let footer = |w: &mut Workbench, id: uuid::Uuid| {
        w.app
            .activate_agent_board(Action::OpenDrawer(Drawer::Task(id)));
        let board = rendered_board(w);
        let rect = board.editor_footer.expect("a footer");
        let mut items = labels_in(&board, rect);
        items.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
        items
            .iter()
            .map(|item| item.label.clone())
            .collect::<Vec<_>>()
    };
    // The spec's footer by stage, whether or not the agent is online.
    assert_eq!(
        footer(&mut w, proposal.id),
        [
            board_copy::CANCEL_TASK,
            board_copy::REDISPATCH,
            board_copy::REJECT_TASK,
            board_copy::APPROVE_TASK
        ]
    );
    assert_eq!(
        footer(&mut w, queued.id),
        [
            board_copy::CANCEL_TASK,
            board_copy::REDISPATCH,
            board_copy::CLAIM_NEXT
        ]
    );
    assert_eq!(
        footer(&mut w, claimed.id),
        [board_copy::CANCEL_TASK, board_copy::REPORT_RESULT]
    );
    // Each stage leads with its pill.
    assert!(shown(&w, "In progress"));
}

#[test]
fn approving_for_an_offline_agent_says_the_task_waits() {
    let mut w = Workbench::new();
    let ws = workspace("Offline approval");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposal = task("builder", "Write the migration", false);
    let mut board = team(&w, false);
    board.proposals = vec![proposal.clone()];
    show_board(&mut w, id, board.clone());
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Task(proposal.id)));
    assert!(shown(&w, &board_copy::offline_note("builder")));
    // An agent that is away can have its task handed to someone else.
    assert!(shown(&w, board_copy::REDISPATCH));
    w.app.activate_agent_board(Action::Approve(proposal.id));
    let ticket = board_request(&w, id, Request::Approve { task: proposal.id });
    board.proposals.clear();
    board.tasks = vec![proposal];
    board_reply(&mut w, id, ticket, Ok(board));
    assert_eq!(
        w.app.state.agent_board.notice,
        Some(("Task approved.".into(), false))
    );
}

/// A goal whose revision 3 changed its first task and added a second.
fn revised_plan() -> agent_plan::Plan {
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    plan.revision = 3;
    plan.previous_tasks = vec![plan.tasks[0].spec.clone()];
    plan.tasks[0].spec.done_when = "The full suite passes".into();
    let mut review = plan.tasks[0].clone();
    review.spec = TaskSpec {
        id: "review".into(),
        assignee: "reviewer".into(),
        goal: "Review the patch".into(),
        done_when: "A verdict is recorded".into(),
        dependencies: vec!["patch".into()],
        access: agent_plan::TaskAccess::Read,
        expected_outputs: Vec::new(),
    };
    plan.tasks.push(review);
    plan
}

#[test]
fn the_goal_drawer_marks_new_and_changed_tasks_against_the_previous_revision() {
    let mut w = Workbench::new();
    let plan = revised_plan();
    start_managed_board(
        &mut w,
        workspace("Revision marks"),
        agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Goal(GoalView::Plan(plan.id))));
    let current: Vec<_> = plan.tasks.iter().map(|task| task.spec.clone()).collect();
    let (marks, summary) = board_copy::revision_changes(&plan.previous_tasks, &current, 2);
    let summary = summary.expect("the revision changed");
    assert!(shown(&w, &summary));
    let board = rendered_board(&w);
    let mark_beside = |goal: &str| {
        let cell = board
            .items
            .iter()
            .find(|item| item.label == goal && item.appearance == Appearance::TableCell)
            .unwrap_or_else(|| panic!("{goal} in the table"));
        board
            .items
            .iter()
            .find(|item| {
                item.appearance == Appearance::Pill
                    && item.rect.y >= cell.rect.y
                    && item.rect.bottom() <= cell.rect.bottom()
            })
            .map(|item| item.label.clone())
    };
    assert_eq!(
        mark_beside("Write the patch").as_deref(),
        Some(marks[0].label())
    );
    assert_eq!(mark_beside("Write the patch").as_deref(), Some("changed"));
    assert_eq!(mark_beside("Review the patch").as_deref(), Some("new"));
    // The review's decisions sit in the footer, the approval last.
    let footer = board.editor_footer.expect("the review footer");
    let mut decisions = labels_in(&board, footer);
    decisions.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
    let labels: Vec<_> = decisions.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, [board_copy::SEND_BACK, "Approve revision 3"]);
    // The drawer is titled with the goal, with its pill before it.
    assert!(
        board
            .items
            .iter()
            .any(|item| { item.label == plan.goal && item.appearance == Appearance::DrawerTitle })
    );
    assert!(shown(&w, &board_copy::goal_pill(&plan)));
}

#[test]
fn the_goal_drawer_switches_to_history_and_back() {
    let mut w = Workbench::new();
    let plan = revised_plan();
    start_managed_board(
        &mut w,
        workspace("Goal history"),
        agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    let goal_line = Action::OpenDrawer(Drawer::Goal(GoalView::Plan(plan.id)));
    w.app.focus_agent_board(goal_line.clone());
    w.app.activate_agent_board(goal_line.clone());
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan.id))
    );
    let history = Action::Plan(PlanAction::Open(PlanView::Overview));
    assert!(
        rendered_board(&w).items.iter().any(|item| {
            item.label == board_copy::HISTORY && item.action == Some(history.clone())
        })
    );
    w.app.activate_agent_board(history);
    assert_eq!(w.app.state.agent_board.plans.view, Some(PlanView::Overview));
    let back = rendered_board(&w)
        .items
        .into_iter()
        .find(|item| item.label == board_copy::BACK_TO_PLAN)
        .and_then(|item| item.action)
        .expect("the history leads back to the plan");
    w.app.activate_agent_board(back);
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan.id))
    );
    // Close returns focus to the goal line that opened the drawer.
    w.app.activate_agent_board(Action::CloseDrawer);
    assert_eq!(w.app.state.agent_board.plans.view, None);
    assert_eq!(w.app.state.agent_board.focused, Some(goal_line));
}

#[test]
fn the_agent_drawer_shows_the_terminal_tail_and_refreshes_it() {
    let mut w = Workbench::new();
    let ws = workspace("Terminal tail");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team(&w, true);
    show_board(&mut w, id, board.clone());
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Agent("builder".into())));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDrawer));
    let inbox = board_request(
        &w,
        id,
        Request::Inbox {
            name: "builder".into(),
            after: 0,
        },
    );
    let ticket = tail_read(&w);
    assert!(shown(&w, board_copy::TAIL_LOADING));
    board_reply(&mut w, id, inbox, Ok(board.clone()));

    // Fifteen rows of output between blank ones, one with a bidi override in it.
    let mut rows = vec![String::new(); 3];
    rows.extend((1..=15).map(|n| format!("line {n}")));
    rows[10] = "line 8\u{202e}".into();
    rows.extend([String::new(), "   ".into()]);
    w.app.handle_daemon_event(UiEvent::AgentTerminalTail {
        workspace_id: id,
        ticket,
        result: Ok(rows),
    });
    let mono: Vec<String> = rendered_board(&w)
        .items
        .into_iter()
        .filter(|item| item.appearance == Appearance::Mono)
        .map(|item| item.label)
        .collect();
    let expected: Vec<String> = (4..=15).map(|n| format!("line {n}")).collect();
    assert_eq!(mono, expected, "the last 12 rows with output, cleaned");
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::CloseDrawer),
        "a refresh leaves focus alone"
    );

    // Two seconds later it reads again, and only the terminal.
    let due = w
        .app
        .state
        .agent_board
        .tail_refresh_at
        .expect("a refresh is due");
    assert!(
        w.app
            .agent_board_deadline()
            .is_some_and(|deadline| deadline <= due)
    );
    w.app.state.agent_board.refresh_at = Some(due + std::time::Duration::from_secs(60));
    w.app.poll_agent_board(due);
    let again = tail_read(&w);
    assert_ne!(again, ticket);
    w.app.handle_daemon_event(UiEvent::AgentTerminalTail {
        workspace_id: id,
        ticket: again,
        result: Err("Pane not found".into()),
    });
    assert!(shown(&w, &board_copy::tail_failed("Pane not found")));

    // The agent's thread sends as the person, to that agent.
    w.app
        .activate_agent_board(Action::SetThread("Run the tests again".into()));
    w.app.activate_agent_board(Action::SendThread);
    w.app.activate_agent_board(Action::SendThread);
    let send = board_request(
        &w,
        id,
        Request::Send {
            from: PERSON.into(),
            to: "builder".into(),
            text: "Run the tests again".into(),
        },
    );
    assert!(w.idle(), "one message at a time");
    board_reply(&mut w, id, send, Ok(board));
    assert_eq!(w.app.state.agent_board.thread_draft, "");
}

#[test]
fn the_agent_drawer_menu_pauses_nudges_makes_orchestrator_and_removes_in_two_steps() {
    let mut w = Workbench::new();
    let ws = workspace("Agent menu");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut board = team(&w, true);
    show_board(&mut w, id, board.clone());
    open_agent_drawer(&mut w, id, "builder", board.clone());
    let menu = Action::AgentMenu("builder".into());
    w.app.activate_agent_board(menu.clone());
    let lead = Action::Lead("builder".into());
    assert_eq!(w.app.state.agent_board.focused, Some(lead.clone()));
    let items: Vec<String> = rendered_board(&w)
        .items
        .into_iter()
        .filter(|item| {
            item.appearance == Appearance::Menu
                || item.action == Some(Action::ConfirmLeave(Some("builder".into())))
        })
        .map(|item| item.label)
        .collect();
    assert_eq!(
        items,
        [
            board_copy::MAKE_ORCHESTRATOR,
            board_copy::PAUSE_NUDGES,
            board_copy::REMOVE_FROM_BOARD
        ]
    );

    w.app.activate_agent_board(Action::SetNudges {
        name: "builder".into(),
        enabled: false,
    });
    let ticket = board_request(
        &w,
        id,
        Request::SetNudges {
            name: "builder".into(),
            enabled: false,
        },
    );
    assert_eq!(w.app.state.agent_board.focused, Some(menu.clone()));
    board.participants[1].nudges = false;
    board_reply(&mut w, id, ticket, Ok(board.clone()));

    w.app.activate_agent_board(menu.clone());
    assert!(shown(&w, board_copy::RESUME_NUDGES));
    w.app.activate_agent_board(lead);
    let ticket = board_request(
        &w,
        id,
        Request::SelectOrchestrator {
            name: "builder".into(),
        },
    );
    board.orchestrator = Some("builder".into());
    board_reply(&mut w, id, ticket, Ok(board.clone()));

    w.app.activate_agent_board(menu.clone());
    assert!(
        !shown(&w, board_copy::MAKE_ORCHESTRATOR),
        "already the orchestrator"
    );
    w.app
        .activate_agent_board(Action::ConfirmLeave(Some("builder".into())));
    assert!(w.idle(), "the first step only asks");
    assert!(shown(&w, &board_copy::remove_question("builder")));
    assert!(shown(&w, board_copy::KEEP));
    w.app.activate_agent_board(Action::Request(Request::Leave {
        name: "builder".into(),
    }));
    let ticket = board_request(
        &w,
        id,
        Request::Leave {
            name: "builder".into(),
        },
    );
    board.participants.pop();
    board_reply(&mut w, id, ticket, Ok(board));
    // The removed agent's drawer closes with it.
    assert_eq!(w.app.state.agent_board.agent_drawer, None);
    assert!(rendered_board(&w).drawer().is_none());
}

#[test]
fn the_policy_chip_opens_a_popover_that_saves_the_approval_mode() {
    use daedalus_proto::agent_bus::ApprovalMode;

    let mut w = Workbench::new();
    let ws = workspace("Policy popover");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    let chip = Action::Popover(Some(Popover::Policy));
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.label == board_copy::policy_chip(ApprovalMode::RequireApproval)
            && item.action == Some(chip.clone())
    }));
    w.app.activate_agent_board(chip.clone());
    let board = rendered_board(&w);
    let popover = board.popover.expect("the popover is drawn");
    let inside: Vec<&str> = labels_in(&board, popover)
        .into_iter()
        .map(|item| item.label.as_str())
        .collect();
    for label in [
        board_copy::POLICY_TITLE,
        board_copy::policy_description(ApprovalMode::RequireApproval),
        board_copy::policy_description(ApprovalMode::AutoStart),
        board_copy::CANCEL,
        board_copy::SAVE_APPROVAL_MODE,
    ] {
        assert!(inside.contains(&label), "{label} in the popover");
    }

    // Cancel drops the choice and returns to the chip.
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
    w.app.activate_agent_board(Action::Popover(None));
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.approval_draft, None);
    assert_eq!(w.app.state.agent_board.focused, Some(chip.clone()));
    assert!(w.idle());

    w.app.activate_agent_board(chip.clone());
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
    w.app.activate_agent_board(Action::SaveMode);
    let ticket = board_request(
        &w,
        id,
        Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        },
    );
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            mode: ApprovalMode::AutoStart,
            ..Board::default()
        }),
    );
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.focused, Some(chip));
    assert!(shown(&w, board_copy::policy_chip(ApprovalMode::AutoStart)));
}

#[test]
fn escape_closes_the_popover_then_the_drawer_and_restores_focus_each_time() {
    let mut w = Workbench::new();
    let ws = workspace("Escape order");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team(&w, true);
    show_board(&mut w, id, board.clone());
    let details = Action::OpenDrawer(Drawer::Agent("builder".into()));
    w.app.focus_agent_board(details.clone());
    open_agent_drawer(&mut w, id, "builder", board);
    let chip = Action::Popover(Some(Popover::Policy));
    w.app.activate_agent_board(chip.clone());
    let escape = |w: &mut Workbench| {
        assert!(
            w.app
                .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
        );
    };

    escape(&mut w);
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.focused, Some(chip));
    assert!(
        w.app.state.agent_board.agent_drawer.is_some(),
        "the drawer stays"
    );

    escape(&mut w);
    assert_eq!(w.app.state.agent_board.agent_drawer, None);
    assert_eq!(w.app.state.agent_board.focused, Some(details));
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
    assert!(w.idle());
}

#[test]
fn a_drawer_decision_on_a_changed_revision_is_refused_as_stale() {
    let mut w = Workbench::new();
    let mut plan = revised_plan();
    let id = start_managed_board(
        &mut w,
        workspace("Stale revision"),
        agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Goal(GoalView::Plan(plan.id))));
    let approve = rendered_board(&w)
        .items
        .into_iter()
        .find(|item| item.label == "Approve revision 3")
        .and_then(|item| item.action)
        .expect("the footer approves the revision on screen");
    // The lead revises the plan before the person decides.
    plan.revision = 4;
    w.app.state.agent_board.plans.board.as_mut().unwrap().active = Some(plan);
    w.app.activate_agent_board(approve);
    assert!(w.idle(), "a decision on a changed revision sends nothing");
    assert_eq!(
        w.app.state.agent_board.plans.error.as_deref(),
        Some("The proposal changed. Review the current revision.")
    );
    let _ = id;
}

#[test]
fn a_narrow_header_hands_focus_on_its_hidden_actions_to_more_actions() {
    let mut w = Workbench::new();
    let ws = workspace("Narrow header");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    // Propose task and New goal come first, so Refresh board and Back to terminals move.
    let board = team(&w, true);
    show_board(&mut w, id, board.clone());
    let panel = &mut w.app.state.agent_board;
    panel.plans_supported = true;
    panel.plans.board = Some(daedalus_proto::agent_plan::Board {
        participants: board.participants,
        ..Default::default()
    });
    let menu = Action::Popover(Some(Popover::MoreActions));
    let at = |w: &Workbench, width: f32| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., width, 700.),
            1.,
        )
    };
    for hidden in [Action::Toggle, Action::CheckBoard] {
        assert_eq!(
            at(&w, 1100.).header_focus(Some(&hidden)),
            Some(menu.clone())
        );
        assert_eq!(
            at(&w, 1300.).header_focus(Some(&hidden)),
            None,
            "shown from 1200"
        );
    }
    // Inside the open menu both are on screen again.
    w.app.activate_agent_board(menu);
    assert_eq!(at(&w, 1100.).header_focus(Some(&Action::CheckBoard)), None);
    assert_eq!(at(&w, 1100.).header_focus(Some(&Action::Toggle)), None);
}

#[test]
fn cancel_task_stays_in_the_footer_while_the_orchestrator_is_offline() {
    let mut w = Workbench::new();
    let ws = workspace("Offline orchestrator");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposal = task("builder", "Proposed work", false);
    let mut board = team(&w, true);
    board.participants[0].online = false;
    board.proposals = vec![proposal.clone()];
    show_board(&mut w, id, board);
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Task(proposal.id)));
    let layout = rendered_board(&w);
    let footer = layout.editor_footer.expect("a footer");
    let labels: Vec<&str> = labels_in(&layout, footer)
        .into_iter()
        .map(|item| item.label.as_str())
        .collect();
    assert!(labels.contains(&board_copy::CANCEL_TASK), "{labels:?}");
    assert!(labels.contains(&board_copy::REDISPATCH), "{labels:?}");
}

#[test]
fn a_compact_task_drawer_keeps_four_decisions_inside_it() {
    let mut w = Workbench::new();
    let ws = workspace("Compact decisions");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut proposal = task("builder", "Proposed work", false);
    proposal.done_when = "Check each note against the release log. ".repeat(20);
    let mut board = team(&w, false);
    board.proposals = vec![proposal.clone()];
    show_board(&mut w, id, board);
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Task(proposal.id)));
    for (width, scale) in [(376., 1.), (320., 1.), (480., 1.5)] {
        let at = |w: &Workbench| {
            daedalus_ui::agent_board::layout(
                &w.app.state,
                daedalus_ui::layout::Rect::new(0., 0., width, 480.),
                scale,
            )
        };
        w.app.state.agent_board.drawer_offset = 0.;
        let layout = at(&w);
        let drawer = layout.drawer().expect("the drawer");
        let footer = layout.editor_footer.expect("a footer");
        let decisions: Vec<_> = layout
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item.action,
                    Some(Action::ConfirmCancel { .. } | Action::Reject(_) | Action::Approve(_))
                )
            })
            .collect();
        assert_eq!(decisions.len(), 4, "four decisions at {width}");
        for item in &decisions {
            let rect = item.rect;
            assert!(
                rect.x >= drawer.x && rect.right() <= drawer.right(),
                "{} inside the drawer at {width}: {rect:?} in {drawer:?}",
                item.label
            );
            assert!(
                rect.y >= footer.y && rect.bottom() <= footer.bottom(),
                "{} inside the footer at {width}",
                item.label
            );
            assert!(rect.width > 0.);
        }
        let scroll = layout.drawer_scroll.as_ref().expect("the body scrolls");
        w.app.state.agent_board.drawer_offset = scroll.max_offset;
        assert_eq!(at(&w).editor_footer, Some(footer), "the footer stays put");
    }
}

#[test]
fn the_tail_rearms_when_the_agent_comes_back_online() {
    let mut w = Workbench::new();
    let ws = workspace("Agent returns");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let offline = team(&w, false);
    show_board(&mut w, id, offline.clone());
    open_agent_drawer(&mut w, id, "builder", offline);
    let later = std::time::Instant::now() + std::time::Duration::from_secs(5);
    w.app.poll_agent_board(later);
    assert!(
        !w.commands
            .try_iter()
            .any(|command| matches!(command, UiCommand::AgentTerminalTail { .. })),
        "an offline agent has no terminal to read"
    );
    // The agent reconnects while its drawer is open.
    let panel = &mut w.app.state.agent_board;
    panel.snapshot.as_mut().unwrap().participants[1].online = true;
    w.app
        .poll_agent_board(later + std::time::Duration::from_secs(5));
    tail_read(&w);
}

#[test]
fn a_disconnect_does_not_block_the_next_terminal_read() {
    let mut w = Workbench::new();
    let ws = workspace("Read across a reconnect");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team(&w, true);
    show_board(&mut w, id, board.clone());
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Agent("builder".into())));
    tail_read(&w);
    // The read is lost with the connection.
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.commands.try_iter().for_each(drop);
    w.app.state.agent_board.snapshot = Some(board);
    w.app
        .poll_agent_board(std::time::Instant::now() + std::time::Duration::from_secs(5));
    tail_read(&w);
}

#[test]
fn assistive_tech_fills_the_thread_box() {
    use accesskit::{Action as AccessAction, ActionData, ActionRequest, TreeId};

    let mut w = Workbench::new();
    let ws = workspace("Thread by assistive tech");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team(&w, true);
    show_board(&mut w, id, board.clone());
    open_agent_drawer(&mut w, id, "builder", board);
    let metrics = ViewportMetrics {
        size: (1600, 900).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1600.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    let label = board_copy::thread_placeholder("builder");
    let (field, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label.as_str()))
        .expect("the thread box is in the tree");
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Rerun the suite".into())),
        target_tree: TreeId::ROOT,
        target_node: *field,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request)
        .expect("the thread box takes a value");
    w.app.activate_agent_board(action);
    assert_eq!(w.app.state.agent_board.thread_draft, "Rerun the suite");
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ThreadField));
}

#[test]
fn a_narrow_header_keeps_its_first_two_actions_and_moves_the_rest() {
    let mut w = Workbench::new();
    let ws = workspace("Header actions");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let shows = |w: &Workbench, action: Action| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., 1100., 700.),
            1.,
        )
        .items
        .iter()
        .any(|item| item.action == Some(action.clone()))
    };
    let menu = Action::Popover(Some(Popover::MoreActions));
    let start = Action::Team(TeamAction::Open(DraftMode::Team));
    let add = Action::Team(TeamAction::Open(DraftMode::AddAgent));
    // No orchestrator and no goals: Start a team and Add an agent are the first two, and
    // Refresh board and Back to terminals move to the menu.
    show_board(&mut w, id, Board::default());
    assert!(shows(&w, start.clone()));
    assert!(shows(&w, add.clone()));
    assert!(!shows(&w, Action::CheckBoard));
    assert!(!shows(&w, Action::Toggle));
    assert!(shows(&w, menu.clone()));
    w.app.activate_agent_board(menu.clone());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
    assert!(
        shows(&w, Action::Toggle),
        "the menu holds Back to terminals"
    );
    w.app.activate_agent_board(menu.clone());
    // With Propose task first, Start a team is second and Add an agent moves too.
    let board = team(&w, true);
    w.app.state.agent_board.snapshot = Some(board);
    assert!(shows(
        &w,
        Action::Edit(daedalus_ui::agent_board::EditorKind::Dispatch)
    ));
    assert!(shows(&w, start));
    assert!(!shows(&w, add.clone()));
    assert!(!shows(&w, Action::CheckBoard));
    w.app.activate_agent_board(menu);
    assert_eq!(w.app.state.agent_board.focused, Some(add.clone()));
    assert!(shows(&w, add), "the menu holds Add an agent");
}
