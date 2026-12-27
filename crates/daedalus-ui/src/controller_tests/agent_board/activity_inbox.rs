use super::*;
use daedalus_proto::board_copy;

#[test]
fn conversation_distinguishes_loading_empty_and_failed_refreshes() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Activity states");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    // The conversation loads with the board. An agent is on it, so the board shows its
    // regions rather than the first-run panel.
    let board = Board {
        participants: vec![daedalus_proto::agent_bus::Participant {
            name: "builder".into(),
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
        ..Board::default()
    };
    let timeline = open_board(&mut w, id, board.clone());
    let has = |w: &Workbench, text: &str| {
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.label == text)
    };
    let loading = board_copy::CONVERSATION_LOADING;
    let empty = board_copy::CONVERSATION_EMPTY;
    for (width, expected_width) in [(320., 44.), (1120., 36.)] {
        let board = daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., width, 760.),
            1.,
        );
        let refresh = board
            .items
            .iter()
            .find(|item| item.action == Some(Action::RefreshActivity))
            .unwrap();
        assert_eq!(refresh.label, "Check for new events");
        assert_eq!(
            (refresh.rect.width, refresh.rect.height),
            (expected_width, 29.)
        );
        assert!(refresh.refresh_icon_only(1.));
    }
    assert!(has(&w, loading));
    assert!(!has(&w, empty));
    w.app.activate_agent_board(Action::RefreshActivity);
    board_reply(&mut w, id, timeline, Err("Activity is unavailable".into()));
    assert!(w.idle(), "repeated Activity reads should coalesce");
    assert!(has(&w, "Activity is unavailable"));
    assert!(!has(&w, empty));
    assert!(!has(&w, loading));
    assert!(w.app.state.agent_board.error.is_none());

    w.app.activate_agent_board(Action::RefreshActivity);
    let timeline = board_request(&w, id, Request::Timeline { after: 0 });
    assert!(has(&w, loading));
    board_detail(
        &mut w,
        id,
        timeline,
        Reply::Timeline {
            page: EventPage {
                cursor: 0,
                events: vec![],
                gap: false,
            },
        },
    );
    board_reply(&mut w, id, timeline, Ok(board.clone()));
    assert!(has(&w, empty));

    w.app.activate_agent_board(Action::RefreshActivity);
    let timeline = board_request(&w, id, Request::Timeline { after: 0 });
    board_detail(
        &mut w,
        id,
        timeline,
        Reply::Timeline {
            page: EventPage {
                cursor: 1,
                gap: false,
                events: vec![Event {
                    sequence: 1,
                    kind: EventKind::Message {
                        from: "lead".into(),
                        to: "builder".into(),
                        text: "Checks recorded".into(),
                    },
                    at_ms: 0,
                }],
            },
        },
    );
    board_reply(
        &mut w,
        id,
        timeline,
        Err("Board snapshot unavailable".into()),
    );
    assert!(w.app.state.agent_board.error.is_some());
    assert!(!has(&w, "Activity is unavailable"));
    // A message reads as its header, then its text.
    let retained = "Checks recorded";
    assert!(has(&w, "lead → builder"));
    assert!(has(&w, retained));

    w.app.activate_agent_board(Action::RefreshActivity);
    let timeline = board_request(&w, id, Request::Timeline { after: 1 });
    board_reply(
        &mut w,
        id,
        timeline,
        Err("Activity refresh unavailable".into()),
    );
    assert!(has(&w, "Activity refresh unavailable"));
    assert!(has(&w, retained));
    assert!(!has(&w, empty));
}

#[test]
fn delayed_timeline_pages_are_dropped_across_workspaces() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let ws = workspace("First board");
    let other = workspace("Second board");
    let (id, other_id) = (ws.id, other.id);
    w.app.state.set_workspaces(vec![ws, other]);
    let page = |sequence: u64, text: &str| Reply::Timeline {
        page: EventPage {
            cursor: sequence,
            gap: false,
            events: vec![Event {
                sequence,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: "builder".into(),
                    text: text.into(),
                },
                at_ms: 0,
            }],
        },
    };
    let first = open_board(&mut w, id, Board::default());
    board_detail(&mut w, id, first, page(17, "First thread"));
    board_reply(&mut w, id, first, Ok(Board::default()));
    assert_eq!(w.app.state.agent_board.timeline_cursor, 17);

    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let delay = board_request(&w, id, Request::Timeline { after: 17 });
    w.app.state.select_workspace(other_id);
    board_reply(
        &mut w,
        id,
        delay,
        Err("Workspace changed during the request".into()),
    );
    assert_eq!(w.app.state.agent_board.pending, Some(delay));
    assert!(w.app.state.agent_board.error.is_none());
    w.app.poll_agent_board(Instant::now());
    assert!(w.idle());
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let second = board_request(&w, other_id, Request::Board);
    // The first workspace's page arrives late and never reaches the second's feed.
    board_detail(&mut w, id, delay, page(20, "Late page"));
    board_reply(
        &mut w,
        id,
        delay,
        Err("Previous workspace is offline".into()),
    );
    assert_eq!(w.app.state.agent_board.pending, Some(second));
    assert!(w.app.state.agent_board.timeline.is_empty());
    assert!(w.app.state.agent_board.error.is_none());
    board_reply(&mut w, other_id, second, Ok(Board::default()));
    load_timeline(&mut w, other_id, Board::default());
    let rendered = rendered_board(&w);
    assert!(
        !rendered
            .items
            .iter()
            .any(|item| item.label == "Late page" || item.label == "First thread")
    );

    // Back in the first workspace, the feed starts over from the daemon.
    w.app.state.select_workspace(id);
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let restored = board_request(&w, id, Request::Board);
    assert!(w.app.state.agent_board.timeline.is_empty());
    board_reply(&mut w, id, restored, Ok(Board::default()));
}

#[test]
fn manual_board_refresh_waits_for_timeline_and_keeps_recovery_after_a_failed_read() {
    let mut w = Workbench::new();
    let workspace = workspace("Board refresh recovery");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    let timeline = open_board(&mut w, id, Board::default());
    w.app.state.agent_board.needs_review = true;
    w.app.activate_agent_board(Action::CheckBoard);
    assert!(w.app.state.agent_board.refresh_queued);
    assert!(!w.app.state.agent_board.checking);
    assert!(w.idle());
    // A loaded conversation is read again after every board check.
    board_detail(
        &mut w,
        id,
        timeline,
        daedalus_proto::agent_bus::Reply::Timeline {
            page: daedalus_proto::agent_bus::EventPage {
                cursor: 0,
                gap: false,
                events: vec![],
            },
        },
    );
    board_reply(&mut w, id, timeline, Ok(Board::default()));
    let read = board_request(&w, id, Request::Board);
    assert!(w.app.state.agent_board.needs_review);
    board_reply(&mut w, id, read, Err("Board unavailable".into()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(w.app.state.agent_board.can_refresh_board());
    w.app.activate_agent_board(Action::CheckBoard);
    let retry = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, retry, Ok(Board::default()));
    assert!(!w.app.state.agent_board.needs_review);
    let timeline = board_request(&w, id, Request::Timeline { after: 0 });
    w.app.activate_agent_board(Action::CheckBoard);
    let mode = ApprovalMode::AutoStart;
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode { mode }));
    board_reply(&mut w, id, timeline, Ok(Board::default()));
    let write = board_request(&w, id, Request::SetApprovalMode { mode });
    board_reply(&mut w, id, write, Err("Write was not confirmed".into()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(!w.app.state.agent_board.refresh_queued);
    assert!(w.idle());
}

#[test]
fn activity_polling_resumes_from_its_cursor_and_replaces_truncated_history() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};
    use std::time::Duration;

    let mut w = Workbench::new();
    let ws = workspace("Activity replay");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    // An agent is on the board, so its regions show the conversation.
    let board = Board {
        participants: vec![daedalus_proto::agent_bus::Participant {
            name: "builder".into(),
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
        ..Board::default()
    };
    // The conversation loads with the board.
    let request = open_board(&mut w, id, board.clone());
    let page = |sequences: std::ops::RangeInclusive<u64>, gap| {
        let cursor = *sequences.end();
        Reply::Timeline {
            page: EventPage {
                cursor,
                gap,
                events: sequences
                    .map(|sequence| Event {
                        sequence,
                        kind: EventKind::Message {
                            from: "lead".into(),
                            to: "builder".into(),
                            text: format!("Activity {sequence}"),
                        },
                        at_ms: 0,
                    })
                    .collect(),
            },
        }
    };
    board_detail(&mut w, id, uuid::Uuid::new_v4(), page(45..=48, true));
    assert!(w.app.state.agent_board.timeline.is_empty());
    board_detail(&mut w, id, request, page(1..=64, false));
    board_reply(&mut w, id, request, Ok(board.clone()));

    let due = w.app.agent_board_deadline().unwrap();
    w.app.poll_agent_board(due - Duration::from_millis(1));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.poll_agent_board(due);
    assert!(w.app.agent_board_deadline().is_none());
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_agent_board(due);
    let next = board_request(&w, id, Request::Timeline { after: 64 });
    w.app.poll_agent_board(due + Duration::from_secs(10));
    assert!(w.idle());
    board_detail(&mut w, id, next, page(63..=122, false));
    board_reply(&mut w, id, next, Ok(board.clone()));
    let timeline = &w.app.state.agent_board.timeline;
    assert_eq!(
        timeline
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        (1..=122).collect::<Vec<_>>()
    );

    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let gap = board_request(&w, id, Request::Timeline { after: 122 });
    board_detail(&mut w, id, gap, page(200..=201, true));
    board_reply(&mut w, id, gap, Ok(board.clone()));
    let panel = &w.app.state.agent_board;
    assert!(panel.timeline_gap);
    assert_eq!(panel.timeline_cursor, 201);
    assert_eq!(
        panel
            .timeline
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        [200, 201]
    );
    let rendered = rendered_board(&w);
    // Newest at the bottom; each message reads as its header, then its text.
    let visible_activity: Vec<_> = rendered
        .items
        .iter()
        .filter_map(|item| item.label.strip_prefix("Activity "))
        .collect();
    assert_eq!(visible_activity, ["200", "201"]);
    assert_eq!(
        rendered
            .items
            .iter()
            .filter(|item| item.label == "lead → builder")
            .count(),
        2
    );
    w.app.activate_agent_board(Action::Toggle);
    assert!(w.app.agent_board_deadline().is_none());
    w.app.poll_agent_board(due + Duration::from_secs(10));
    assert!(w.idle());
}

#[test]
fn an_undelivered_brief_offers_copy_brief_in_the_conversation() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Undelivered brief");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    // The conversation loads with the board. An agent is on it, so the board shows its
    // regions rather than the first-run panel.
    let board = Board {
        participants: vec![daedalus_proto::agent_bus::Participant {
            name: "builder".into(),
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
        ..Board::default()
    };
    let timeline = open_board(&mut w, id, board.clone());
    board_detail(
        &mut w,
        id,
        timeline,
        Reply::Timeline {
            page: EventPage {
                cursor: 1,
                gap: false,
                events: vec![Event {
                    sequence: 1,
                    kind: EventKind::BriefUndelivered {
                        name: "builder".into(),
                        brief: "[daedalus] You are builder.".into(),
                    },
                    at_ms: 0,
                }],
            },
        },
    );
    let items = rendered_board(&w).items;
    assert!(
        items
            .iter()
            .any(|item| item.label == "Brief not delivered · builder")
    );
    let copy = Action::CopyBrief("[daedalus] You are builder.".into());
    let button = items
        .iter()
        .find(|item| item.label == "Copy brief")
        .unwrap();
    assert_eq!(button.action.as_ref(), Some(&copy));
    w.app.activate_agent_board(copy);
    assert!(w.idle(), "copying sends nothing to the daemon");
    // The same feedback the board's other copy actions give; a machine without a
    // clipboard reports the failure there instead.
    match w.app.state.agent_board.notice.clone() {
        Some((text, false)) => {
            assert_eq!(text, "Brief copied.");
            assert_eq!(
                w.app.clipboard_text().as_deref(),
                Some("[daedalus] You are builder.")
            );
        }
        Some((text, true)) => assert!(text.contains("clipboard"), "{text}"),
        None => panic!("copying gave no feedback"),
    }
}

#[test]
fn inbox_reads_window_mode() {
    use daedalus_proto::{
        agent_bus::{Event, EventKind, Outcome},
        rpc::{InboxRead, InboxReads, InboxReceipt},
    };
    use uuid::Uuid;
    let mut w = Workbench::new();
    let ws = workspace("Review");
    let id = ws.id;
    let task = Uuid::new_v4();
    let receipt = InboxReceipt::Board {
        task_id: task,
        sequence: 3,
    };
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.handle_daemon_event(UiEvent::InboxCapability(Some(
        daedalus_ui::state::inbox::InboxConnection {
            bridge: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            connection: Uuid::new_v4(),
        },
    )));
    w.app.open_inbox();
    let ticket = board_request(&w, id, Request::Board);
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            recent: vec![Event {
                sequence: 3,
                at_ms: 0,
                kind: EventKind::TaskFinished {
                    name: "reviewer".into(),
                    task,
                    outcome: Outcome::Completed,
                    result: String::new(),
                },
            }],
            ..Default::default()
        }),
    );
    let key = |w: &mut Workbench, key| assert!(w.app.inbox_read_key(&Key::Named(key), None, false));
    let login = |w: &mut Workbench| {
        key(w, NamedKey::F2);
        let secret = format!("dinbox.{}", Uuid::new_v4());
        w.app.commit_text(secret.clone());
        assert!(w.app.state.action_palette.query.is_empty());
        assert!(!format!("{:?}", w.app.state.action_palette).contains(&secret));
        key(w, NamedKey::Enter);
        let UiCommand::InboxRead {
            ticket,
            request: InboxRead::List { workspace_id },
            ..
        } = w.command()
        else {
            panic!()
        };
        assert_eq!(workspace_id, id);
        ticket
    };
    let reply = |w: &mut Workbench, ticket, receipts| {
        w.app.handle_daemon_event(UiEvent::InboxReads {
            workspace_id: id,
            ticket,
            result: Ok(InboxReads {
                revision: 1,
                receipts,
            }),
        })
    };
    let first = login(&mut w);
    let daedalus_ui::state::GlobalCommand::InboxRow(row) = w.app.state.action_palette.commands[0]
    else {
        panic!()
    };
    w.app.state.inbox.opening = w.app.state.inbox.target(row);
    assert!(w.app.state.inbox.opening.is_some());
    reply(&mut w, first, vec![]);
    assert!(w.app.state.inbox.opening.is_none());
    w.app.handle_ui_action(UiAction::ReadInbox);
    w.app.poll_inbox(std::time::Instant::now());
    let UiCommand::InboxRead {
        ticket,
        request: InboxRead::Mark { receipt: sent, .. },
        ..
    } = w.command()
    else {
        panic!()
    };
    assert_eq!(sent, receipt);
    key(&mut w, NamedKey::F3);
    reply(&mut w, ticket, vec![receipt]);
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    w.app.handle_ui_action(UiAction::ReadInbox);
    w.app.poll_inbox(std::time::Instant::now());
    assert!(w.idle());
    key(&mut w, NamedKey::F3);
    let UiCommand::InboxRead {
        ticket,
        request: InboxRead::List { .. },
        ..
    } = w.command()
    else {
        panic!()
    };
    reply(&mut w, ticket, vec![]);
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    key(&mut w, NamedKey::F3);
    assert!(w.app.state.action_palette.commands.is_empty());
    key(&mut w, NamedKey::F4);
    let old = login(&mut w);
    key(&mut w, NamedKey::F4);
    let current = login(&mut w);
    reply(&mut w, old, vec![receipt]);
    reply(&mut w, current, vec![]);
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    key(&mut w, NamedKey::F3);
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    assert!(w.idle());
}

#[test]
fn inbox_reads_done_uses_the_visible_revision_and_leaves_alert_preferences_alone() {
    use daedalus_proto::{
        ProgramState, ProgramStatus,
        rpc::{InboxCredential, InboxRead, InboxReads, InboxReceipt},
    };
    use uuid::Uuid;
    let mut w = Workbench::new();
    let mut ws = workspace("Build");
    let id = ws.id;
    let pane = ws.panes[2].id;
    let report = |revision| {
        Some(ProgramStatus {
            state: ProgramState::Done,
            revision,
        })
    };
    ws.panes[2].program_status = report(5);
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.ui_config.notify_done = false;
    w.app.state.agent_board.supported = false;
    w.app.handle_daemon_event(UiEvent::InboxCapability(Some(
        daedalus_ui::state::inbox::InboxConnection {
            bridge: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            connection: Uuid::new_v4(),
        },
    )));
    w.app
        .state
        .inbox
        .reads
        .sign_in(InboxCredential(format!("dinbox.{}", Uuid::new_v4())));
    w.app.open_inbox();
    let UiCommand::InboxRead {
        ticket,
        request: InboxRead::List { .. },
        ..
    } = w.command()
    else {
        panic!()
    };
    w.app.handle_daemon_event(UiEvent::InboxReads {
        workspace_id: id,
        ticket,
        result: Ok(InboxReads {
            revision: 1,
            receipts: vec![InboxReceipt::Done {
                pane_id: pane,
                revision: 5,
            }],
        }),
    });
    let unseen = |w: &Workbench| {
        w.app
            .state
            .agent_rail()
            .into_iter()
            .find(|group| group.root.target.pane == pane)
            .unwrap()
            .unseen
    };
    assert_eq!(unseen(&w), 0);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(w.idle());
    ws.panes[2].program_status = report(6);
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.refresh_command_palette();
    assert_eq!(unseen(&w), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ReadInbox);
    w.app.poll_inbox(std::time::Instant::now());
    assert!(matches!(w.command(),UiCommand::InboxRead {
        request: InboxRead::Mark { receipt: InboxReceipt::Done {pane_id,revision:6}, .. }, ..
    } if pane_id == pane));
    assert_eq!(unseen(&w), 0);
    assert!(!w.app.ui_config.notify_done);
    assert!(w.idle());
}

#[test]
fn inbox_reads_password_cancellation_never_routes_input_into_search() {
    use uuid::Uuid;
    use winit::event::Ime;
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Safe")]);
    let capability = || {
        UiEvent::InboxCapability(Some(daedalus_ui::state::inbox::InboxConnection {
            bridge: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            connection: Uuid::new_v4(),
        }))
    };
    w.app.handle_daemon_event(capability());
    w.app.open_inbox();
    let press =
        |w: &mut Workbench, key| assert!(w.app.inbox_read_key(&Key::Named(key), None, false));
    press(&mut w, NamedKey::F2);
    w.app.commit_text("draft".into());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.commit_text("delayed".into());
    w.app.handle_daemon_event(capability());
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.handle_ime(Ime::Commit("late".into()));
    assert!(w.app.state.action_palette.query.is_empty());
    assert!(w.app.state.inbox.query.is_empty());
    assert!(
        w.app
            .state
            .action_palette
            .inbox_password
            .as_ref()
            .is_some_and(|p| p.0.is_empty())
    );
    press(&mut w, NamedKey::Escape);
    for exit in [NamedKey::Escape, NamedKey::Enter] {
        press(&mut w, NamedKey::F2);
        w.app.handle_ime(Ime::Preedit("a".into(), None));
        press(&mut w, exit);
        w.app.handle_ime(Ime::Commit("b".into()));
        assert!(w.app.state.action_palette.query.is_empty());
        assert!(w.app.state.inbox.query.is_empty());
    }
    press(&mut w, NamedKey::F2);
    w.app.handle_ime(Ime::Preedit("a".into(), None));
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);
    w.app.open_inbox();
    w.app.handle_ime(Ime::Commit("b".into()));
    assert!(w.app.state.inbox.query.is_empty());
    assert!(w.idle());
}

#[test]
fn inbox_reads_slow_refresh_reaches_later_workspaces() {
    use daedalus_proto::rpc::{InboxCredential, InboxRead, InboxReads};
    use uuid::Uuid;
    let mut w = Workbench::new();
    let state = &mut w.app.state;
    state.set_workspaces(vec![workspace("A"), workspace("B"), workspace("C")]);
    let reads = &mut state.inbox.reads;
    reads.capability(Some(daedalus_ui::state::inbox::InboxConnection {
        bridge: Uuid::new_v4(),
        epoch: Uuid::new_v4(),
        connection: Uuid::new_v4(),
    }));
    reads.sign_in(InboxCredential(format!("dinbox.{}", Uuid::new_v4())));
    let mut reached = std::collections::HashSet::new();
    for _ in 0..2 {
        for command in reads.requests(&state.workspaces, true) {
            let UiCommand::InboxRead {
                ticket,
                request: InboxRead::List { workspace_id },
                ..
            } = command
            else {
                panic!()
            };
            reached.insert(workspace_id);
            reads.receive(workspace_id, ticket, Ok(InboxReads::default()));
        }
    }
    assert_eq!(reached.len(), 3);
}
