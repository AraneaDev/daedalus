//! The conversation column: one feed of messages, result cards and folded routine events,
//! with a box under it that writes to the team or to one agent as the person.

use super::*;
use daedalus_proto::agent_bus::{Event, EventKind, Outcome, PERSON, Participant, TEAM};
use daedalus_proto::board_copy::{self, Tone};
use daedalus_ui::agent_board::{ActivityType, Appearance, BoardLayout, Details, Item, Region};

/// 20:31, 20:34 and 20:40 UTC on the same day.
const AT_2031: u64 = 1_765_053_060_000;
const AT_2034: u64 = 1_765_053_240_000;
const AT_2040: u64 = 1_765_053_600_000;

fn agent(name: &str, pane: PaneId) -> Participant {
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

fn event(sequence: u64, at_ms: u64, kind: EventKind) -> Event {
    Event {
        sequence,
        kind,
        at_ms,
    }
}

fn message(sequence: u64, at_ms: u64, from: &str, to: &str, text: &str) -> Event {
    event(
        sequence,
        at_ms,
        EventKind::Message {
            from: from.into(),
            to: to.into(),
            text: text.into(),
        },
    )
}

fn joined(sequence: u64, at_ms: u64, name: &str) -> Event {
    event(
        sequence,
        at_ms,
        EventKind::Joined {
            name: name.into(),
            pane: PaneId::new(),
        },
    )
}

fn finished(sequence: u64, name: &str, task: uuid::Uuid, outcome: Outcome, result: &str) -> Event {
    event(
        sequence,
        AT_2040,
        EventKind::TaskFinished {
            name: name.into(),
            task,
            outcome,
            result: result.into(),
        },
    )
}

/// A board with a lead, two builders and a reviewer, all online, and the board's times
/// read in UTC.
fn conversation_board() -> (Workbench, WorkspaceId) {
    let mut w = Workbench::new();
    let ws = workspace("Conversation");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: vec![
                agent("lead", pane),
                agent("builder-1", PaneId::new()),
                agent("reviewer", PaneId::new()),
            ],
            ..Board::default()
        },
    );
    w.app.state.agent_board.utc_offset = Some(0);
    (w, id)
}

fn conversation(board: &BoardLayout) -> Vec<&Item> {
    board
        .items
        .iter()
        .filter(|item| board.region_of(item) == Region::Conversation)
        .collect()
}

fn find<'a>(board: &'a BoardLayout, label: &str) -> Option<&'a Item> {
    conversation(board)
        .into_iter()
        .find(|item| item.label == label)
}

fn shows(w: &Workbench, label: &str) -> bool {
    find(&rendered_board(w), label).is_some()
}

fn type_and_send(w: &mut Workbench, text: &str) {
    w.app.activate_agent_board(Action::ComposeField);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ComposeField));
    assert!(w.app.agent_board_text(text));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
}

#[test]
fn messages_read_as_chat_with_time_and_parties() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![
        message(1, AT_2031, "reviewer", "lead", "Build log attached"),
        message(2, AT_2040, PERSON, TEAM, "Ship it tonight"),
    ];
    let board = rendered_board(&w);
    let first = find(&board, "20:31 · reviewer → lead").expect("first header");
    assert_eq!(first.appearance, Appearance::MessageMeta);
    let body = find(&board, "Build log attached").expect("first body");
    assert_eq!(body.appearance, Appearance::MessageBody);
    let second = find(&board, "20:40 · you → team").expect("the person's message");
    let second_body = find(&board, "Ship it tonight").unwrap();
    // Newest at the bottom, each header over its text.
    assert!(first.rect.y < body.rect.y);
    assert!(body.rect.y < second.rect.y);
    assert!(second.rect.y < second_body.rect.y);
    // No message reads as an event line any more.
    assert!(!shows(&w, "reviewer → lead · Build log attached"));
}

#[test]
fn message_text_with_bidi_overrides_renders_inert_in_the_feed_and_the_thread() {
    let (mut w, id) = conversation_board();
    // "Pay to \u{202e}gnp.exe" would read as "Pay to exe.png" with the override left in.
    let spoof = message(
        1,
        AT_2031,
        "builder-1",
        "lead",
        "Pay to \u{202e}gnp.exe\u{202c} now\u{200b}",
    );
    w.app.state.agent_board.timeline = vec![spoof.clone()];
    let feed = rendered_board(&w);
    let body = find(&feed, "Pay to gnp.exe now").expect("cleaned body");
    assert_eq!(body.appearance, Appearance::MessageBody);

    let board = Board {
        orchestrator: Some("lead".into()),
        participants: vec![
            agent("lead", PaneId::new()),
            agent("builder-1", PaneId::new()),
        ],
        recent: vec![spoof],
        ..Board::default()
    };
    open_agent_drawer(&mut w, id, "builder-1", board);
    let rendered = rendered_board(&w);
    let thread: Vec<&str> = rendered
        .items
        .iter()
        .filter(|item| {
            item.appearance == Appearance::MessageBody && rendered.region_of(item) == Region::Drawer
        })
        .map(|item| item.label.as_str())
        .collect();
    assert_eq!(thread, ["Pay to gnp.exe now"]);
    assert!(
        rendered
            .items
            .iter()
            .all(|item| !item.label.contains(['\u{202e}', '\u{202c}', '\u{200b}']))
    );
}

#[test]
fn results_are_cards_that_open_the_task_drawer() {
    let (mut w, _) = conversation_board();
    let brief = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder-1".into(),
        goal: "Write the patch".into(),
        done_when: "The tests pass".into(),
        artifacts: Vec::new(),
        claimed: true,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app.state.agent_board.timeline = vec![
        event(
            1,
            AT_2031,
            EventKind::TaskDispatched {
                task: brief.clone(),
            },
        ),
        finished(
            2,
            "builder-1",
            brief.id,
            Outcome::Completed,
            "All tests pass\nSee the log",
        ),
    ];
    let board = rendered_board(&w);
    let card = conversation(&board)
        .into_iter()
        .find(|item| matches!(item.appearance, Appearance::ResultCard { .. }))
        .expect("a result card");
    assert_eq!(
        card.appearance,
        Appearance::ResultCard {
            tone: Tone::Working
        }
    );
    let inside = |label: &str| {
        let item = find(&board, label).unwrap_or_else(|| panic!("{label} on the card"));
        assert!(
            card.rect.contains(item.rect.x + 1., item.rect.y + 1.),
            "{label} sits on the card"
        );
        item
    };
    assert_eq!(
        inside("Completed").appearance,
        Appearance::StatePill(Tone::Working)
    );
    inside("Write the patch");
    inside("20:40");
    inside("All tests pass");
    let follow_up = inside(board_copy::FOLLOW_UP_TASK);
    assert_eq!(follow_up.action, Some(Action::FollowUp(2)));
    let details = inside(board_copy::DETAILS).action.clone().unwrap();
    assert_eq!(details, Action::ResultDetails(2));
    w.app.activate_agent_board(details);
    assert_eq!(w.app.state.agent_board.details, Some(Details::Result(2)));
    assert!(rendered_board(&w).regions.drawer.is_some());
}

#[test]
fn routine_events_fold_into_one_line_that_expands() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![
        joined(1, AT_2034, "docs"),
        event(
            2,
            AT_2034,
            EventKind::OrchestratorSelected {
                name: "lead".into(),
            },
        ),
        joined(3, AT_2040, "builder-2"),
        message(4, AT_2040, "lead", "docs", "Welcome"),
    ];
    let board = rendered_board(&w);
    let fold = find(&board, "20:34 · Agent joined · docs · 2 more events").expect("folded run");
    assert_eq!(fold.appearance, Appearance::FoldLine);
    let toggle = find(&board, "Show 2 more events").expect("fold toggle");
    assert_eq!(toggle.action, Some(Action::ToggleFold(1)));
    assert!(!shows(&w, "20:34 · Orchestrator selected · lead"));
    assert!(shows(&w, "Welcome"), "a message ends the run");

    w.app.activate_agent_board(Action::ToggleFold(1));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ToggleFold(1)));
    let board = rendered_board(&w);
    let hide = find(&board, "Hide 2 events").expect("open toggle");
    assert_eq!(hide.action, Some(Action::ToggleFold(1)));
    for line in [
        "20:34 · Agent joined · docs",
        "20:34 · Orchestrator selected · lead",
        "20:40 · Agent joined · builder-2",
    ] {
        assert!(shows(&w, line), "{line}");
    }
    w.app.activate_agent_board(Action::ToggleFold(1));
    assert!(shows(&w, "Show 2 more events"));
    assert!(!shows(&w, "20:40 · Agent joined · builder-2"));
}

#[test]
fn blocked_results_and_undelivered_briefs_never_fold() {
    let (mut w, _) = conversation_board();
    let task = uuid::Uuid::new_v4();
    w.app.state.agent_board.timeline = vec![
        joined(1, AT_2031, "a"),
        joined(2, AT_2031, "b"),
        finished(
            3,
            "builder-1",
            task,
            Outcome::Blocked,
            "Waiting for the API key",
        ),
        event(
            4,
            AT_2034,
            EventKind::BriefUndelivered {
                name: "reviewer".into(),
                brief: "[daedalus] You are reviewer.".into(),
            },
        ),
        joined(5, AT_2040, "c"),
        joined(6, AT_2040, "d"),
    ];
    let board = rendered_board(&w);
    let folds: Vec<_> = conversation(&board)
        .into_iter()
        .filter(|item| item.appearance == Appearance::FoldLine)
        .map(|item| item.label.clone())
        .collect();
    assert_eq!(
        folds,
        [
            "20:31 · Agent joined · a · 1 more event",
            "20:40 · Agent joined · c · 1 more event",
        ]
    );
    let pill = find(&board, "Blocked").expect("the blocked result shows");
    assert_eq!(pill.appearance, Appearance::StatePill(Tone::Bad));
    assert!(shows(&w, "Waiting for the API key"));
    assert!(shows(&w, "20:34 · Brief not delivered · reviewer"));
    let copy = find(&board, board_copy::COPY_BRIEF).expect("Copy brief stays");
    assert_eq!(
        copy.action,
        Some(Action::CopyBrief("[daedalus] You are reviewer.".into()))
    );
}

#[test]
fn a_plain_message_goes_to_the_whole_team_from_the_person() {
    let (mut w, id) = conversation_board();
    let board = rendered_board(&w);
    let field = conversation(&board)
        .into_iter()
        .find(|item| item.action == Some(Action::ComposeField))
        .expect("the conversation box");
    assert_eq!(field.label, board_copy::COMPOSE_PLACEHOLDER);
    let send = find(&board, board_copy::SEND_MESSAGE).expect("Send message");
    assert_eq!(send.action, Some(Action::SendConversation));
    assert!(send.rect.y >= field.rect.y - 1. && send.rect.x > field.rect.x);

    type_and_send(&mut w, "Rerun the suite");
    let ticket = board_request(
        &w,
        id,
        Request::Send {
            from: PERSON.into(),
            to: TEAM.into(),
            text: "Rerun the suite".into(),
        },
    );
    assert_eq!(
        w.app.state.agent_board.conversation_draft,
        "Rerun the suite"
    );
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert!(w.app.state.agent_board.conversation_draft.is_empty());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ComposeField));
}

#[test]
fn a_second_send_while_the_first_is_in_flight_sends_nothing() {
    let (mut w, id) = conversation_board();
    type_and_send(&mut w, "Rerun the suite");
    let send = Request::Send {
        from: PERSON.into(),
        to: TEAM.into(),
        text: "Rerun the suite".into(),
    };
    let ticket = board_request(&w, id, send.clone());
    // A double Enter, then a click on Send message, while the first is on its way.
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    w.app.activate_agent_board(Action::SendConversation);
    assert_eq!(w.app.state.agent_board.deferred, None);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert!(w.app.state.agent_board.conversation_draft.is_empty());
    // Whatever follows the reply, the team hears the message once.
    while let Ok(command) = w.commands.try_recv() {
        assert!(
            !matches!(
                command,
                UiCommand::AgentBoard {
                    request: Request::Send { .. },
                    ..
                }
            ),
            "the message was sent twice"
        );
    }
}

#[test]
fn an_at_name_message_goes_to_that_agent_only() {
    let (mut w, id) = conversation_board();
    w.app.activate_agent_board(Action::ComposeField);
    w.app.agent_board_text("@builder-1 rerun");
    w.app.activate_agent_board(Action::SendConversation);
    board_request(
        &w,
        id,
        Request::Send {
            from: PERSON.into(),
            to: "builder-1".into(),
            text: "rerun".into(),
        },
    );
}

#[test]
fn an_unknown_at_name_is_refused_before_sending() {
    let (mut w, _) = conversation_board();
    type_and_send(&mut w, "@builder-9 rerun");
    assert!(w.idle(), "nothing reaches the daemon");
    let refusal = board_copy::unknown_agent("builder-9");
    assert_eq!(refusal, "No agent named builder-9 is on the board.");
    assert!(shows(&w, &refusal));
    assert_eq!(
        w.app.state.agent_board.conversation_draft,
        "@builder-9 rerun"
    );
    // Editing the draft clears the refusal.
    w.app
        .agent_board_key(&Key::Named(NamedKey::Backspace), None, false);
    assert!(!shows(&w, &refusal));
}

#[test]
fn the_agent_filter_shows_its_messages_both_ways_and_its_results() {
    let (mut w, _) = conversation_board();
    let (mine, theirs) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    w.app.state.agent_board.timeline = vec![
        message(1, AT_2031, "lead", "builder-1", "Start with the logs"),
        message(2, AT_2031, "builder-1", "lead", "Logs read"),
        message(3, AT_2034, "reviewer", "lead", "Review queued"),
        finished(4, "builder-1", mine, Outcome::Completed, "Patch written"),
        finished(5, "reviewer", theirs, Outcome::Completed, "Review written"),
    ];
    let picker = find(&rendered_board(&w), "Agent · Everyone")
        .expect("the agent picker")
        .action
        .clone()
        .unwrap();
    assert_eq!(picker, Action::ConversationAgentPicker);
    w.app.activate_agent_board(picker);
    let board = rendered_board(&w);
    let options: Vec<_> = conversation(&board)
        .into_iter()
        .filter_map(|item| match &item.action {
            Some(Action::Conversation(filter)) if filter.kind == ActivityType::All => {
                Some(item.label.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        options,
        ["All", "Everyone", "builder-1", "lead", "reviewer"]
    );
    let builder = find(&board, "builder-1").unwrap().action.clone().unwrap();
    w.app.activate_agent_board(builder);
    assert_eq!(
        w.app.state.agent_board.conversation.agent.as_deref(),
        Some("builder-1")
    );
    assert!(shows(&w, "Agent · builder-1"));
    for shown in ["Start with the logs", "Logs read", "Patch written"] {
        assert!(shows(&w, shown), "{shown}");
    }
    for hidden in ["Review queued", "Review written"] {
        assert!(!shows(&w, hidden), "{hidden}");
    }
}

#[test]
fn reply_from_needs_you_prefills_the_agent_and_focuses_the_box() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![message(1, AT_2031, "lead", PERSON, "Merge it?")];
    let board = rendered_board(&w);
    let reply = board
        .items
        .iter()
        .find(|item| item.label == board_copy::REPLY)
        .unwrap()
        .action
        .clone()
        .unwrap();
    assert_eq!(reply, Action::ReplyTo("lead".into()));
    w.app.activate_agent_board(reply);
    let panel = &w.app.state.agent_board;
    assert!(panel.editor.is_none(), "no message drawer opens");
    assert_eq!(panel.conversation_draft, "@lead ");
    assert_eq!(panel.focused, Some(Action::ComposeField));
    let board = rendered_board(&w);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::ComposeField)
                && board.region_of(item) == Region::Conversation)
    );
}

/// A wide board: Needs you and Work keep a column beside an open drawer, the
/// conversation does not.
fn wide(w: &Workbench) -> BoardLayout {
    daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1700., 900.),
        1.,
    )
}

fn action_of(board: &BoardLayout, label: &str) -> Action {
    board
        .items
        .iter()
        .find(|item| item.label == label)
        .and_then(|item| item.action.clone())
        .unwrap_or_else(|| panic!("{label} is on the board"))
}

#[test]
fn reply_beside_an_open_drawer_closes_it_and_types_into_the_box() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![message(1, AT_2031, "lead", PERSON, "Merge it?")];
    let opener = Action::OpenDrawer(Drawer::Agent("builder-1".into()));
    w.app.focus_agent_board(opener.clone());
    w.app.activate_agent_board(opener);
    let board = wide(&w);
    assert!(board.drawer().is_some(), "the agent drawer is open");
    assert!(
        conversation(&board).is_empty(),
        "the drawer hides the conversation"
    );
    w.app
        .activate_agent_board(action_of(&board, board_copy::REPLY));
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.agent_drawer, None);
    assert_eq!(panel.drawer(), None);
    assert_eq!(panel.drawer_return, None);
    assert_eq!(panel.conversation_draft, "@lead ");
    assert_eq!(panel.focused, Some(Action::ComposeField));
    let board = wide(&w);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::ComposeField)
                && board.region_of(item) == Region::Conversation)
    );
    // The next key lands in the box.
    w.app.commit_text("ship it".into());
    assert_eq!(w.app.state.agent_board.conversation_draft, "@lead ship it");
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ComposeField));
}

#[test]
fn show_all_beside_an_open_drawer_closes_it_and_shows_the_filter() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![finished(
        1,
        "builder-1",
        uuid::Uuid::new_v4(),
        Outcome::Completed,
        "Patch written",
    )];
    w.app
        .activate_agent_board(Action::OpenDrawer(Drawer::Agent("lead".into())));
    let board = wide(&w);
    assert!(board.drawer().is_some(), "the agent drawer is open");
    let show_all = action_of(&board, board_copy::SHOW_ALL_IN_CONVERSATION);
    w.app.activate_agent_board(show_all.clone());
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.drawer(), None);
    assert_eq!(panel.conversation.kind, ActivityType::Results);
    assert_eq!(panel.focused, Some(show_all.clone()));
    let board = wide(&w);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(show_all.clone())
                && board.region_of(item) == Region::Conversation)
    );
}

#[test]
fn results_include_goal_reports_for_the_assignee_and_lead_without_standalone_actions() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![
        finished(
            1,
            "reviewer",
            uuid::Uuid::new_v4(),
            Outcome::Completed,
            "Reviewed",
        ),
        event(
            2,
            AT_2040,
            EventKind::PlanTaskReported {
                plan: uuid::Uuid::new_v4(),
                task_id: "patch".into(),
                assignee: "builder-1".into(),
                lead: "lead".into(),
                outcome: Outcome::Blocked,
            },
        ),
    ];
    let show_all = action_of(&wide(&w), board_copy::SHOW_ALL_IN_CONVERSATION);
    w.app.activate_agent_board(show_all);
    let report = "20:40 · Plan task Blocked · builder-1 · patch";
    assert!(shows(&w, "Reviewed"));
    assert!(shows(&w, report));

    w.app.state.agent_board.timeline.remove(0);
    for name in ["builder-1", "lead"] {
        w.app.state.agent_board.conversation.agent = Some(name.into());
        assert!(shows(&w, report));
        assert!(!shows(&w, board_copy::DETAILS));
        assert!(!shows(&w, board_copy::FOLLOW_UP_TASK));
    }
    w.app.state.agent_board.conversation.agent = Some("reviewer".into());
    assert!(!shows(&w, report));
    assert!(shows(&w, board_copy::CONVERSATION_NO_MATCH));
}

#[test]
fn the_feed_is_a_log_that_announces_new_entries_politely() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = vec![message(1, AT_2031, "reviewer", "lead", "Done")];
    let layout = w.app.layout_for(ViewportMetrics {
        size: (1800, 900).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let tree = crate::accessibility::workbench_tree_with_layout(
        &w.app.state,
        1800.,
        900.,
        1.,
        &mut Default::default(),
        None,
        Some(&layout),
    );
    let (_, log) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == accesskit::Role::Log)
        .expect("the feed is a log");
    assert_eq!(log.live(), Some(accesskit::Live::Polite));
    let labels: Vec<_> = log
        .children()
        .iter()
        .filter_map(|id| {
            tree.nodes
                .iter()
                .find(|(node, _)| node == id)
                .and_then(|(_, node)| node.label())
        })
        .collect();
    assert_eq!(labels, ["20:31 · reviewer → lead", "Done"]);
    let (_, field) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == accesskit::Role::TextInput)
        .expect("the conversation box");
    assert_eq!(field.label(), Some("Message"));
    assert_eq!(field.placeholder(), Some(board_copy::COMPOSE_PLACEHOLDER));
}

#[test]
fn the_feed_keeps_its_newest_entry_in_view_while_filters_are_used() {
    let (mut w, _) = conversation_board();
    w.app.state.agent_board.timeline = (1..=60)
        .map(|n| message(n, AT_2031, "lead", "builder-1", &format!("Note {n}")))
        .collect();
    assert!(shows(&w, "Note 60"));
    assert!(!shows(&w, "Note 1"));

    // The filters sit above the feed, so the one just chosen keeps focus without
    // pulling the feed back to its oldest entries.
    let messages = Action::Conversation(daedalus_ui::agent_board::ConversationFilter {
        kind: ActivityType::Messages,
        agent: None,
    });
    w.app.activate_agent_board(messages.clone());
    assert_eq!(w.app.state.agent_board.focused, Some(messages.clone()));
    let board = rendered_board(&w);
    assert!(
        conversation(&board)
            .iter()
            .any(|item| item.action.as_ref() == Some(&messages))
    );
    assert!(find(&board, "Note 60").is_some());

    // A new entry arrives in view while the feed sits at its end.
    w.app.focus_agent_board(messages);
    w.app
        .state
        .agent_board
        .timeline
        .push(message(61, AT_2034, "builder-1", "lead", "Note 61"));
    assert!(shows(&w, "Note 61"));

    // The picker's list heads the feed: opening it shows the list, choosing returns to
    // the newest entry.
    w.app.activate_agent_board(Action::ConversationAgentPicker);
    assert!(shows(&w, "Everyone"));
    assert!(shows(&w, "reviewer"));
    let everyone = find(&rendered_board(&w), "Everyone")
        .unwrap()
        .action
        .clone()
        .unwrap();
    w.app.activate_agent_board(everyone);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ConversationAgentPicker)
    );
    assert!(shows(&w, "Note 61"));
}

#[test]
fn template_ready_once_undelivered_brief_is_an_independent_local_draft() {
    use daedalus_ui::agent_board::{EditorKind, Field};
    let (mut w, _) = conversation_board();
    let original = "Review the changes.\nCheck first.";
    let panel = &mut w.app.state.agent_board;
    panel.set_compose("Keep my conversation draft".into());
    panel.timeline = vec![event(
        1,
        AT_2031,
        EventKind::BriefUndelivered {
            name: "reviewer".into(),
            brief: original.into(),
        },
    )];
    let board = rendered_board(&w);
    let edit = find(&board, "Edit brief").unwrap().action.clone().unwrap();
    w.app.activate_agent_board(edit);
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.value(Field::Brief), original);
    let session = editor.session;
    let revised = "Check the tests.\nThen review.";
    w.app
        .activate_agent_board(Action::SetField(Field::Brief, session, revised.into()));
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Brief("Other".into())));
    w.app.activate_agent_board(Action::Submit);
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.editor.as_ref().unwrap().value(Field::Brief), revised);
    assert_eq!(panel.conversation_draft, "Keep my conversation draft");
    assert!(panel.notice.is_some());
    if matches!(panel.notice, Some((_, false))) {
        assert_eq!(w.app.clipboard_text().as_deref(), Some(revised));
    }
    assert!(w.idle(), "editing and copying never submit a board request");
}
