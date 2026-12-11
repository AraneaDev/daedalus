use super::*;

#[test]
fn board_participant_controls_read_list_and_inbox_for_the_visible_workspace() {
    use daedalus_proto::agent_bus::{
        Event, EventKind, EventPage, PERSON, Participant, Reply, Task,
    };
    use daedalus_proto::board_copy;
    use daedalus_ui::agent_board::{ActivityType, ConversationFilter};

    let mut w = Workbench::new();
    let ws = workspace("Board with participants");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    // Wide enough beside the sidebar for the conversation column.
    let metrics = ViewportMetrics {
        size: (1800, 840).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let click = |app: &mut DaedalusApp, label: &str| {
        let board = app.layout_for(metrics).agent_board.unwrap();
        let target = board
            .items
            .iter()
            .find(|item| item.label == label && item.action.is_some())
            .unwrap_or_else(|| panic!("no control labelled {label}"))
            .rect;
        app.pointer.painted_agent_board = Some((id, board));
        app.pointer.position = (target.x + 2., target.y + 2.);
        app.click_at(metrics);
        app.handle_left_mouse_up();
    };
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard {
        ticket,
        request: Request::Board,
        ..
    } = w.command()
    else {
        panic!("opening board did not read its snapshot");
    };
    let board = Board {
        participants: vec![
            Participant {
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
            },
            Participant {
                name: "lead".into(),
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
            },
        ],
        tasks: [
            ("builder", "Review the changes"),
            ("lead", "Review the plan"),
        ]
        .into_iter()
        .map(|(to, goal)| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: to.into(),
            goal: goal.into(),
            done_when: "Review recorded".into(),
            artifacts: Vec::new(),
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect(),
        ..Default::default()
    };
    w.app.receive_agent_board(id, ticket, Ok(board.clone()));
    load_timeline(&mut w, id, board.clone());

    // An agent's Details opens its drawer, which reads the agent's inbox and terminal.
    click(&mut w.app, board_copy::DETAILS);
    assert_eq!(
        w.app.state.agent_board.agent_drawer.as_deref(),
        Some("builder")
    );
    let inbox = board_request(
        &w,
        id,
        Request::Inbox {
            name: "builder".into(),
            after: 0,
        },
    );
    assert!(matches!(
        w.command(),
        UiCommand::AgentTerminalTail { workspace_id, pane_id, .. }
            if workspace_id == id && pane_id == pane
    ));
    board_detail(
        &mut w,
        id,
        inbox,
        Reply::Inbox {
            tasks: Vec::new(),
            messages: EventPage {
                events: vec![Event {
                    sequence: 4,
                    kind: EventKind::Message {
                        from: PERSON.into(),
                        to: "builder".into(),
                        text: "Start with the tests".into(),
                    },
                    at_ms: 0,
                }],
                cursor: 4,
                gap: false,
            },
            unread: None,
        },
    );
    board_reply(&mut w, id, inbox, Ok(board.clone()));
    let shown = |w: &Workbench, label: &str| {
        w.app
            .layout_for(metrics)
            .agent_board
            .unwrap()
            .items
            .iter()
            .filter(|item| item.label == label)
            .count()
    };
    assert_eq!(
        shown(&w, "Start with the tests"),
        1,
        "the thread shows the inbox"
    );
    // Its "More actions" menu explains why the agent cannot be removed yet.
    w.app
        .activate_agent_board(Action::AgentMenu("builder".into()));
    assert_eq!(shown(&w, board_copy::REMOVE_BLOCKED_BY_TASKS), 1);
    w.app.activate_agent_board(Action::CloseDrawer);
    assert_eq!(w.app.state.agent_board.agent_drawer, None);
    assert!(w.idle(), "closing the drawer reads nothing");

    // The header's Refresh board reads the board, team included.
    click(&mut w.app, "Refresh board");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Board,
        ..
    } = w.command()
    else {
        panic!("refreshing did not read the board");
    };
    assert_eq!(workspace_id, id);
    w.app.receive_agent_board(id, ticket, Ok(board.clone()));
    // A manual refresh reloads the conversation too.
    load_timeline(&mut w, id, board.clone());

    click(&mut w.app, "Show tasks for builder");
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.work_filter.as_deref(), Some("builder"));
    assert_eq!(
        panel.focused,
        Some(Action::FilterWork(Some("builder".into())))
    );
    let items = w.app.layout_for(metrics).agent_board.unwrap().items;
    let task_visible = |goal| {
        items
            .iter()
            .any(|item| item.label == goal && matches!(item.action, Some(Action::TaskDetails(_))))
    };
    assert!(task_visible("Review the changes"));
    assert!(!task_visible("Review the plan"));
    assert!(w.idle(), "filtering the current board needs no RPC");

    // The builder's thread: the conversation narrowed to its messages both ways.
    w.app
        .activate_agent_board(Action::Conversation(ConversationFilter {
            kind: ActivityType::All,
            agent: Some("builder".into()),
        }));
    assert!(w.idle(), "narrowing the feed needs no RPC");
    click(&mut w.app, "Check for new events");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Timeline { after },
        ..
    } = w.command()
    else {
        panic!("checking for new events did not read the timeline");
    };
    assert_eq!((workspace_id, after), (id, 0));
    w.app.receive_agent_detail(
        id,
        ticket,
        Reply::Timeline {
            page: EventPage {
                events: vec![Event {
                    sequence: 12,
                    kind: EventKind::Message {
                        from: "lead".into(),
                        to: "builder".into(),
                        text: format!("Build is ready\n\n  Read the log\n{}", "W".repeat(66)),
                    },
                    at_ms: 0,
                }],
                cursor: 12,
                gap: false,
            },
        },
    );
    w.app.receive_agent_board(id, ticket, Ok(board));
    let items = w.app.layout_for(metrics).agent_board.unwrap().items;
    let refresh = items
        .iter()
        .find(|item| item.action == Some(Action::RefreshActivity))
        .unwrap();
    let position = |label: &str| items.iter().position(|item| item.label == label).unwrap();
    assert!(position("lead → builder") < position("Build is ready"));
    assert!(position("Build is ready") < position("  Read the log"));
    let message_stride =
        items[position("  Read the log")].rect.y - items[position("Build is ready")].rect.y;
    assert_eq!(
        message_stride, 36.,
        "the blank line keeps one line of space"
    );
    let wide_line = items
        .iter()
        .find(|item| item.label.starts_with("WW"))
        .unwrap();
    assert_eq!(
        wide_line.rect.y - items[position("  Read the log")].rect.y,
        18.
    );
    assert_eq!(refresh.rect.height, 29.);
    let compact = daedalus_ui::agent_board::layout(
        &w.app.state,
        // A tall phone column, so the thread at its end is on screen.
        daedalus_ui::layout::Rect::new(0., 0., 320., 3000.),
        1.,
    );
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.label == "Build is ready")
    );
    let mut fonts = glyphon::FontSystem::new();
    let mut line = glyphon::Buffer::new(&mut fonts, glyphon::Metrics::new(13., 18.));
    let attrs = glyphon::Attrs::new().family(glyphon::Family::Monospace);
    let wide_rows: Vec<_> = compact
        .items
        .iter()
        .filter(|item| item.label.starts_with("WW"))
        .map(|item| {
            line.set_text(&item.label, &attrs, glyphon::Shaping::Advanced, None);
            line.shape_until_scroll(&mut fonts, false);
            let run = line.layout_runs().next().unwrap();
            assert!(run.line_w <= item.rect.width - 18.);
            item.label.as_str()
        })
        .collect();
    assert!(wide_rows.len() > 1);
    assert_eq!(wide_rows.concat(), "W".repeat(66));
    let short = |w: &Workbench| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., 640., 540.),
            2.,
        )
    };
    // Scroll by hand: with nothing focused, nothing pulls the column back.
    w.app.state.agent_board.focused = None;
    let page = short(&w);
    let (track, thumb) = page.work_scroll.as_ref().unwrap().scrollbar.unwrap();
    assert!(
        page.items
            .iter()
            .all(|item| item.visible_rect().bottom() <= track.bottom())
    );
    let max_offset = page.work_scroll.unwrap().max_offset;
    w.app.state.agent_board.work_offset = max_offset;
    let end = short(&w);
    assert_eq!(end.work_scroll.as_ref().unwrap().offset, max_offset);
    let (end_track, end_thumb) = end.work_scroll.as_ref().unwrap().scrollbar.unwrap();
    assert_eq!(track, end_track);
    assert!(end_thumb.y > thumb.y);
    let full_view = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 640., 6000.),
        2.,
    );
    let last_line = |items: &[daedalus_ui::agent_board::Item]| {
        items
            .iter()
            .rfind(|item| item.label.starts_with("WW"))
            .map(|item| item.label.clone())
            .expect("visible message ending")
    };
    assert_eq!(last_line(&end.items), last_line(&full_view.items));
    w.app.state.agent_board.focused = Some(Action::RefreshActivity);
    assert!(
        short(&w)
            .items
            .iter()
            .any(|item| item.action == w.app.state.agent_board.focused)
    );
    w.app.state.agent_board.work_offset = 0.;
    click(&mut w.app, "Check for new events");
    assert!(matches!(
        w.command(),
        UiCommand::AgentBoard { workspace_id, request: Request::Timeline { after: 12 }, .. }
            if workspace_id == id
    ));
}

#[test]
fn manual_board_refresh_is_visible_and_joins_an_active_board_read() {
    let mut w = Workbench::new();
    let workspace = workspace("Board refresh");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    show_board(&mut w, id, Board::default());
    let more_actions = Action::Popover(Some(Popover::MoreActions));
    let short = |w: &Workbench| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., 320., 176.),
            1.,
        )
    };
    // Under 1200 px the header keeps its first two actions, here Propose task and New
    // goal, and moves the rest, Refresh board among them, into "More actions".
    let lead = w.app.state.workspaces[0].panes[0];
    let lead = daedalus_proto::agent_bus::Participant {
        name: "lead".into(),
        pane: lead,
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
    };
    let panel = &mut w.app.state.agent_board;
    panel.snapshot = Some(Board {
        orchestrator: Some("lead".into()),
        participants: vec![lead.clone()],
        ..Board::default()
    });
    panel.plans_supported = true;
    panel.plans.board = Some(daedalus_proto::agent_plan::Board {
        participants: vec![lead],
        ..Default::default()
    });
    let narrow = short(&w);
    assert!(
        narrow
            .items
            .iter()
            .any(|item| item.action == Some(more_actions.clone()))
    );
    assert!(
        !narrow
            .items
            .iter()
            .any(|item| item.action == Some(Action::CheckBoard))
    );
    w.app.activate_agent_board(more_actions.clone());
    // The menu opens on its first item, Start a team.
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Team(daedalus_ui::agent_board::TeamAction::Open(
            daedalus_ui::agent_board::DraftMode::Team
        )))
    );
    let menu = short(&w);
    let popover = menu.popover.expect("the menu is drawn");
    let refresh = menu
        .items
        .iter()
        .find(|item| item.action == Some(Action::CheckBoard))
        .expect("the menu holds Refresh board");
    assert_eq!(refresh.label, "Refresh board");
    assert_eq!(refresh.appearance, Appearance::Menu);
    assert!(popover.contains(refresh.rect.x + 0.5, refresh.rect.y + 0.5));
    w.app.activate_agent_board(more_actions.clone());
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.focused, Some(more_actions));
    let panel = &mut w.app.state.agent_board;
    panel.snapshot = Some(Board::default());
    panel.plans_supported = false;
    panel.plans.board = None;
    let wide = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1280., 600.),
        1.,
    );
    let title = wide
        .items
        .iter()
        .find(|item| item.label == "Agent Board")
        .unwrap();
    let refresh = wide
        .items
        .iter()
        .find(|item| item.action == Some(Action::CheckBoard))
        .unwrap();
    assert_eq!(refresh.rect.width, 36.);
    assert_eq!(refresh.rect.y, title.rect.y);
    // Re-pinned to the spec's header order: Refresh board sits just before Back to terminals.
    let back = wide
        .items
        .iter()
        .find(|item| item.action == Some(Action::Toggle))
        .unwrap();
    assert!(refresh.rect.right() <= back.rect.x && back.rect.x - refresh.rect.right() <= 8.);
    assert!(refresh.rect.x >= title.rect.right());
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    // The poll reads the conversation; a refresh waits for it, then reads the board once.
    let read = poll_read(&mut w, id);
    w.app.focus_agent_board(Action::CheckBoard);
    w.app.activate_agent_board(Action::CheckBoard);
    w.app.activate_agent_board(Action::CheckBoard);
    assert!(w.app.state.agent_board.refresh_queued);
    assert!(w.idle());
    board_reply(&mut w, id, read, Ok(Board::default()));
    let check = board_request(&w, id, Request::Board);
    w.app.activate_agent_board(Action::CheckBoard);
    assert!(w.app.state.agent_board.checking);
    assert!(w.idle());
    board_reply(&mut w, id, check, Ok(Board::default()));
    answer_poll(&mut w, id, Board::default());
    assert!(!w.app.state.agent_board.checking);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("Board refreshed.")
    );
}

#[test]
fn board_refresh_feedback_updates_one_live_region_without_moving_focus() {
    let mut w = Workbench::new();
    let workspace = workspace("Board refresh announcements");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    show_board(&mut w, id, Board::default());
    w.app.focus_agent_board(Action::CheckBoard);
    let status = |w: &Workbench, text, role, live| {
        // Wide enough that Refresh board stays in the header rather than its menu.
        let layout = w.app.layout_for(ViewportMetrics {
            size: (1600, 660).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        });
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            1600.,
            660.,
            1.,
            &mut Default::default(),
            None,
            Some(&layout),
        );
        let mut messages = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.label().is_some_and(|label| label.contains(text)));
        let (id, message) = messages.next().expect("board feedback is exposed");
        assert!(messages.next().is_none());
        assert_eq!(message.role(), role);
        assert_eq!(message.live(), Some(live));
        assert_eq!(
            tree.nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1
                .label(),
            Some("Refresh board")
        );
        *id
    };
    w.app.activate_agent_board(Action::CheckBoard);
    let read = board_request(&w, id, Request::Board);
    let feedback = status(
        &w,
        "Refreshing board…",
        accesskit::Role::Status,
        accesskit::Live::Polite,
    );
    board_reply(&mut w, id, read, Err("Board unavailable".into()));
    assert_eq!(
        status(
            &w,
            "Could not refresh board. Board unavailable",
            accesskit::Role::Alert,
            accesskit::Live::Assertive
        ),
        feedback
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let read = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, read, Ok(Board::default()));
    assert_eq!(
        status(
            &w,
            "Board refreshed.",
            accesskit::Role::Status,
            accesskit::Live::Polite
        ),
        feedback
    );
    w.app.state.agent_board.notice = Some(("Lead command copied.".into(), false));
    assert_eq!(
        status(
            &w,
            "Lead command copied.",
            accesskit::Role::Status,
            accesskit::Live::Polite
        ),
        feedback
    );
    w.app.state.agent_board.error =
        Some("Read failed.\nTry again.\nKeep the draft.\nCheck the connection.".into());
    let short = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 320., 240.),
        1.,
    );
    assert!(short.work_scroll.unwrap().viewport.height > 0.);
}

#[test]
fn desktop_roster_refresh_works_without_a_board_snapshot() {
    use daedalus_proto::agent_bus::{Participant, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Unavailable board");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let read = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, read, Err("Board unavailable".into()));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "Team")
    );
    // The header's Refresh board reads the board and, with none yet, lists the agents.
    let refresh = Action::CheckBoard;
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&refresh))
    );
    w.app.focus_agent_board(refresh.clone());
    w.app.activate_agent_board(refresh.clone());
    let read = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, read, Err("Board unavailable".into()));
    let roster = board_request(&w, id, Request::List);
    w.app.activate_agent_board(refresh.clone());
    assert!(w.idle());
    board_reply(&mut w, id, roster, Err("Roster unavailable".into()));
    let shown = |w: &Workbench, label| {
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.label == label)
    };
    assert!(shown(&w, "Could not refresh the team. Roster unavailable"));
    w.app.activate_agent_board(refresh.clone());
    let read = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, read, Err("Board unavailable".into()));
    let retry = board_request(&w, id, Request::List);
    board_detail(
        &mut w,
        id,
        retry,
        Reply::Members {
            orchestrator: Some("lead".into()),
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
        },
    );
    let board = &w.app.state.agent_board;
    assert!(board.pending.is_none());
    assert!(board.snapshot.is_none());
    assert_eq!(board.focused, Some(refresh));
    assert!(shown(&w, daedalus_proto::board_copy::TEAM_REFRESHED));
    // The board read that Refresh board retried failed again; its error stays.
    assert!(shown(&w, "Could not refresh board. Board unavailable"));
    // The roster's orchestrator leads, as Lead.
    assert!(shown(&w, "lead"));
    assert!(shown(&w, "Lead"));
    // Without a board there is no policy to show.
    assert!(!shown(&w, "Approval required"));
    assert!(!shown(&w, daedalus_proto::board_copy::DETAILS));
    assert!(w.idle(), "the roster read must not start another fetch");
    w.app.activate_agent_board(Action::CheckBoard);
    let restored = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, restored, Ok(Board::default()));
    // The roster read queued behind it still runs.
    let roster = board_request(&w, id, Request::List);
    board_detail(
        &mut w,
        id,
        roster,
        Reply::Members {
            orchestrator: None,
            participants: Vec::new(),
        },
    );
    assert!(shown(&w, "Approval required"));
    assert!(!shown(&w, "Could not refresh board. Board unavailable"));
}

#[test]
fn card_buttons_wrap_without_stretching_or_squeezing() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{Appearance, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Participant actions");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![Participant {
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
            ..Default::default()
        },
    );
    // A card keeps two buttons: its terminal and its drawer. The rest moved into the
    // drawer's "More actions".
    let routine = [
        Action::Focus(pane),
        Action::OpenDrawer(Drawer::Agent("builder".into())),
    ];
    let mut sizes = Vec::new();
    for width in [320., 1440.] {
        let board = layout(&w.app.state, Rect::new(0., 0., width, 760.), 1.);
        let button = |action: &Action| {
            board
                .items
                .iter()
                .find(|item| item.action.as_ref() == Some(action))
                .unwrap()
        };
        let card = board
            .items
            .iter()
            .find(|item| matches!(item.appearance, Appearance::AgentCard { .. }))
            .unwrap();
        let open = button(&routine[0]);
        let details = button(&routine[1]);
        // The routine actions share the first row.
        assert_eq!(details.rect.y, open.rect.y);
        assert!(details.rect.x > open.rect.right());
        // Open terminal leads at the card's inner edge.
        assert_eq!(open.rect.x, card.rect.x + 8.);
        assert!(details.rect.bottom() <= card.rect.bottom());
        for action in [
            Action::Lead("builder".into()),
            Action::SetNudges {
                name: "builder".into(),
                enabled: false,
            },
            Action::ConfirmLeave(Some("builder".into())),
        ] {
            assert!(
                !board
                    .items
                    .iter()
                    .any(|item| item.action == Some(action.clone())),
                "{action:?} belongs in the drawer"
            );
        }
        // Buttons are sized to their labels at any width, neither stretched nor squeezed.
        let widths: Vec<f32> = [open, details].iter().map(|item| item.rect.width).collect();
        for (item, width) in [open, details].iter().zip(&widths) {
            assert!(
                (60.0..200.).contains(width),
                "{} width: {width}",
                item.label
            );
        }
        sizes.push(widths);
    }
    assert_eq!(sizes[0], sizes[1]);
}

#[test]
fn narrow_cards_leave_room_for_the_name_and_state() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Appearance;

    let mut w = Workbench::new();
    let ws = workspace("Narrow roster");
    let id = ws.id;
    let pane = ws.panes[0].id;
    let name = "reviewer-with-a-long-name-for-the-release-coordination-team";
    w.app.state.set_workspaces(vec![ws]);
    let member = |name: &str, pane, online| Participant {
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
    };
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                member("lead", pane, true),
                member(name, daedalus_proto::PaneId::new(), false),
            ],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    let layout = w.app.layout_for(ViewportMetrics {
        size: (320, 640).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let items = &layout.agent_board.as_ref().unwrap().items;
    let find = |label: &str, section: bool| {
        items
            .iter()
            .find(|item| item.label == label && (item.appearance == Appearance::Section) == section)
            .unwrap()
    };
    let lead = find("lead", true);
    let reviewer = find(name, true);
    assert!(
        reviewer.rect.height > lead.rect.height,
        "long names need another line"
    );
    // The state pill keeps its place beside the wrapped name.
    let offline = items
        .iter()
        .find(|item| item.label == "Offline" && matches!(item.appearance, Appearance::StatePill(_)))
        .unwrap();
    assert!(offline.rect.x >= reviewer.rect.right());
    assert!(offline.rect.right() <= 320.);
    let reconnect = items
        .iter()
        .find(|item| {
            item.action
                == Some(Action::Edit(
                    daedalus_ui::agent_board::EditorKind::Reconnect(name.into()),
                ))
        })
        .unwrap();
    assert!(reviewer.rect.bottom() <= reconnect.rect.y);
}

#[test]
fn active_goal_blocks_participant_removal_even_without_standalone_assignments() {
    use daedalus_proto::{
        agent_bus::Participant,
        agent_plan::{self, PlanStatus, TaskStatus},
    };

    let mut w = Workbench::new();
    let ws = workspace("Goal roster");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let roster = Board {
        participants: vec![Participant {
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
    show_board(&mut w, id, roster.clone());
    let panel = &mut w.app.state.agent_board;
    panel.plans.board = Some(agent_plan::Board {
        active: Some(managed_plan(
            PlanStatus::AwaitingApproval,
            TaskStatus::WaitingOnPrerequisites,
        )),
        ..Default::default()
    });

    let leave = Action::Request(Request::Leave {
        name: "builder".into(),
    });
    // Removal lives in the agent drawer's "More actions".
    open_agent_drawer(&mut w, id, "builder", roster);
    w.app
        .activate_agent_board(Action::AgentMenu("builder".into()));
    let items = rendered_board(&w).items;
    assert!(
        !items
            .iter()
            .any(|item| item.action.as_ref() == Some(&leave))
    );
    let blocker = daedalus_proto::board_copy::REMOVE_BLOCKED_BY_GOAL;
    assert!(items.iter().any(|item| item.label == blocker));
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
    let (_, remove) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Remove from board"))
        .expect("the blocked removal stays in the menu");
    assert_eq!(remove.role(), accesskit::Role::MenuItem);
    assert!(remove.is_disabled());
    assert!(!remove.supports_action(accesskit::Action::Click));
    assert!(!remove.supports_action(accesskit::Action::Focus));
    assert_eq!(remove.description(), Some(blocker));
    w.app.activate_agent_board(leave.clone());
    assert!(
        w.idle(),
        "a previously available removal must stay local when blocked"
    );
    // Focus goes back to the menu the removal sits in.
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::AgentMenu("builder".into()))
    );
    w.app.state.agent_board.plans.board.as_mut().unwrap().active = None;
    w.app
        .activate_agent_board(Action::AgentMenu("builder".into()));
    let ask = Action::ConfirmLeave(Some("builder".into()));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&ask))
    );
}

#[test]
fn removing_a_participant_asks_first_and_keeping_restores_focus() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Appearance;

    let mut w = Workbench::new();
    let ws = workspace("Confirm removal");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let roster = Board {
        participants: vec![Participant {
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
    show_board(&mut w, id, roster.clone());
    let ask = Action::ConfirmLeave(Some("builder".into()));
    let keep = Action::ConfirmLeave(None);
    let leave = Action::Request(Request::Leave {
        name: "builder".into(),
    });
    let find = |w: &Workbench, action: &Action| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.action.as_ref() == Some(action))
    };
    // Remove from board sits in the agent drawer's "More actions".
    let menu = Action::AgentMenu("builder".into());
    assert!(find(&w, &ask).is_none(), "the card has no removal");
    open_agent_drawer(&mut w, id, "builder", roster);
    w.app.activate_agent_board(menu.clone());
    let remove = find(&w, &ask).unwrap();
    assert_eq!(remove.label, "Remove from board");
    assert_eq!(remove.appearance, Appearance::Danger);
    assert!(find(&w, &leave).is_none());

    w.app.activate_agent_board(ask.clone());
    assert!(w.idle(), "the first click only asks");
    assert!(rendered_board(&w).items.iter().any(|item| item.label
        == "Remove builder from the board? It stops receiving tasks until it registers again."));
    let confirm = find(&w, &leave).unwrap();
    assert_eq!(confirm.label, "Remove builder");
    assert_eq!(confirm.appearance, Appearance::Danger);
    assert!(find(&w, &ask).is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(keep.clone()));
    // Escape keeps the agent, like Keep.
    assert_eq!(w.app.state.agent_board.escape_action(false), keep.clone());

    w.app.activate_agent_board(keep);
    assert!(w.idle());
    assert!(find(&w, &leave).is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(menu));

    w.app.activate_agent_board(ask.clone());
    w.app.activate_agent_board(Action::FilterWork(None));
    assert!(
        find(&w, &leave).is_none(),
        "acting in another region drops the question"
    );

    w.app.activate_agent_board(ask);
    w.app.activate_agent_board(leave);
    let ticket = board_request(
        &w,
        id,
        Request::Leave {
            name: "builder".into(),
        },
    );
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    // The removal is confirmed in the board's feedback row.
    assert_eq!(
        w.app.state.agent_board.notice,
        Some(("builder removed from the board.".into(), false))
    );
}

#[test]
fn board_refreshed_gives_its_row_back_but_other_notices_stay() {
    use daedalus_ui::agent_board::ROUTINE_NOTICE_TTL;

    let mut w = Workbench::new();
    let ws = workspace("Fading notice");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    let now = Instant::now();
    w.app.state.agent_board.notice = Some(("Board refreshed.".into(), false));
    w.app.state.agent_board.notice_expires = Some(now + ROUTINE_NOTICE_TTL);
    w.app.poll_agent_board(now);
    assert!(w.app.state.agent_board.notice.is_some(), "still fresh");
    w.app.poll_agent_board(now + ROUTINE_NOTICE_TTL);
    assert_eq!(w.app.state.agent_board.notice, None);

    w.app.state.agent_board.notice = Some(("Task approved.".into(), false));
    w.app.state.agent_board.notice_expires = Some(now);
    w.app.poll_agent_board(now + ROUTINE_NOTICE_TTL);
    assert_eq!(
        w.app.state.agent_board.notice,
        Some(("Task approved.".into(), false)),
        "a newer notice outlives the old expiry"
    );
}

#[test]
fn participant_removal_returns_focus_to_the_team_region_after_live_updates() {
    use daedalus_proto::{
        actions_v2::ActionRequest,
        agent_bus::{Participant, Task},
        agent_plan::{self, PlanStatus, TaskStatus},
    };

    for change in ["assignment", "goal", "participant left"] {
        let mut w = Workbench::new();
        let ws = workspace("Changing participant roster");
        let id = ws.id;
        let pane = ws.panes[0].id;
        w.app.state.set_workspaces(vec![ws]);
        let mut roster = Board {
            participants: vec![Participant {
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
            ..Default::default()
        };
        show_board(&mut w, id, roster.clone());
        let remove = Action::ConfirmLeave(Some("builder".into()));
        open_agent_drawer(&mut w, id, "builder", roster.clone());
        w.app
            .activate_agent_board(Action::AgentMenu("builder".into()));
        w.app.focus_agent_board(remove.clone());
        assert!(
            rendered_board(&w)
                .items
                .iter()
                .any(|item| item.action.as_ref() == Some(&remove))
        );

        if change == "goal" {
            w.app.state.agent_board.plans_supported = true;
            w.app.poll_agent_board(Instant::now());
            let UiCommand::AgentPlan {
                ticket,
                request: ActionRequest::AgentPlanGet { .. },
                ..
            } = w.command()
            else {
                panic!("expected a goal refresh");
            };
            w.app.handle_daemon_event(UiEvent::AgentPlan {
                workspace_id: id,
                ticket,
                result: Box::new(Ok(agent_plan::Board {
                    active: Some(managed_plan(
                        PlanStatus::AwaitingApproval,
                        TaskStatus::WaitingOnPrerequisites,
                    )),
                    ..Default::default()
                })),
            });
        } else {
            if change == "assignment" {
                roster.proposals.push(Task {
                    id: uuid::Uuid::new_v4(),
                    from: "lead".into(),
                    to: "builder".into(),
                    goal: "Review the changes".into(),
                    done_when: "Review recorded".into(),
                    artifacts: Vec::new(),
                    claimed: false,
                    claimed_at_ms: None,
                    created_at_ms: 0,
                });
            } else {
                roster.participants.clear();
            }
            w.app.state.agent_board.refresh_at = Some(Instant::now());
            w.app.poll_agent_board(Instant::now());
            let ticket = poll_read(&mut w, id);
            board_reply(&mut w, id, ticket, Ok(roster));
        }
        // Focus stays in the drawer while its agent remains, on the menu the removal sat
        // in; when the agent left, the drawer closes and focus returns to the board.
        let panel = &w.app.state.agent_board;
        if change == "participant left" {
            assert_eq!(panel.agent_drawer, None);
            assert_eq!(panel.focused, Some(panel.region_focus()), "{change}");
        } else {
            assert_eq!(
                panel.focused,
                Some(Action::AgentMenu("builder".into())),
                "{change}"
            );
        }
        assert!(
            !rendered_board(&w)
                .items
                .iter()
                .any(|item| item.action.as_ref() == Some(&remove))
        );
    }
}

#[test]
fn compact_agent_board_keeps_the_goal_line_and_policy_chip_readable() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::{agent_board::layout, layout::Rect};

    let mut w = Workbench::new();
    let ws = workspace("Compact board");
    let id = ws.id;
    let pane = ws.panes[0].id;
    let name = "release-coordination-lead";
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![Participant {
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
            }],
            orchestrator: Some(name.into()),
            ..Default::default()
        },
    );
    let board = layout(&w.app.state, Rect::new(0., 0., 480., 1140.), 1.5);
    let approval = board
        .items
        .iter()
        .find(|item| item.label == "Approval required")
        .unwrap();
    // On a narrow board the header's later actions wait in "More actions".
    let refresh = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Popover(Some(Popover::MoreActions))))
        .unwrap();
    let team = board
        .items
        .iter()
        .find(|item| item.label.starts_with("Agents · "))
        .unwrap();
    assert!(
        approval.rect.width / 1.5 >= 120.,
        "the policy keeps its label"
    );
    assert!(approval.rect.right() <= board.bounds.right());
    assert!(refresh.rect.bottom() <= approval.rect.y);
    assert!(approval.rect.bottom() <= team.rect.y);
    // The orchestrator's card keeps its full name.
    assert!(
        board.items.iter().any(|item| item.label.contains(name)),
        "{:?}",
        board
            .items
            .iter()
            .map(|item| &item.label)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_desktop_header_keeps_its_actions_on_one_row() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::{
        agent_board::{Drawer, EditorKind, GoalView, PlanAction, layout},
        layout::Rect,
    };

    let mut w = Workbench::new();
    let ws = workspace("Desktop header");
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
            ..Default::default()
        },
    );
    w.app.state.agent_board.plans_supported = true;
    w.app.state.agent_board.plans.board = Some(daedalus_proto::agent_plan::Board {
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
        ..Default::default()
    });
    for width in [1000., 1400., 2560.] {
        let board = layout(&w.app.state, Rect::new(0., 0., width, 900.), 1.);
        let rect = |action: Action| {
            board
                .items
                .iter()
                .find(|item| item.action.as_ref() == Some(&action))
                .unwrap_or_else(|| panic!("{action:?} missing at {width}"))
                .rect
        };
        let goal = rect(Action::OpenDrawer(Drawer::Goal(GoalView::History)));
        let policy = rect(Action::Popover(Some(
            daedalus_ui::agent_board::Popover::Policy,
        )));
        let propose = rect(Action::Edit(EditorKind::Dispatch));
        let new_goal = rect(Action::Plan(PlanAction::NewGoal));
        for control in [policy, propose, new_goal] {
            assert_eq!(control.y, goal.y, "one action row at {width}");
        }
        assert!(goal.right() <= policy.x);
        assert!(policy.right() <= propose.x);
        assert!(propose.right() <= new_goal.x);
        assert!(new_goal.right() <= board.bounds.right());
        // From 1200 px the header shows Refresh board and Back to terminals; under it,
        // "More actions" holds them.
        if width < 1200. {
            assert!(rect(Action::Popover(Some(Popover::MoreActions))).bottom() <= goal.y);
            assert!(
                !board
                    .items
                    .iter()
                    .any(|item| item.action == Some(Action::Toggle))
            );
        } else {
            assert!(rect(Action::CheckBoard).bottom() <= goal.y);
            assert!(rect(Action::Toggle).bottom() <= goal.y);
        }
    }
}

/// Whether an agent's card carries a pill with this label.
fn has_pill(w: &Workbench, label: &str) -> bool {
    rendered_board(w).items.into_iter().any(|item| {
        item.label == label && item.appearance == daedalus_ui::agent_board::Appearance::Pill
    })
}

#[test]
fn the_nudge_switch_sends_set_nudges_and_shows_nudges_off() {
    use daedalus_proto::agent_bus::Participant;

    let mut w = Workbench::new();
    let ws = workspace("Nudge switch");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let board = |nudges| Board {
        participants: vec![Participant {
            name: "builder".into(),
            pane,
            online: true,
            client: None,
            model: None,
            nudges,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }],
        ..Board::default()
    };
    show_board(&mut w, id, board(true));
    let find = |w: &Workbench, label: &str| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.label == label)
    };
    assert!(!has_pill(&w, "Nudges off"));
    // The nudge switch sits in the agent drawer's "More actions".
    let menu = Action::AgentMenu("builder".into());
    open_agent_drawer(&mut w, id, "builder", board(true));
    assert!(find(&w, "Pause nudges").is_none(), "the menu starts closed");
    w.app.activate_agent_board(menu.clone());
    assert!(find(&w, "Resume nudges").is_none());
    let pause = find(&w, "Pause nudges").unwrap().action.unwrap();
    assert_eq!(
        pause,
        Action::SetNudges {
            name: "builder".into(),
            enabled: false
        }
    );
    w.app.activate_agent_board(pause);
    let ticket = board_request(
        &w,
        id,
        Request::SetNudges {
            name: "builder".into(),
            enabled: false,
        },
    );
    // The choice closes the menu and returns focus to its button.
    assert_eq!(w.app.state.agent_board.more_actions_open, None);
    assert_eq!(w.app.state.agent_board.focused, Some(menu.clone()));
    board_reply(&mut w, id, ticket, Ok(board(false)));
    assert!(has_pill(&w, "Nudges off"));
    w.app.activate_agent_board(menu);
    assert!(find(&w, "Pause nudges").is_none());
    let resume = find(&w, "Resume nudges").unwrap().action.unwrap();
    assert_eq!(
        resume,
        Action::SetNudges {
            name: "builder".into(),
            enabled: true
        }
    );
}

#[test]
fn joining_from_the_board_asks_the_daemon_to_deliver_the_brief() {
    use daedalus_ui::agent_board::EditorKind;

    let mut w = Workbench::new();
    let ws = workspace("Join brief");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    w.app.commit_text("reviewer".into());
    w.app.activate_agent_board(Action::Submit);
    board_request(
        &w,
        id,
        Request::Join {
            name: "reviewer".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: true,
        },
    );
}
