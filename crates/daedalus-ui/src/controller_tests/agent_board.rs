use super::*;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Request, Task};
use daedalus_ui::agent_board::Action;

mod activity_inbox;

mod approvals;
mod board_navigation;

mod dispatch;
mod managed_goals;
mod mission;

mod participants;
mod task_inspector;
mod team_and_work;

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

/// The board at a desktop size, where every region sits side by side.
fn rendered_board(w: &Workbench) -> daedalus_ui::agent_board::BoardLayout {
    use daedalus_ui::layout::Rect;
    daedalus_ui::agent_board::layout(&w.app.state, Rect::new(0., 0., 1440., 900.), 1.)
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
    // A restored inbox thread loads first; its test answers the conversation after it.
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
