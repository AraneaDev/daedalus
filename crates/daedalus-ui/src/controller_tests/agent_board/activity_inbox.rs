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
