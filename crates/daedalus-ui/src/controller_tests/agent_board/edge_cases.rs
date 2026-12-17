//! Focus, filter and palette edge cases of the native board: where focus returns after a
//! drawer opened from another drawer, what a send does to the Agent filter, and the guards
//! that keep a start, a read or a hidden box honest.

use super::*;
use daedalus_proto::agent_bus::{Event, EventKind, PERSON, Participant, TEAM};
use daedalus_proto::agent_team::{self, AgentOutcome, WorktreeStatus};
use daedalus_proto::board_copy;
use daedalus_ui::agent_board::{
    ActivityType, ConversationFilter, DraftMode, PlanAction, PlanView, TeamAction, WorktreeAction,
};
use daedalus_ui::state::GlobalCommand;

fn member(name: &str, pane: daedalus_proto::PaneId) -> Participant {
    Participant {
        name: name.into(),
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
    }
}

/// A board with a lead and two builders, all online.
fn crew(w: &Workbench) -> Board {
    let lead = w.app.state.workspaces[0].panes[0];
    Board {
        orchestrator: Some("lead".into()),
        participants: vec![
            member("lead", lead),
            member("builder-1", daedalus_proto::PaneId::new()),
            member("builder-2", daedalus_proto::PaneId::new()),
        ],
        ..Board::default()
    }
}

fn crew_board(name: &str) -> (Workbench, WorkspaceId, Board) {
    let mut w = Workbench::new();
    let ws = workspace(name);
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = crew(&w);
    show_board(&mut w, id, board.clone());
    (w, id, board)
}

fn labels(w: &Workbench) -> Vec<String> {
    rendered_board(w)
        .items
        .into_iter()
        .map(|item| item.label)
        .collect()
}

fn shown(w: &Workbench, label: &str) -> bool {
    labels(w).iter().any(|item| item == label)
}

fn escape(w: &mut Workbench) {
    use winit::keyboard::{Key, NamedKey};
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
}

fn message(sequence: u64, from: &str, to: &str, text: &str) -> Event {
    Event {
        sequence,
        at_ms: 1_765_053_060_000,
        kind: EventKind::Message {
            from: from.into(),
            to: to.into(),
            text: text.into(),
        },
    }
}

#[test]
fn drawer_opened_from_a_drawer_returns_focus_to_its_opener() {
    let (mut w, id, board) = crew_board("Nested drawers");
    let first = Action::OpenDrawer(Drawer::Agent("builder-1".into()));
    let second = Action::OpenDrawer(Drawer::Agent("builder-2".into()));
    open_agent_drawer(&mut w, id, "builder-1", board.clone());
    // The second agent's card sits beside the open drawer; it opens in place of the first.
    open_agent_drawer(&mut w, id, "builder-2", board);
    escape(&mut w);
    assert_eq!(w.app.state.agent_board.agent_drawer, None);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(second),
        "focus lands on the card that opened the drawer last, not on the first one"
    );
    assert_ne!(w.app.state.agent_board.focused, Some(first));
    assert_eq!(w.app.state.agent_board.drawer_return, None);

    // The Start dialog opened from an agent drawer returns to its own opener too.
    let (mut w, id, board) = crew_board("Dialog from drawer");
    open_agent_drawer(&mut w, id, "builder-1", board);
    let start = Action::Team(TeamAction::Open(DraftMode::Team));
    w.app.activate_agent_board(start.clone());
    assert!(w.app.state.agent_board.team_dialog().is_some());
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    assert_eq!(w.app.state.agent_board.focused, Some(start));
    assert_eq!(w.app.state.agent_board.drawer_return, None);
}

#[test]
fn closing_the_top_drawer_restores_the_opener_beneath() {
    let mut panel = daedalus_ui::agent_board::AgentBoard::default();
    let board_row = Action::OpenDrawer(Drawer::Agent("lead".into()));
    let inside = Action::Edit(daedalus_ui::agent_board::EditorKind::Dispatch);
    panel.push_drawer_opener(board_row.clone());
    panel.agent_drawer = Some("lead".into());
    // Opened from inside the open drawer: the drawer beneath keeps its opener.
    panel.push_drawer_opener(inside.clone());
    assert_eq!(panel.pop_drawer_opener(), Some(inside));
    assert_eq!(panel.pop_drawer_opener(), Some(board_row));
    // Nothing open any more: no opener survives to a later, unrelated drawer.
    panel.push_drawer_opener(Action::Toggle);
    panel.agent_drawer = None;
    assert_eq!(panel.pop_drawer_opener(), Some(Action::Toggle));
    assert_eq!(panel.pop_drawer_opener(), None);
}

#[test]
fn bare_mention_draft_explains_itself() {
    let (mut w, _, _) = crew_board("Bare mention");
    w.app.activate_agent_board(Action::ComposeField);
    w.app.agent_board_text("@builder-1");
    w.app.activate_agent_board(Action::SendConversation);
    assert!(w.idle(), "nothing is sent");
    let explanation = board_copy::bare_mention("@builder-1").expect("a bare mention");
    assert!(shown(&w, &explanation), "{:?}", labels(&w));
    assert_eq!(w.app.state.agent_board.conversation_draft, "@builder-1");
}

#[test]
fn team_send_clears_the_agent_filter() {
    let (mut w, id, _) = crew_board("Team send");
    w.app.state.agent_board.timeline = vec![message(1, "lead", "builder-1", "Start")];
    w.app
        .activate_agent_board(Action::Conversation(ConversationFilter {
            kind: ActivityType::All,
            agent: Some("builder-1".into()),
        }));
    assert_eq!(
        w.app.state.agent_board.conversation.agent.as_deref(),
        Some("builder-1")
    );
    w.app.activate_agent_board(Action::ComposeField);
    w.app.agent_board_text("Everyone, stop");
    w.app.activate_agent_board(Action::SendConversation);
    let send = Request::Send {
        from: PERSON.into(),
        to: TEAM.into(),
        text: "Everyone, stop".into(),
    };
    let ticket = board_request(&w, id, send);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert_eq!(
        w.app.state.agent_board.conversation.agent, None,
        "the message to the team shows under Everyone"
    );
}

#[test]
fn filter_pick_keeps_focus_on_the_filter() {
    let (mut w, _, _) = crew_board("Filter pick");
    w.app.activate_agent_board(Action::ConversationAgentPicker);
    assert!(w.app.state.agent_board.agent_picker_open);
    let messages = ConversationFilter {
        kind: ActivityType::Messages,
        agent: None,
    };
    w.app
        .activate_agent_board(Action::Conversation(messages.clone()));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Conversation(messages)),
        "a kind button keeps focus on itself"
    );
    assert!(!w.app.state.agent_board.agent_picker_open);

    // A pick from the open list still returns to the picker.
    w.app.activate_agent_board(Action::ConversationAgentPicker);
    w.app
        .activate_agent_board(Action::Conversation(ConversationFilter {
            kind: ActivityType::Messages,
            agent: Some("builder-1".into()),
        }));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ConversationAgentPicker)
    );
}

fn builder_message() -> Request {
    Request::Send {
        from: PERSON.into(),
        to: "builder-1".into(),
        text: "OK".into(),
    }
}

#[test]
fn deferred_thread_send_preserves_matching_conversation_draft() {
    let (mut w, id, board) = crew_board("Matching drafts");
    w.app
        .activate_agent_board(Action::SetCompose("@builder-1 OK".into()));
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Agent("builder-1".into())));
    let inbox = board_request(
        &w,
        id,
        Request::Inbox {
            name: "builder-1".into(),
            after: 0,
        },
    );
    assert!(matches!(w.command(), UiCommand::AgentTerminalTail { .. }));
    w.app.activate_agent_board(Action::SetThread("OK".into()));
    w.app.activate_agent_board(Action::SendThread);
    assert_eq!(w.app.state.agent_board.deferred, Some(builder_message()));
    board_reply(&mut w, id, inbox, Ok(board.clone()));
    let ticket = board_request(&w, id, builder_message());
    board_reply(&mut w, id, ticket, Ok(board));
    assert_eq!(w.app.state.agent_board.conversation_draft, "@builder-1 OK");
    assert!(w.app.state.agent_board.thread_draft.is_empty());
}

#[test]
fn editing_a_sent_draft_preserves_both_boxes_even_when_the_payload_matches() {
    let (mut w, id, board) = crew_board("Edited draft");
    open_agent_drawer(&mut w, id, "builder-1", board.clone());
    w.app
        .activate_agent_board(Action::SetCompose("@builder-1 OK".into()));
    w.app.activate_agent_board(Action::SetThread("OK".into()));
    w.app.activate_agent_board(Action::SendThread);
    let ticket = board_request(&w, id, builder_message());
    w.app.agent_board_text(" ");
    board_reply(&mut w, id, ticket, Ok(board));
    assert_eq!(w.app.state.agent_board.thread_draft, "OK ");
    assert_eq!(w.app.state.agent_board.conversation_draft, "@builder-1 OK");
}

#[test]
fn a_conversation_failure_does_not_move_to_a_matching_thread() {
    let (mut w, id, board) = crew_board("Matching drafts");
    open_agent_drawer(&mut w, id, "builder-1", board);
    w.app.activate_agent_board(Action::SetThread("OK".into()));
    w.app
        .activate_agent_board(Action::SetCompose("@builder-1 OK".into()));
    w.app.activate_agent_board(Action::SendConversation);
    let ticket = board_request(&w, id, builder_message());
    board_reply(&mut w, id, ticket, Err("Send failed".into()));
    assert_eq!(
        w.app.state.agent_board.error.as_deref(),
        Some("Send failed")
    );
    assert_eq!(w.app.state.agent_board.thread_error, None);
}

#[test]
fn failed_thread_send_shows_one_error() {
    let (mut w, id, board) = crew_board("Thread error");
    open_agent_drawer(&mut w, id, "builder-1", board);
    w.app
        .activate_agent_board(Action::SetThread("Run it again".into()));
    w.app.activate_agent_board(Action::SendThread);
    let ticket = board_request(
        &w,
        id,
        Request::Send {
            from: PERSON.into(),
            to: "builder-1".into(),
            text: "Run it again".into(),
        },
    );
    board_reply(&mut w, id, ticket, Err("Daemon went away".into()));
    assert_eq!(w.app.state.agent_board.thread_draft, "Run it again");
    let in_drawer = labels(&w)
        .iter()
        .filter(|label| label.contains("Daemon went away"))
        .count();
    let in_header = daedalus_ui::agent_board::feedback(&w.app.state)
        .is_some_and(|(text, _)| text.contains("Daemon went away"));
    assert_eq!(
        in_drawer + usize::from(in_header),
        1,
        "once, beside the box"
    );
    assert_eq!(in_drawer, 1);
}

#[test]
fn refresh_queued_still_polls_the_agent_tail() {
    let (mut w, id, board) = crew_board("Queued refresh");
    open_agent_drawer(&mut w, id, "builder-1", board);
    // The first tail read is still out (open_agent_drawer left it unanswered); answer it.
    let pending = w.app.state.agent_board.tail_pending.expect("a tail read");
    w.app.handle_daemon_event(UiEvent::AgentTerminalTail {
        workspace_id: id,
        ticket: pending,
        result: Ok(vec!["line".into()]),
    });
    let due = w
        .app
        .state
        .agent_board
        .tail_refresh_at
        .expect("the next tail read is due");
    w.app.state.agent_board.tail_refresh_at = Some(due);
    w.app.state.agent_board.refresh_queued = true;
    w.app.state.agent_board.refresh_at = None;
    w.commands.try_iter().for_each(drop);
    w.app.poll_agent_board(due);
    assert!(
        w.commands
            .try_iter()
            .any(|command| matches!(command, UiCommand::AgentTerminalTail { .. })),
        "the queued board check does not skip the terminal read"
    );
}

#[test]
fn palette_hides_team_actions_until_the_board_is_read() {
    let mut w = Workbench::new();
    let ws = workspace("Palette gate");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.connection = daedalus_ui::state::ConnectionState::Connected;
    let commands = w.app.state.global_palette_commands();
    assert!(!commands.contains(&GlobalCommand::StartTeam(false)));
    assert!(!commands.contains(&GlobalCommand::AddAgent));
    show_board(&mut w, id, Board::default());
    let commands = w.app.state.global_palette_commands();
    assert!(commands.contains(&GlobalCommand::StartTeam(false)));
    assert!(commands.contains(&GlobalCommand::AddAgent));
}

fn open_start_dialog(w: &mut Workbench, mode: DraftMode) {
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(mode)));
    assert!(w.app.state.agent_board.team_dialog().is_some());
    w.commands.try_iter().for_each(drop);
}

#[test]
fn submit_during_a_start_says_it_is_busy() {
    let (mut w, _, _) = crew_board("Busy start");
    open_start_dialog(&mut w, DraftMode::AddAgent);
    w.app.state.agent_board.team_start = Some(uuid::Uuid::new_v4());
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    assert!(w.idle(), "a second start is not sent");
    assert!(shown(&w, board_copy::START_IN_PROGRESS), "{:?}", labels(&w));
}

#[test]
fn switching_add_agent_to_add_to_team_drops_the_old_outcomes() {
    let (mut w, _, _) = crew_board("Mode switch");
    open_start_dialog(&mut w, DraftMode::AddAgent);
    let spec = agent_team::AgentSpec {
        name: "scout".into(),
        role: "builder".into(),
        client: agent_team::AgentClient::Claude,
        model: None,
        place: agent_team::Place::Shared,
        permissions: agent_team::Permissions::ClientDefault,
        orchestrator: false,
    };
    w.app
        .state
        .agent_board
        .team_draft
        .as_mut()
        .unwrap()
        .outcomes
        .push(AgentOutcome {
            spec,
            error: None,
            pane: None,
        });
    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::AddToTeam)));
    let draft = w.app.state.agent_board.team_dialog().unwrap();
    assert_eq!(draft.mode, DraftMode::AddToTeam);
    assert!(draft.outcomes.is_empty(), "Start is offered again");
    assert!(shown(&w, agent_team::START), "{:?}", labels(&w));
}

#[test]
fn first_run_waits_for_the_worktrees_read() {
    let mut w = Workbench::new();
    let ws = workspace("First run");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert!(
        !shown(&w, board_copy::FIRST_RUN_TITLE),
        "no panel while the worktrees are unread"
    );
    let read = w
        .commands
        .try_iter()
        .find_map(|command| match command {
            UiCommand::AgentTeam {
                ticket,
                request: daedalus_proto::actions_v2::ActionRequest::TeamWorktrees { .. },
                ..
            } => Some(ticket),
            _ => None,
        })
        .expect("the board read starts a worktrees read");
    w.app.handle_daemon_event(UiEvent::AgentTeam {
        workspace_id: id,
        ticket: read,
        result: Box::new(Ok(agent_team::Reply::Worktrees {
            worktrees: Vec::new(),
        })),
    });
    assert!(shown(&w, board_copy::FIRST_RUN_TITLE), "{:?}", labels(&w));
}

fn worktree(agent: &str) -> WorktreeStatus {
    WorktreeStatus {
        registration_id: None,
        agent_pane: None,
        created_at_ms: 0,
        path: format!("/w/{agent}").into(),
        branch: format!("team/{agent}"),
        base_branch: "master".into(),
        agent: agent.into(),
        agent_on_board: false,
        uncommitted: 0,
        changes: Vec::new(),
        ahead: 0,
        merged: true,
        error: None,
    }
}

#[test]
fn toggling_the_worktrees_section_closes_an_open_removal_question() {
    let (mut w, _, _) = crew_board("Removal popover");
    let status = worktree("scout");
    let path = status.path.clone();
    w.app.state.agent_board.worktrees = Some(vec![status]);
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Remove(path)));
    assert!(w.app.state.agent_board.worktree_removal.is_some());
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Toggle));
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.worktree_removal, None);
}

#[test]
fn refusing_drawer_layer_keeps_reply_visible() {
    use daedalus_proto::agent_plan::{PlanStatus, TaskStatus};
    let mut w = Workbench::new();
    let plan = managed_plan(PlanStatus::Running, TaskStatus::Interrupted);
    start_managed_board(
        &mut w,
        workspace("Refusing layer"),
        daedalus_proto::agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    // Opened from its page, not from the goal line, so Escape steps back through the history.
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Plan(plan.id))));
    assert!(w.app.state.agent_board.plans.view.is_some());
    // The goal page cannot step back while the daemon no longer offers goals.
    w.app.state.agent_board.plans_supported = false;
    w.app.state.agent_board.timeline = vec![message(1, "lead", PERSON, "Merge it?")];
    w.app.activate_agent_board(Action::ReplyTo("lead".into()));
    let panel = &w.app.state.agent_board;
    assert!(panel.plans.view.is_some(), "the layer stayed open");
    assert_eq!(
        panel.conversation_draft, "",
        "no text goes into a box nobody can see"
    );
    assert_ne!(panel.focused, Some(Action::ComposeField));
}

#[test]
fn the_removal_question_sits_above_the_buttons_that_answer_it() {
    let (mut w, id, board) = crew_board("Removal question");
    open_agent_drawer(&mut w, id, "builder-1", board);
    w.app
        .activate_agent_board(Action::ConfirmLeave(Some("builder-1".into())));
    let layout = rendered_board(&w);
    let y = |label: &str| {
        layout
            .items
            .iter()
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("{label} is shown"))
            .rect
            .y
    };
    let question = y(&board_copy::remove_question("builder-1"));
    assert!(question < y(&board_copy::remove_agent("builder-1")));
    assert!(question < y(board_copy::KEEP));
}

#[test]
fn header_focus_is_rechecked_only_when_its_inputs_change() {
    use daedalus_ui::agent_board::header_focus_check_due;
    let (mut w, _, board) = crew_board("Header check");
    w.app.state.agent_board.focused = Some(Action::CheckBoard);
    assert!(header_focus_check_due(&mut w.app.state, (1100, 700, 1)));
    assert!(
        !header_focus_check_due(&mut w.app.state, (1100, 700, 1)),
        "nothing changed since the last check"
    );
    assert!(
        header_focus_check_due(&mut w.app.state, (900, 700, 1)),
        "a resize"
    );
    w.app.state.agent_board.focused = Some(Action::Toggle);
    assert!(header_focus_check_due(&mut w.app.state, (900, 700, 1)));
    assert!(!header_focus_check_due(&mut w.app.state, (900, 700, 1)));
    // A team that starts changes the header's buttons.
    let mut running = board;
    running.team = Some(daedalus_proto::agent_team::Team {
        id: uuid::Uuid::new_v4(),
        name: "Lead + 2 builders".into(),
        members: vec!["lead".into()],
        extra_agents: 0,
        extra_used: 0,
        started_at_ms: 0,
    });
    w.app.state.agent_board.snapshot = Some(running);
    assert!(header_focus_check_due(&mut w.app.state, (900, 700, 1)));
}

/// A board with a claimed task for builder-1, and the card that opens its drawer.
fn claimed_task_board(name: &str) -> (Workbench, WorkspaceId, Board, Task) {
    let mut w = Workbench::new();
    let ws = workspace(name);
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut board = crew(&w);
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder-1".into(),
        goal: "Write the patch".into(),
        done_when: "Checks pass".into(),
        artifacts: Vec::new(),
        claimed: true,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    board.tasks = vec![task.clone()];
    show_board(&mut w, id, board.clone());
    (w, id, board, task)
}

#[test]
fn details_opened_from_an_agent_drawer_return_focus_to_the_task_row_and_leave_no_opener() {
    let (mut w, id, board, task) = claimed_task_board("Details over drawer");
    open_agent_drawer(&mut w, id, "builder-1", board);
    let row = Action::TaskDetails(task.id);
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action == Some(row.clone())),
        "the drawer lists the task"
    );
    w.app.activate_agent_board(row.clone());
    // Details replace the agent drawer (one drawer at a time), so its opener is spent with it.
    let panel = &w.app.state.agent_board;
    assert!(panel.details.is_some() && panel.agent_drawer.is_none());
    w.app.activate_agent_board(Action::CloseDetails);
    let panel = &w.app.state.agent_board;
    assert_eq!(
        panel.focused,
        Some(row),
        "the task's row, which stays on screen"
    );
    assert_eq!(panel.drawer_return, None);
    assert!(panel.drawer_return_below.is_empty());
}

#[test]
fn cancelling_an_editor_over_details_returns_to_the_control_that_opened_it() {
    let (mut w, _, _, task) = claimed_task_board("Editor over details");
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    let finish = Action::Edit(daedalus_ui::agent_board::EditorKind::Finish {
        name: "builder-1".into(),
        task: task.id,
    });
    w.app.activate_agent_board(finish.clone());
    assert!(w.app.state.agent_board.editor.is_some());
    w.app.activate_agent_board(Action::CancelEdit);
    let panel = &w.app.state.agent_board;
    assert!(panel.editor.is_none() && panel.details.is_some());
    assert_eq!(panel.focused, Some(finish), "the Report result button");
    assert_eq!(panel.drawer_return, None, "no stale editor opener is left");
    // Closing the details afterwards lands on the task row, not on the editor's button.
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::TaskDetails(task.id))
    );
}
