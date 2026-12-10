use super::*;

#[test]
fn board_participant_controls_read_list_and_inbox_for_the_visible_workspace() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Participant, Reply, Task};

    let mut w = Workbench::new();
    let ws = workspace("Board with participants");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    let metrics = ViewportMetrics {
        size: (1450, 840).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let click = |app: &mut DaedalusApp, label: &str| {
        let board = app.layout_for(metrics).agent_board.unwrap();
        let target = board
            .items
            .iter()
            .find(|item| item.label == label && item.action.is_some())
            .unwrap()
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

    click(&mut w.app, "Participants");
    let narrow = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 480., 1140.),
        1.5,
    );
    let reason = "Finish or cancel this participant’s assignments before removing them.";
    assert_eq!(
        narrow
            .items
            .iter()
            .filter(|item| item.label == reason)
            .count(),
        2
    );

    click(&mut w.app, "Refresh participants");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::List,
        ..
    } = w.command()
    else {
        panic!("refreshing participants did not list the board");
    };
    assert_eq!(workspace_id, id);
    w.app.receive_agent_detail(
        id,
        ticket,
        Reply::Members {
            orchestrator: board.orchestrator.clone(),
            participants: board.participants.clone(),
        },
    );

    click(&mut w.app, "Tasks · 1");
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.tab, daedalus_ui::agent_board::Tab::Tasks);
    assert_eq!(panel.filter.as_deref(), Some("builder"));
    assert_eq!(panel.focused, Some(Action::TaskFilter));
    let items = w.app.layout_for(metrics).agent_board.unwrap().items;
    let task_visible = |goal| {
        items
            .iter()
            .any(|item| item.label == goal && matches!(item.action, Some(Action::TaskDetails(_))))
    };
    assert!(task_visible("Review the changes"));
    assert!(!task_visible("Review the plan"));
    assert!(w.idle(), "filtering the current board needs no RPC");

    click(&mut w.app, "Inbox");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Inbox { name, after },
        ..
    } = w.command()
    else {
        panic!("opening the Inbox tab did not request the first participant’s messages");
    };
    assert_eq!((workspace_id, name.as_str(), after), (id, "builder", 0));
    w.app.receive_agent_detail(
        id,
        ticket,
        Reply::Inbox {
            tasks: vec![Task {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                to: "builder".into(),
                goal: "Review the build".into(),
                done_when: "Build reviewed".into(),
                artifacts: Vec::new(),
                claimed: true,
                claimed_at_ms: None,
                created_at_ms: 0,
            }],
            messages: EventPage {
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
                gap: true,
            },
            unread: None,
        },
    );
    w.app.receive_agent_board(id, ticket, Ok(board));
    let items = w.app.layout_for(metrics).agent_board.unwrap().items;
    let refresh = items
        .iter()
        .find(|item| item.label == "Refresh inbox")
        .unwrap();
    assert_eq!(refresh.rect.width, 128.);
    let position = |label: &str| items.iter().position(|item| item.label == label).unwrap();
    assert!(position("In progress · Review the build") < position("lead → builder"));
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
        .find(|item| item.label.starts_with('W'))
        .unwrap();
    assert_eq!(
        wide_line.rect.y - items[position("  Read the log")].rect.y,
        18.
    );
    assert_eq!(refresh.rect.height, 29.);
    let compact = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 320., 780.),
        1.,
    );
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.label == "In progress · Review the build")
    );
    let mut fonts = glyphon::FontSystem::new();
    let mut line = glyphon::Buffer::new(&mut fonts, glyphon::Metrics::new(13., 18.));
    let attrs = glyphon::Attrs::new().family(glyphon::Family::Monospace);
    let wide_rows: Vec<_> = compact
        .items
        .iter()
        .filter(|item| item.label.starts_with('W'))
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
    let page = short(&w);
    let (track, thumb) = page.list_scroll.as_ref().unwrap().scrollbar.unwrap();
    assert!(
        page.items
            .iter()
            .all(|item| item.visible_rect().bottom() <= track.bottom())
    );
    let max_offset = page.list_scroll.unwrap().max_offset;
    w.app.state.agent_board.list_offset = max_offset;
    let end = short(&w);
    assert_eq!(end.list_scroll.as_ref().unwrap().offset, max_offset);
    let (end_track, end_thumb) = end.list_scroll.as_ref().unwrap().scrollbar.unwrap();
    assert_eq!(track, end_track);
    assert!(end_thumb.y > thumb.y);
    let full_view = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 640., 1560.),
        2.,
    );
    let last_line = |items: &[daedalus_ui::agent_board::Item]| {
        items
            .iter()
            .rfind(|item| item.label.starts_with('W'))
            .map(|item| item.label.clone())
            .expect("visible message ending")
    };
    assert_eq!(last_line(&end.items), last_line(&full_view.items));
    w.app.state.agent_board.focused = Some(Action::RefreshInbox("builder".into()));
    assert!(
        short(&w)
            .items
            .iter()
            .any(|item| item.action == w.app.state.agent_board.focused)
    );
    w.app.state.agent_board.list_offset = 0.;
    click(&mut w.app, "Refresh inbox");
    assert!(matches!(
        w.command(),
        UiCommand::AgentBoard { workspace_id, request: Request::Inbox { name, after: 12 }, .. }
            if workspace_id == id && name == "builder"
    ));
}

#[test]
fn manual_board_refresh_is_visible_and_joins_an_active_board_read() {
    let mut w = Workbench::new();
    let workspace = workspace("Board refresh");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    show_board(&mut w, id, Board::default());
    let short = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 320., 176.),
        1.,
    );
    assert!(
        short
            .items
            .iter()
            .any(|item| item.action == Some(Action::CheckBoard))
    );
    let wide = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 960., 600.),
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
    assert!(refresh.rect.x >= title.rect.right() && refresh.rect.x - title.rect.x <= 150.);
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let read = board_request(&w, id, Request::Board);
    w.app.focus_agent_board(Action::CheckBoard);
    w.app.activate_agent_board(Action::CheckBoard);
    w.app.activate_agent_board(Action::CheckBoard);
    assert!(w.app.state.agent_board.checking);
    assert!(w.idle());
    board_reply(&mut w, id, read, Ok(Board::default()));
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
        let layout = w.app.layout_for(ViewportMetrics {
            size: (1000, 660).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        });
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            1000.,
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
    assert!(short.list_scroll.unwrap().viewport.height > 0.);
}

#[test]
fn desktop_roster_refresh_works_without_a_board_snapshot() {
    use daedalus_proto::agent_bus::{Participant, Reply};
    use daedalus_ui::agent_board::Tab;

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
            .any(|item| item.action == Some(Action::Tab(Tab::Participants)))
    );
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    let refresh = Action::Request(Request::List);
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&refresh))
    );
    w.app.focus_agent_board(refresh.clone());
    w.app.activate_agent_board(refresh.clone());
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
    assert!(shown(
        &w,
        "Could not refresh participants. Roster unavailable"
    ));
    w.app.activate_agent_board(refresh.clone());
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
    assert!(shown(&w, "Participants refreshed."));
    assert!(shown(&w, "Board unavailable"));
    assert!(shown(&w, "lead · Orchestrator · Online"));
    assert!(!shown(&w, "Direct dispatch"));
    assert!(!shown(&w, "Open inbox"));
    assert!(w.idle(), "the roster read must not start another fetch");
    w.app.activate_agent_board(Action::CheckBoard);
    let restored = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, restored, Ok(Board::default()));
    assert!(shown(&w, "Direct dispatch"));
    assert!(!shown(&w, "Board unavailable"));
}

#[test]
fn participant_actions_wrap_without_stretching_or_squeezing_buttons() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{Tab, layout};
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
    w.app.state.agent_board.tab = Tab::Participants;
    let narrow = layout(&w.app.state, Rect::new(0., 0., 480., 1140.), 1.5);
    let tab_rects = [Tab::Tasks, Tab::Participants, Tab::Inbox, Tab::Activity].map(|tab| {
        narrow
            .items
            .iter()
            .find(|item| item.action == Some(Action::Tab(tab)))
            .unwrap()
            .rect
    });
    let participants = tab_rects[1];
    assert!(
        participants.width / 1.5 >= 86.,
        "Participants width: {}",
        participants.width / 1.5
    );
    assert!(tab_rects.iter().all(|rect| rect.y == participants.y));
    assert!(tab_rects.windows(2).all(|pair| pair[0].right() < pair[1].x));
    let actions = [
        Action::Focus(pane),
        Action::ParticipantTasks("builder".into()),
        Action::Inbox("builder".into()),
        Action::Lead("builder".into()),
        Action::SetNudges {
            name: "builder".into(),
            enabled: false,
        },
        // Remove asks before it sends Leave.
        Action::ConfirmLeave(Some("builder".into())),
    ];
    // Buttons are sized to their labels (gap included) and pack into as few rows as fit.
    let widths = [152., 112., 136., 168., 160., 112.];
    for (width, rows) in [(320., vec![2, 1, 1, 2]), (1120., vec![6])] {
        let board = layout(&w.app.state, Rect::new(0., 0., width, 760.), 1.);
        let button = |action| {
            board
                .items
                .iter()
                .find(|item| item.action.as_ref() == Some(&action))
                .unwrap()
        };
        let policy = button(Action::Mode(ApprovalMode::RequireApproval));
        assert_eq!(policy.rect.width, 136.);
        let refresh = button(Action::Request(Request::List));
        assert_eq!(refresh.rect.width, if width <= 630. { 44. } else { 36. });
        assert_eq!(refresh.rect.height, 29.);
        assert!(refresh.refresh_icon_only(1.));
        let controls = board
            .items
            .iter()
            .filter(|item| {
                item.action
                    .as_ref()
                    .is_some_and(|action| actions.contains(action))
            })
            .collect::<Vec<_>>();
        assert_eq!(controls.len(), actions.len());
        let left = policy.rect.x;
        let right = refresh.rect.right();
        let mut index = 0;
        let mut previous_y = f32::MIN;
        for count in rows {
            let line = &controls[index..index + count];
            assert!(line.iter().all(|item| item.rect.y == line[0].rect.y));
            assert!(line[0].rect.y > previous_y);
            assert_eq!(line[0].rect.x, left, "each row starts at the column edge");
            previous_y = line[0].rect.y;
            for (offset, item) in line.iter().enumerate() {
                assert_eq!(item.action.as_ref(), Some(&actions[index + offset]));
                assert!(
                    (widths[index + offset] - 8. ..widths[index + offset])
                        .contains(&item.rect.width),
                    "{} width: {}",
                    item.label,
                    item.rect.width
                );
            }
            if count == actions.len() {
                // Set orchestrator and Remove sit apart at the far end, routine actions left.
                assert_eq!(line[5].rect.right(), right, "Remove ends the row");
                assert_eq!(line[4].rect.right() + 4., line[5].rect.x);
                assert_eq!(line[3].rect.right() + 4., line[4].rect.x);
                assert!(line[2].rect.right() + 4. < line[3].rect.x);
            }
            index += count;
        }
    }
}

#[test]
fn narrow_participant_roster_leaves_room_for_the_name_and_presence() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Narrow roster");
    let id = ws.id;
    let pane = ws.panes[0].id;
    let name = "reviewer-with-a-long-name-for-the-release-coordination-team";
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                Participant {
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
                },
                Participant {
                    name: name.into(),
                    pane: daedalus_proto::PaneId::new(),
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
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    w.app.state.agent_board.tab = Tab::Participants;
    let layout = w.app.layout_for(ViewportMetrics {
        size: (320, 640).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let items = &layout.agent_board.as_ref().unwrap().items;
    let heading = |label: &str| items.iter().find(|item| item.label == label).unwrap();
    let lead = heading("lead · Orchestrator · Online · No assigned tasks");
    let reviewer = heading(&format!(
        "{name} · Participant · Offline · No assigned tasks"
    ));
    assert!(
        reviewer.rect.height > lead.rect.height,
        "long names need another line"
    );
    let inbox = items
        .iter()
        .find(|item| item.action == Some(Action::Inbox(name.into())))
        .unwrap();
    assert!(reviewer.rect.bottom() <= inbox.rect.y);
}

#[test]
fn active_goal_blocks_participant_removal_even_without_standalone_assignments() {
    use daedalus_proto::{
        agent_bus::Participant,
        agent_plan::{self, PlanStatus, TaskStatus},
    };
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Goal roster");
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
            ..Board::default()
        },
    );
    let panel = &mut w.app.state.agent_board;
    panel.tab = Tab::Participants;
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
    let items = rendered_board(&w).items;
    assert!(
        !items
            .iter()
            .any(|item| item.action.as_ref() == Some(&leave))
    );
    assert!(
        items
            .iter()
            .any(|item| item.label == "Close the active goal before removing this participant.")
    );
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
        .find(|(_, node)| node.label() == Some("Remove participant builder"))
        .expect("the blocked removal control stays visible");
    assert_eq!(remove.role(), accesskit::Role::Button);
    assert!(remove.is_disabled());
    assert!(!remove.supports_action(accesskit::Action::Click));
    assert!(!remove.supports_action(accesskit::Action::Focus));
    assert_eq!(
        remove.description(),
        Some("Close the active goal before removing this participant.")
    );
    w.app.activate_agent_board(leave.clone());
    assert!(
        w.idle(),
        "a previously available removal must stay local when blocked"
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Participants))
    );
    w.app.state.agent_board.plans.board.as_mut().unwrap().active = None;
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
    use daedalus_ui::agent_board::{Appearance, Tab};

    let mut w = Workbench::new();
    let ws = workspace("Confirm removal");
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
            ..Board::default()
        },
    );
    w.app.state.agent_board.tab = Tab::Participants;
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
    assert_eq!(find(&w, &ask).unwrap().appearance, Appearance::Danger);
    assert!(find(&w, &leave).is_none());

    w.app.activate_agent_board(ask.clone());
    assert!(w.idle(), "the first click only asks");
    assert!(rendered_board(&w).items.iter().any(|item| item.label
        == "Remove builder from the board? It stops receiving tasks until it registers again."));
    assert_eq!(find(&w, &leave).unwrap().appearance, Appearance::Danger);
    assert!(find(&w, &ask).is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(keep.clone()));

    w.app.activate_agent_board(keep);
    assert!(w.idle());
    assert!(find(&w, &leave).is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(ask.clone()));

    w.app.activate_agent_board(ask.clone());
    w.app.activate_agent_board(Action::Tab(Tab::Tasks));
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    assert!(
        find(&w, &leave).is_none(),
        "leaving the tab drops the question"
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
fn participant_removal_returns_focus_to_the_tab_after_live_updates() {
    use daedalus_proto::{
        actions_v2::ActionRequest,
        agent_bus::{Participant, Task},
        agent_plan::{self, PlanStatus, TaskStatus},
    };
    use daedalus_ui::agent_board::Tab;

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
        w.app.state.agent_board.tab = Tab::Participants;
        let remove = Action::ConfirmLeave(Some("builder".into()));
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
            let ticket = board_request(&w, id, Request::Board);
            board_reply(&mut w, id, ticket, Ok(roster));
        }
        assert_eq!(
            w.app.state.agent_board.focused,
            Some(Action::Tab(Tab::Participants)),
            "{change}"
        );
        assert!(
            !rendered_board(&w)
                .items
                .iter()
                .any(|item| item.action.as_ref() == Some(&remove))
        );
    }
}

#[test]
fn message_pickers_offer_online_senders_and_registered_recipients() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};

    let mut w = Workbench::new();
    let ws = workspace("Message recipient");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("away".into()),
            participants: [
                ("away", false),
                ("lead", true),
                ("builder", true),
                ("worker", false),
            ]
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
        },
    );
    w.app.state.agent_board.inbox_member = Some("worker".into());
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Message));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::To),
        "worker"
    );
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::From),
        "lead"
    );
    let from = Action::ParticipantPicker(Field::From, session);
    let picker = Action::ParticipantPicker(Field::To, session);
    let builder = Action::SelectParticipant(Field::From, session, "builder".into());
    let worker = Action::SelectParticipant(Field::To, session, "worker".into());
    assert_eq!(w.app.state.agent_board.focused, Some(from.clone()));
    w.app.activate_agent_board(from.clone());
    let manual_from = Action::Field(Field::From, session);
    let compact = |w: &Workbench| {
        daedalus_ui::agent_board::layout(
            &w.app.state,
            daedalus_ui::layout::Rect::new(0., 0., 440., 176.),
            1.,
        )
    };
    assert!(
        compact(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&manual_from))
    );
    w.app.activate_agent_board(manual_from.clone());
    assert!(
        compact(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&manual_from))
    );
    assert!(w.app.agent_board_text("lead"));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::From),
        "lead"
    );
    let board = rendered_board(&w);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(builder.clone()))
    );
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::Field(Field::From, session)))
    );
    assert!(!board.items.iter().any(|item| matches!(
        &item.action, Some(Action::SelectParticipant(Field::From, _, name)) if name == "away" || name == "worker"
    )));
    w.app.activate_agent_board(builder);
    assert_eq!(w.app.state.agent_board.focused, Some(from.clone()));
    w.app
        .state
        .agent_board
        .snapshot
        .as_mut()
        .unwrap()
        .participants[2]
        .online = false;
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "From · builder · unavailable")
    );
    w.app.activate_agent_board(from);
    w.app.activate_agent_board(Action::SelectParticipant(
        Field::From,
        session,
        "lead".into(),
    ));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action == Some(picker.clone()))
    );
    w.app.activate_agent_board(picker.clone());
    w.app.activate_agent_board(Action::SelectParticipant(
        Field::From,
        session,
        "lead".into(),
    ));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .open_participant_picker,
        Some(Field::To)
    );
    let board = rendered_board(&w);
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(worker.clone()))
    );
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::Field(Field::To, session)))
    );
    w.app
        .activate_agent_board(Action::SetField(Field::To, session, "builder".into()));
    w.app.activate_agent_board(worker);
    assert_eq!(w.app.state.agent_board.focused, Some(picker));
    w.app.activate_agent_board(Action::SetField(
        Field::Message,
        session,
        "Check the logs".into(),
    ));
    w.app.activate_agent_board(Action::Submit);
    assert!(matches!(
        w.command(),
        UiCommand::AgentBoard { request: Request::Send { from, to, text }, .. }
        if from == "lead" && to == "worker" && text == "Check the logs"
    ));
}

#[test]
fn compact_agent_board_keeps_the_orchestrator_and_policy_readable() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::{
        agent_board::{Tab, layout},
        layout::Rect,
    };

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
    let context = board
        .items
        .iter()
        .find(|item| item.label == format!("Orchestrator · {name} · Online"))
        .unwrap();
    let approval = board
        .items
        .iter()
        .find(|item| item.label == "Approval required")
        .unwrap();
    let refresh = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::CheckBoard))
        .unwrap();
    let tabs = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Tab(Tab::Participants)))
        .unwrap();
    assert!(
        context.rect.height / 1.5 >= 39.,
        "the context needs space for multiple lines"
    );
    assert!(context.rect.right() < approval.rect.x);
    assert!(approval.rect.right() <= board.bounds.right());
    assert!(context.rect.bottom() <= refresh.rect.y);
    assert!(refresh.rect.bottom() <= tabs.rect.y);
}

#[test]
fn the_desktop_header_puts_actions_beside_the_tabs_on_every_tab() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::{
        agent_board::{EditorKind, PlanAction, Tab, layout},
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
    for tab in [Tab::Tasks, Tab::Participants, Tab::Activity] {
        w.app.state.agent_board.tab = tab;
        let board = layout(&w.app.state, Rect::new(0., 0., 1400., 900.), 1.);
        let rect = |action: Action| {
            board
                .items
                .iter()
                .find(|item| item.action.as_ref() == Some(&action))
                .unwrap_or_else(|| panic!("{action:?} missing on {tab:?}"))
                .rect
        };
        let tasks = rect(Action::Tab(Tab::Tasks));
        let propose = rect(Action::Edit(EditorKind::Dispatch));
        assert_eq!(propose.y, tasks.y, "actions share the tab row on {tab:?}");
        assert!(tasks.right() < propose.x);
        assert_eq!(rect(Action::Plan(PlanAction::NewGoal)).y, tasks.y);
        let policy = board
            .items
            .iter()
            .find(|item| item.label == "Approval required")
            .unwrap();
        let lead = board
            .items
            .iter()
            .find(|item| item.label == "Orchestrator · lead · Online")
            .unwrap();
        assert_eq!(policy.rect.y, lead.rect.y);
        assert!(policy.rect.y < tasks.y);
    }
}

fn heading_at(w: &Workbench, name: &str) -> String {
    rendered_board(w)
        .items
        .into_iter()
        .map(|item| item.label)
        .find(|label| label.starts_with(&format!("{name} · ")))
        .unwrap_or_else(|| panic!("no heading for {name}"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn participant_rows_show_client_model_and_last_activity() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Identity");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let member = |name: &str, client: Option<&str>, model: Option<&str>| Participant {
        name: name.into(),
        pane,
        online: true,
        client: client.map(Into::into),
        model: model.map(Into::into),
        nudges: true,
        last_output_at: Some(now_ms() - 4 * 60 * 1000 - 5_000),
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
                member("lead", Some("claude"), Some("Opus 5.5")),
                member("helper", Some("codex"), None),
                member("plain", None, None),
            ],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    w.app.state.agent_board.tab = Tab::Participants;
    assert!(
        heading_at(&w, "lead")
            .contains("Claude · Opus 5.5 · Orchestrator · Online · active 4m ago")
    );
    assert!(heading_at(&w, "helper").contains("Codex · model unknown · Participant · Online"));
    let plain = heading_at(&w, "plain");
    assert!(plain.starts_with("plain · Participant · Online"));
    assert!(!plain.contains("model unknown"));
}

#[test]
fn the_nudge_switch_sends_set_nudges_and_shows_nudges_off() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Tab;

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
    w.app.state.agent_board.tab = Tab::Participants;
    let find = |w: &Workbench, label: &str| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.label == label)
    };
    assert!(!heading_at(&w, "builder").contains("Nudges off"));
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
    board_reply(&mut w, id, ticket, Ok(board(false)));
    assert!(heading_at(&w, "builder").contains("Online · Nudges off"));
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
