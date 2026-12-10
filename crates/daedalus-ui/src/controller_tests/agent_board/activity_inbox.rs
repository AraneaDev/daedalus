use super::*;

#[test]
fn activity_distinguishes_loading_empty_and_failed_refreshes() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Activity states");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    // The conversation loads with the board.
    let timeline = open_board(&mut w, id, Board::default());
    let has = |w: &Workbench, text: &str| {
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.label == text)
    };
    let loading = "Loading activity…";
    let empty = "The Agent Board has no recorded activity.";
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
    board_reply(&mut w, id, timeline, Ok(Board::default()));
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
    let retained = "lead → builder · Checks recorded";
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
fn inbox_restores_a_saved_selection_and_loads_a_fallback_after_removal() {
    use daedalus_proto::agent_bus::{EventPage, Participant, Reply};
    use daedalus_ui::view_preferences::WorkspaceViewPreferences;

    let mut w = Workbench::new();
    let ws = workspace("Inbox preferences");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .preferences
        .save_workspace(
            id,
            &WorkspaceViewPreferences {
                board_inbox: Some("reviewer".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let mut snapshot = Board {
        participants: [("builder", false), ("reviewer", true)]
            .into_iter()
            .map(|(name, online)| Participant {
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
            })
            .collect(),
        ..Default::default()
    };
    show_board(&mut w, id, snapshot.clone());
    let inbox = |name: &str| Request::Inbox {
        name: name.into(),
        after: 0,
    };
    let empty_inbox = |w: &mut Workbench, ticket| {
        w.app.receive_agent_detail(
            id,
            ticket,
            Reply::Inbox {
                tasks: vec![],
                messages: EventPage {
                    events: vec![],
                    cursor: 0,
                    gap: false,
                },
                unread: None,
            },
        );
    };
    let reviewer = board_request(&w, id, inbox("reviewer"));
    w.app.state.agent_board.focused = Some(Action::RefreshInbox("reviewer".into()));
    snapshot.participants.pop();
    board_reply(
        &mut w,
        id,
        reviewer,
        Err("Participant is not registered.".into()),
    );
    w.app.poll_agent_board(Instant::now());
    let refresh = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, refresh, Ok(snapshot.clone()));
    assert_eq!(
        w.app.state.agent_board.inbox_member.as_deref(),
        Some("builder")
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::RefreshInbox("builder".into()))
    );
    assert_eq!(w.app.preferences.workspace(id).board_inbox, None);
    let builder = board_request(&w, id, inbox("builder"));
    empty_inbox(&mut w, builder);
    board_reply(&mut w, id, builder, Ok(snapshot.clone()));
    // The conversation loads after the restored thread.
    load_timeline(&mut w, id, snapshot);
    assert!(
        w.idle(),
        "an unchanged roster must not trigger another read"
    );
    // Polling takes turns between the conversation and the open thread.
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    if w.app.state.agent_board.timeline_loading {
        let board = w.app.state.agent_board.snapshot.clone().unwrap();
        answer_poll(&mut w, id, board);
        w.app
            .poll_agent_board(w.app.agent_board_deadline().unwrap());
    }
    let refresh = board_request(&w, id, inbox("builder"));
    w.app.activate_agent_board(Action::RefreshActivity);
    w.app.activate_agent_board(Action::Inbox("builder".into()));
    empty_inbox(&mut w, refresh);
    board_reply(
        &mut w,
        id,
        refresh,
        Ok(Board {
            participants: vec![Participant {
                name: "builder".into(),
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
            }],
            ..Default::default()
        }),
    );
    let activity = board_request(&w, id, Request::Timeline { after: 0 });
    let snapshot = w.app.state.agent_board.snapshot.clone().unwrap();
    board_reply(&mut w, id, activity, Ok(snapshot));
    assert!(
        w.idle(),
        "reselecting the same Inbox retains the completed read"
    );
    w.app
        .activate_agent_board(Action::RefreshInbox("builder".into()));
    let refresh = board_request(&w, id, inbox("builder"));
    w.app.state.agent_board.focused = Some(Action::RefreshInbox("builder".into()));
    board_reply(&mut w, id, refresh, Ok(Board::default()));
    assert_eq!(w.app.state.agent_board.inbox_member, None);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "No participants are registered.")
    );
    assert!(w.idle());
}

#[test]
fn compact_inbox_keeps_the_thread_and_recipient_picker_reachable() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::{agent_board::layout, layout::Rect};

    let mut w = Workbench::new();
    let ws = workspace("Long Inbox roster");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: (1..=25)
                .map(|index| Participant {
                    name: format!("member-{index}"),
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
                })
                .collect(),
            ..Board::default()
        },
    );
    let member = "member-2".to_owned();
    w.app.activate_agent_board(Action::Inbox(member.clone()));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::RefreshInbox(member.clone()))
    );
    let board = layout(&w.app.state, Rect::new(0., 0., 320., 720.), 1.);
    let layout = |w: &Workbench| layout(&w.app.state, Rect::new(0., 0., 320., 720.), 1.);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::InboxPicker))
    );
    // The selected thread replaces the list of inbox openers.
    assert!(
        !board
            .items
            .iter()
            .any(|item| item.label == "Inbox participants")
    );
    w.app.activate_agent_board(Action::InboxPicker);
    let picker = layout(&w);
    assert!(
        picker
            .work_scroll
            .as_ref()
            .unwrap()
            .actions
            .contains(&Action::Inbox(member))
    );
    w.app.activate_agent_board(Action::InboxPicker);
    for label in ["Inbox for member-2", "Refresh inbox", "Loading inbox…"] {
        let item = board.items.iter().find(|item| item.label == label).unwrap();
        assert_eq!(item.rect, item.visible_rect(), "{label} is clipped");
    }
}

#[test]
fn failed_inbox_stops_loading_and_can_be_retried() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Participant, Reply};
    use daedalus_ui::agent_board::Appearance;

    let mut w = Workbench::new();
    let ws = workspace("Inbox retry");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let board = Board {
        participants: ["builder", "reviewer"]
            .into_iter()
            .map(|name| Participant {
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
            })
            .collect(),
        ..Board::default()
    };
    show_board(&mut w, id, board.clone());
    let request = Request::Inbox {
        name: "builder".into(),
        after: 0,
    };
    w.app.activate_agent_board(Action::Inbox("builder".into()));
    let ticket = board_request(&w, id, request.clone());
    let displayed = |w: &Workbench, text: &str| {
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.label == text)
    };
    assert!(displayed(&w, "Loading inbox…"));
    board_reply(&mut w, id, ticket, Err("Fixture inbox unavailable".into()));
    let error = "Could not refresh inbox. Fixture inbox unavailable";
    assert!(displayed(&w, error));
    assert!(w.app.state.agent_board.error.is_none());
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.label == error && item.appearance == Appearance::SectionStatus { failed: true }
    }));
    assert!(!displayed(&w, "Loading inbox…"));
    assert!(displayed(&w, "Refresh inbox"));
    w.app
        .activate_agent_board(Action::RefreshInbox("builder".into()));
    let ticket = board_request(&w, id, request);
    assert!(displayed(&w, "Loading inbox…"));
    w.app.activate_agent_board(Action::Inbox("reviewer".into()));
    w.app.activate_agent_board(Action::Inbox("builder".into()));
    let inbox_reply = |sequence, text: &str| Reply::Inbox {
        tasks: vec![],
        messages: EventPage {
            events: vec![Event {
                sequence,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: "builder".into(),
                    text: text.into(),
                },
                at_ms: 0,
            }],
            cursor: sequence,
            gap: false,
        },
        unread: None,
    };
    w.app
        .receive_agent_detail(id, ticket, inbox_reply(1, "The build is ready."));
    assert!(!displayed(&w, "Loading inbox…"));
    board_reply(&mut w, id, ticket, Ok(board));
    assert!(
        w.idle(),
        "reselecting the active inbox must not leave a queued read"
    );
    assert!(displayed(&w, "The build is ready."));
    assert!(displayed(&w, "1 message"));

    let request = Request::Inbox {
        name: "builder".into(),
        after: 1,
    };
    for _ in 0..2 {
        w.app
            .activate_agent_board(Action::RefreshInbox("builder".into()));
    }
    let ticket = board_request(&w, id, request.clone());
    assert!(displayed(&w, "Loading inbox…"));
    assert!(displayed(&w, "The build is ready."));
    board_reply(&mut w, id, ticket, Err("Fixture inbox unavailable".into()));
    assert!(w.idle(), "repeated refresh must not queue another read");
    assert!(displayed(&w, error));
    assert!(displayed(&w, "The build is ready."));

    w.app
        .activate_agent_board(Action::RefreshInbox("builder".into()));
    let ticket = board_request(&w, id, request);
    w.app
        .receive_agent_detail(id, ticket, inbox_reply(2, "Please review the log."));
    board_reply(&mut w, id, ticket, Err("Roster unavailable".into()));
    assert!(displayed(&w, "2 messages"));
    assert!(displayed(&w, "Please review the log."));
    assert!(!displayed(&w, error));
    assert_eq!(
        w.app.state.agent_board.error.as_deref(),
        Some("Inbox refreshed. Could not refresh board. Roster unavailable")
    );

    w.app
        .activate_agent_board(Action::RefreshInbox("builder".into()));
    let ticket = board_request(
        &w,
        id,
        Request::Inbox {
            name: "builder".into(),
            after: 2,
        },
    );
    w.app.activate_agent_board(Action::Inbox("reviewer".into()));
    w.app
        .receive_agent_detail(id, ticket, inbox_reply(3, "Unselected reply"));
    w.app.activate_agent_board(Action::Inbox("builder".into()));
    board_reply(&mut w, id, ticket, Err("Roster unavailable".into()));
    assert!(!displayed(&w, "Unselected reply"));
    assert!(displayed(&w, "Please review the log."));
    assert_eq!(
        w.app.state.agent_board.error.as_deref(),
        Some("Could not refresh board. Roster unavailable")
    );
    w.app.state.connection = daedalus_ui::state::ConnectionState::Reconnecting;
    w.app
        .activate_agent_board(Action::RefreshInbox("builder".into()));
    assert!(displayed(
        &w,
        "Could not refresh inbox. The connection is unavailable."
    ));
    assert!(!displayed(&w, "Loading inbox…"));
    assert!(displayed(&w, "Please review the log."));
    assert!(w.idle());
}

#[test]
fn board_participants_and_inbox_rejects_delayed_messages_across_threads_and_workspaces() {
    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    let scenario = &fixtures["board_participants_and_inbox"];
    let seed = &scenario["seed"];
    let expected = &scenario["expected"];
    let lead = seed["orchestrator"].as_str().unwrap();
    let builder = seed["onlineAssignee"].as_str().unwrap();
    let reviewer_name = seed["offlineAssignee"].as_str().unwrap();
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let mut ws = workspace("First board");
    let other = workspace(seed["secondWorkspace"].as_str().unwrap());
    let (id, other_id) = (ws.id, other.id);
    let mut reviewer = ws.panes[0].clone();
    reviewer.id = PaneId::new();
    let mut participants = vec![
        daedalus_proto::agent_bus::Participant {
            name: lead.into(),
            pane: ws.panes[0].id,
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
        daedalus_proto::agent_bus::Participant {
            name: builder.into(),
            pane: reviewer.id,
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
    ];
    for index in 1..=seed["rosterSize"].as_u64().unwrap() - 3 {
        let mut pane = ws.panes[0].clone();
        pane.id = PaneId::new();
        participants.push(daedalus_proto::agent_bus::Participant {
            name: format!("member-{index}"),
            pane: pane.id,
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
        });
        ws.panes.push(pane);
    }
    participants.push(daedalus_proto::agent_bus::Participant {
        name: reviewer_name.into(),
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
    });
    ws.panes.push(reviewer);
    w.app.state.set_workspaces(vec![ws, other]);
    let snapshot = Board {
        orchestrator: Some(lead.into()),
        participants,
        tasks: [
            (reviewer_name, "queuedGoal", false),
            (builder, "runningGoal", true),
        ]
        .map(|(to, goal, claimed)| Task {
            id: uuid::Uuid::new_v4(),
            from: lead.into(),
            to: to.into(),
            goal: seed[goal].as_str().unwrap().into(),
            done_when: "Check the output".into(),
            artifacts: vec![],
            claimed,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .to_vec(),
        ..Board::default()
    };
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::Request(Request::List));
    let roster = board_request(&w, id, Request::List);
    board_detail(
        &mut w,
        id,
        roster,
        Reply::Members {
            orchestrator: snapshot.orchestrator.clone(),
            participants: snapshot.participants.clone(),
        },
    );
    let visual = rendered_board(&w);
    let primary = visual
        .items
        .iter()
        .find(|item| item.label == expected["primaryOnline"].as_str().unwrap())
        .unwrap();
    // Open terminal repeats on every participant row, so it is a plain button; the header's
    // Propose task stays the one primary.
    assert_eq!(
        primary.appearance,
        daedalus_ui::agent_board::Appearance::Button
    );
    assert!(visual.items.iter().any(|item| {
        matches!(
            item.appearance,
            daedalus_ui::agent_board::Appearance::AgentCard { .. }
        ) && item
            .description
            .as_deref()
            .is_some_and(|label| label.starts_with(&format!("{builder}, ")))
    }));
    w.app.activate_agent_board(Action::Inbox(lead.into()));
    let visual = rendered_board(&w);
    assert!(visual.items.iter().any(|item| {
        item.label
            .starts_with(expected["recipientLabel"].as_str().unwrap())
    }));
    assert!(
        visual
            .items
            .iter()
            .any(|item| item.label == "Send a message")
    );
    assert!(
        visual
            .items
            .iter()
            .any(|item| item.label == format!("Inbox for {lead}"))
    );
    let wide = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1160., 880.),
        1.,
    );
    // The conversation column keeps the thread under its recipient picker at every width.
    let picker = wide
        .items
        .iter()
        .find(|item| item.action == Some(Action::InboxPicker))
        .unwrap();
    let thread = wide
        .items
        .iter()
        .find(|item| item.label == format!("Inbox for {lead}"))
        .unwrap();
    assert!(picker.rect.bottom() <= thread.rect.y);
    let first = board_request(
        &w,
        id,
        Request::Inbox {
            name: lead.into(),
            after: 0,
        },
    );
    let message = |name: &str, cursor, gap| Reply::Inbox {
        tasks: vec![],
        messages: EventPage {
            events: vec![Event {
                sequence: cursor,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: name.into(),
                    text: seed[if name == lead {
                        "firstMessage"
                    } else {
                        "selectedMessage"
                    }]
                    .as_str()
                    .unwrap()
                    .into(),
                },
                at_ms: 0,
            }],
            cursor,
            gap,
        },
        unread: None,
    };
    w.app
        .activate_agent_board(Action::Inbox(reviewer_name.into()));
    assert!(w.idle());
    board_detail(&mut w, id, first, message(lead, 15, true));
    assert!(w.app.state.agent_board.inboxes.is_empty());
    board_reply(&mut w, id, first, Ok(snapshot.clone()));
    let reviewer = board_request(
        &w,
        id,
        Request::Inbox {
            name: reviewer_name.into(),
            after: 0,
        },
    );
    board_detail(&mut w, id, reviewer, message("reviewer", 17, true));
    board_reply(&mut w, id, reviewer, Ok(snapshot));
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.inbox_member.as_deref(), Some("reviewer"));
    let inbox = &panel.inboxes["reviewer"];
    assert_eq!(inbox.cursor, 17);
    assert!(inbox.gap);
    assert!(
        matches!(&inbox.events[0].kind, EventKind::Message { to, text, .. } if to == "reviewer" && text == seed["selectedMessage"].as_str().unwrap())
    );

    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let delay = board_request(
        &w,
        id,
        Request::Inbox {
            name: reviewer_name.into(),
            after: 17,
        },
    );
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
    board_detail(&mut w, id, delay, message("reviewer", 20, false));
    board_reply(
        &mut w,
        id,
        delay,
        Err("Previous workspace is offline".into()),
    );
    assert_eq!(w.app.state.agent_board.pending, Some(second));
    assert!(w.app.state.agent_board.inboxes.is_empty());
    assert!(w.app.state.agent_board.error.is_none());
    board_reply(&mut w, other_id, second, Ok(Board::default()));
    load_timeline(&mut w, other_id, Board::default());

    w.app.state.select_workspace(id);
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let restored = board_request(&w, id, Request::Board);
    assert_eq!(
        w.app.state.agent_board.inbox_member.as_deref(),
        Some("reviewer")
    );
    assert!(w.app.state.agent_board.inboxes.is_empty());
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
    w.app.state.set_workspaces(vec![ws]);
    // The conversation loads with the board.
    let request = open_board(&mut w, id, Board::default());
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
    board_reply(&mut w, id, request, Ok(Board::default()));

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
    board_reply(&mut w, id, next, Ok(Board::default()));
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
    board_reply(&mut w, id, gap, Ok(Board::default()));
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
    let visible_activity: Vec<_> = rendered
        .items
        .iter()
        .filter_map(|item| item.label.strip_prefix("lead → builder · Activity "))
        .collect();
    assert_eq!(visible_activity, ["201", "200"]);
    w.app.activate_agent_board(Action::Toggle);
    assert!(w.app.agent_board_deadline().is_none());
    w.app.poll_agent_board(due + Duration::from_secs(10));
    assert!(w.idle());
}

#[test]
fn an_undelivered_brief_offers_copy_brief_in_activity() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Undelivered brief");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    // The conversation loads with the board.
    let timeline = open_board(&mut w, id, Board::default());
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
