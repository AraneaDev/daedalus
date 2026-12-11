use super::*;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Request, Task};
use daedalus_ui::agent_board::{Action, Appearance, Drawer, Popover};

mod activity_inbox;

mod approvals;
mod board_navigation;
mod conversation;

mod dispatch;
mod drawers;
mod edge_cases;
mod managed_goals;
mod mission;

mod participants;
mod task_inspector;
mod team_and_work;
mod teams;

fn board_request(w: &Workbench, id: WorkspaceId, expected: Request) -> uuid::Uuid {
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request,
        ..
    } = w.command()
    else {
        panic!("expected Agent Board request {expected:?}");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(request, expected);
    ticket
}

fn board_reply(
    w: &mut Workbench,
    workspace_id: WorkspaceId,
    ticket: uuid::Uuid,
    result: Result<Board, String>,
) {
    w.app.handle_daemon_event(UiEvent::AgentBoard {
        workspace_id,
        ticket,
        result: Box::new(result),
    });
}

fn board_detail(
    w: &mut Workbench,
    workspace_id: WorkspaceId,
    ticket: uuid::Uuid,
    reply: daedalus_proto::agent_bus::Reply,
) {
    w.app.handle_daemon_event(UiEvent::AgentBoardDetail {
        workspace_id,
        ticket,
        reply: Box::new(reply),
    });
}

/// Opens an agent's drawer and answers the inbox read it starts. The terminal read it
/// starts for an online agent is taken and left unanswered.
fn open_agent_drawer(w: &mut Workbench, id: WorkspaceId, name: &str, board: Board) {
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Agent(name.into())));
    let inbox = board_request(
        w,
        id,
        Request::Inbox {
            name: name.into(),
            after: 0,
        },
    );
    board_reply(w, id, inbox, Ok(board));
    for command in w.commands.try_iter() {
        assert!(
            matches!(
                command,
                UiCommand::AgentTerminalTail { .. } | UiCommand::RefreshRecentProjects { .. }
            ),
            "unexpected {command:?}"
        );
    }
}

/// The Needs you row that opens the first proposed task, as the board shows it.
fn first_task_approval(w: &Workbench) -> Option<Action> {
    rendered_board(w).items.into_iter().find_map(|item| {
        item.action
            .filter(|action| matches!(action, Action::Attention(_)))
    })
}

/// The board at a desktop size, where every region sits side by side.
fn rendered_board(w: &Workbench) -> daedalus_ui::agent_board::BoardLayout {
    use daedalus_ui::layout::Rect;
    daedalus_ui::agent_board::layout(&w.app.state, Rect::new(0., 0., 1440., 900.), 1.)
}

/// The accessibility nodes of a 1440x900 window, as role and name.
fn access_nodes(w: &Workbench) -> Vec<(accesskit::Role, String)> {
    let layout = w.app.layout_for(ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1440, 900),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    crate::accessibility::workbench_tree_with_layout(
        &w.app.state,
        1440.,
        900.,
        1.,
        &mut Default::default(),
        None,
        Some(&layout),
    )
    .nodes
    .iter()
    .map(|(_, node)| (node.role(), node.label().unwrap_or_default().to_owned()))
    .collect()
}

/// Opens the board on its first snapshot and returns the conversation read that follows it.
fn open_board(w: &mut Workbench, id: WorkspaceId, snapshot: Board) -> uuid::Uuid {
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let ticket = board_request(w, id, Request::Board);
    board_reply(w, id, ticket, Ok(snapshot));
    board_request(w, id, Request::Timeline { after: 0 })
}

fn show_board(w: &mut Workbench, id: WorkspaceId, snapshot: Board) {
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let ticket = board_request(w, id, Request::Board);
    board_reply(w, id, ticket, Ok(snapshot.clone()));
    // The worktrees read that follows the board has answered with nothing: the first-run
    // panel waits for it.
    w.app
        .state
        .agent_board
        .worktrees
        .get_or_insert_with(Vec::new);
    // The conversation loads with the first snapshot.
    if w.app.state.agent_board.timeline_loading {
        load_timeline(w, id, snapshot);
    }
}

/// Takes a poll and returns its ticket. Once the conversation has loaded, polling reads it
/// and its reply carries the board; an empty page answers that part here.
fn poll_read(w: &mut Workbench, id: WorkspaceId) -> uuid::Uuid {
    use daedalus_proto::agent_bus::{EventPage, Reply};
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request,
        ..
    } = w.command()
    else {
        panic!("expected an Agent Board poll");
    };
    assert_eq!(workspace_id, id);
    match request {
        Request::Board => {}
        Request::Timeline { after } => board_detail(
            w,
            id,
            ticket,
            Reply::Timeline {
                page: EventPage {
                    cursor: after,
                    gap: false,
                    events: Vec::new(),
                },
            },
        ),
        other => panic!("expected a board or timeline poll, got {other:?}"),
    }
    ticket
}

/// Answers a poll with the board.
fn answer_poll(w: &mut Workbench, id: WorkspaceId, snapshot: Board) {
    let ticket = poll_read(w, id);
    board_reply(w, id, ticket, Ok(snapshot));
}

/// Answers the conversation's first read, which follows the first board, with no events.
fn load_timeline(w: &mut Workbench, id: WorkspaceId, snapshot: Board) {
    use daedalus_proto::agent_bus::{EventPage, Reply};
    let ticket = board_request(w, id, Request::Timeline { after: 0 });
    board_detail(
        w,
        id,
        ticket,
        Reply::Timeline {
            page: EventPage {
                cursor: 0,
                gap: false,
                events: Vec::new(),
            },
        },
    );
    board_reply(w, id, ticket, Ok(snapshot));
}

fn start_managed_board(
    w: &mut Workbench,
    workspace: WorkspaceInfo,
    board: daedalus_proto::agent_plan::Board,
) -> WorkspaceId {
    use daedalus_proto::actions_v2::ActionRequest;
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.agent_board.plans_supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentPlan {
        ticket,
        request: ActionRequest::AgentPlanGet { workspace_id },
        ..
    } = w.command()
    else {
        panic!("opening the board must fetch plan state");
    };
    assert_eq!(workspace_id, id);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(board)),
    });
    id
}

fn managed_plan(
    status: daedalus_proto::agent_plan::PlanStatus,
    task_status: daedalus_proto::agent_plan::TaskStatus,
) -> daedalus_proto::agent_plan::Plan {
    use daedalus_proto::agent_plan::{Plan, Task, TaskAccess, TaskSpec};
    Plan {
        id: uuid::Uuid::new_v4(),
        goal: "Deliver and review a patch".into(),
        lead: "lead".into(),
        team: vec!["builder".into(), "reviewer".into()],
        revision: 2,
        status,
        approval: None,
        feedback: None,
        cancellation_reason: None,
        tasks: vec![Task {
            spec: TaskSpec {
                id: "patch".into(),
                assignee: "builder".into(),
                goal: "Write the patch".into(),
                done_when: "The targeted tests pass".into(),
                dependencies: Vec::new(),
                access: TaskAccess::Write,
                expected_outputs: vec!["Git commit and test summary".into()],
            },
            status: task_status,
            attempts: Vec::new(),
            recoveries: Vec::new(),
        }],
        previous_tasks: Vec::new(),
    }
}

mod plans;
