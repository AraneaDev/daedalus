use super::*;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Request, Task};
use daedalus_ui::agent_board::Action;

#[test]
fn agent_board_approves_the_visible_proposal_and_ignores_retired_replies() {
    let mut workbench = Workbench::new();
    let ws = workspace("Agent review");
    let id = ws.id;
    workbench.app.state.set_workspaces(vec![ws]);
    workbench.app.state.agent_board.supported = true;
    workbench.app.open_agent_board();
    workbench
        .app
        .commit_text("Don’t send this to the terminal".into());
    assert!(workbench.idle());
    workbench.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Board,
        ..
    } = workbench.command()
    else {
        panic!("opening the board must read its snapshot");
    };
    assert_eq!(workspace_id, id);

    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    workbench.app.receive_agent_board(
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("lead".into()),
            proposals: vec![task.clone()],
            ..Default::default()
        }),
    );

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1450, 840),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = workbench.app.layout_for(metrics);
    assert!(
        layout.panes.is_empty(),
        "the Agent Board replaces the terminal destination even at desktop widths"
    );
    let board = layout.agent_board.unwrap();
    assert!(
        board
            .items
            .iter()
            .all(|item| item.action != Some(Action::Approve(task.id)))
    );
    let task_card = board
        .items
        .iter()
        .find(|item| matches!(&item.action, Some(Action::Attention(target)) if target.opens_task(task.id)))
        .unwrap();
    workbench
        .app
        .activate_agent_board(task_card.action.clone().unwrap());
    let board = workbench.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        board
            .items
            .iter()
            .any(|item| item.label.contains("Checks pass"))
    );
    let approve = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Approve(task.id)))
        .unwrap()
        .rect;
    let theme = daedalus_ui::theme::Theme::dark();
    let collect_quads = |app: &DaedalusApp| {
        daedalus_ui::renderer::collect_quads(
            &app.state,
            &app.layout_for(metrics),
            &theme,
            1450.,
            840.,
            1.,
            metrics.cell,
        )
        .0
    };
    let idle = collect_quads(&workbench.app);
    // Hover and click near the right edge, well beyond the compact label.
    workbench
        .app
        .move_pointer(approve.right() - 2., approve.y + 2., Some(metrics));
    assert_eq!(
        workbench.app.state.agent_board.hovered_action,
        Some(Action::Approve(task.id))
    );
    assert_eq!(
        collect_quads(&workbench.app),
        idle,
        "hover changes only the label"
    );
    workbench.app.leave_pointer();
    assert_eq!(workbench.app.state.agent_board.hovered_action, None);

    workbench.app.focus_agent_board(Action::Approve(task.id));
    let focused = collect_quads(&workbench.app);
    let added = focused
        .iter()
        .filter(|quad| approve.contains(quad.rect[0], quad.rect[1]) && !idle.contains(quad))
        .collect::<Vec<_>>();
    assert_eq!(added.len(), 1, "focus adds one underline");
    let [x, y, width, height] = added[0].rect;
    assert_eq!(added[0].color, theme.text_muted.to_array());
    assert_eq!(height, 1.);
    assert!(x > approve.x && y > approve.y);
    assert!(y + height <= approve.bottom() && width < approve.width / 2.);

    workbench.app.pointer.painted_agent_board = Some((id, board));
    workbench.app.click_at(metrics);

    let UiCommand::AgentBoard {
        ticket: mutation,
        request: Request::Approve { task: target },
        ..
    } = workbench.command()
    else {
        panic!("clicking Approve must approve the presented proposal");
    };
    assert_eq!(target, task.id);

    workbench
        .app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(workbench.idle());
    workbench
        .app
        .receive_agent_board(id, ticket, Ok(Board::default()));
    assert_eq!(workbench.app.state.agent_board.pending, Some(mutation));
    assert_eq!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .len(),
        1
    );
    workbench.app.receive_agent_board(
        id,
        mutation,
        Ok(Board {
            tasks: vec![task],
            ..Default::default()
        }),
    );
    assert!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .is_empty()
    );

    assert!(matches!(
        workbench.command(),
        UiCommand::AgentBoard {
            request: Request::SetApprovalMode {
                mode: ApprovalMode::AutoStart
            },
            ..
        }
    ));
}

#[test]
fn dispatch_form_uses_shared_bounds_and_editable_accesskit_fields() {
    use accesskit::{Action as AccessAction, ActionData, ActionRequest, Role, TreeId};
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};
    let mut w = Workbench::new();
    let workspace = workspace("Dispatch review");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard { ticket, .. } = w.command() else {
        panic!("expected board request")
    };
    w.app.receive_agent_board(
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("lead".into()),
            participants: ["lead", "builder"]
                .into_iter()
                .map(|name| Participant {
                    name: name.into(),
                    pane: daedalus_proto::PaneId::new(),
                    online: true,
                })
                .collect(),
            ..Default::default()
        }),
    );
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(400, 600),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = w.app.layout_for(metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let recipient = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Recipient · builder"))
        .unwrap();
    assert_eq!(recipient.1.is_expanded(), Some(false));
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("To"))
    );
    let (_, goal) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Goal"))
        .unwrap();
    assert_eq!(goal.role(), Role::MultilineTextInput);
    assert!(goal.is_required());
    assert!(goal.supports_action(AccessAction::SetValue));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let field = layout
        .agent_board
        .as_ref()
        .unwrap()
        .items
        .iter()
        .find(|item| item.action == Some(Action::Field(Field::Goal, session)))
        .unwrap()
        .rect;
    assert_eq!(goal.bounds().unwrap().x0, f64::from(field.x));
    let press = |w: &mut Workbench, key| {
        assert!(w.app.agent_board_key(&Key::Named(key), None, false));
    };
    press(&mut w, NamedKey::ArrowDown);
    let picker_layout = w.app.layout_for(metrics);
    let expanded = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&picker_layout),
    );
    let picker = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Recipient · builder"))
        .unwrap();
    assert_eq!(picker.1.is_expanded(), Some(true));
    let option = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("lead"))
        .unwrap()
        .0;
    let (_, manual) = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("To"))
        .unwrap();
    assert!(manual.supports_action(AccessAction::SetValue));

    press(&mut w, NamedKey::ArrowDown);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::SelectParticipant(Field::To, session, "lead".into()))
    );
    press(&mut w, NamedKey::Enter);
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.value(Field::To), "lead");
    assert_eq!(editor.open_participant_picker, None);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(Field::To, session))
    );
    let late_option = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: option,
    };
    assert!(
        accessibility::agent_board_action(&w.app.state, &w.app.layout_for(metrics), &late_option)
            .is_none()
    );

    press(&mut w, NamedKey::ArrowDown);
    w.app
        .activate_agent_board(Action::SetField(Field::To, session, "builder".into()));
    let online_snapshot = w.app.state.agent_board.snapshot.clone();
    w.app
        .state
        .agent_board
        .snapshot
        .as_mut()
        .unwrap()
        .participants[1]
        .online = false;
    w.app.activate_agent_board(Action::SelectParticipant(
        Field::To,
        session,
        "builder".into(),
    ));
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .open_participant_picker
            == Some(Field::To)
    );
    press(&mut w, NamedKey::Escape);
    assert!(
        w.app
            .layout_for(metrics)
            .agent_board
            .unwrap()
            .items
            .iter()
            .any(|item| item.label == "Recipient · builder · unavailable")
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(Field::To, session))
    );

    w.app.state.agent_board.snapshot = online_snapshot;

    let submit = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Propose task") && node.supports_action(AccessAction::Click)
        })
        .unwrap()
        .0;
    let submit_request = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: submit,
    };
    w.app.activate_agent_board(Action::CancelEdit);
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    assert!(
        accessibility::agent_board_action(
            &w.app.state,
            &w.app.layout_for(metrics),
            &submit_request
        )
        .is_none()
    );
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let field_node = |label| {
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap();
        assert_eq!(node.role(), Role::MultilineTextInput);
        assert!(node.is_required());
        *id
    };
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Run checks\r\nCollect logs".into())),
        target_tree: TreeId::ROOT,
        target_node: field_node("Goal"),
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Checks pass".into())),
        target_tree: TreeId::ROOT,
        target_node: field_node("Done when"),
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    w.app.modifiers = winit::keyboard::ModifiersState::SHIFT;
    press(&mut w, NamedKey::Enter);
    w.app.modifiers = winit::keyboard::ModifiersState::empty();
    assert!(w.app.agent_board_text("Logs are saved"));
    let &(artifact_node, ref artifacts) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Artifact references, one per line"))
        .unwrap();
    assert_eq!(artifacts.role(), Role::MultilineTextInput);
    assert!(!artifacts.is_required());
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("reports/a,b.txt\r\nnotes.md".into())),
        target_tree: TreeId::ROOT,
        target_node: artifact_node,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    w.app.modifiers = winit::keyboard::ModifiersState::SHIFT;
    press(&mut w, NamedKey::Enter);
    w.app.modifiers = winit::keyboard::ModifiersState::empty();
    assert!(w.app.agent_board_text("logs/test.txt"));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, true)
    );
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(
        editor.value(Field::Artifacts),
        "reports/a,b.txt\nnotes.md\nlogs/test.txt"
    );
    press(&mut w, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::AgentBoard { request: Request::Dispatch { from, to, goal, done_when, artifacts }, .. } if from == "lead" && to == "builder" && goal == "Run checks\nCollect logs" && done_when == "Checks pass\nLogs are saved" && artifacts == ["reports/a,b.txt", "notes.md", "logs/test.txt"])
    );
    assert_eq!(
        w.app.state.agent_board.snapshot.as_ref().unwrap().mode,
        ApprovalMode::RequireApproval
    );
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
            },
            Participant {
                name: "lead".into(),
                pane: PaneId::new(),
                online: false,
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
            }],
            messages: EventPage {
                events: vec![Event {
                    sequence: 12,
                    kind: EventKind::Message {
                        from: "lead".into(),
                        to: "builder".into(),
                        text: format!("Build is ready\n\n  Read the log\n{}", "W".repeat(66)),
                    },
                }],
                cursor: 12,
                gap: true,
            },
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
fn approval_policy_is_reviewed_before_desktop_saves_it() {
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Approval policy");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    let save_action = |w: &Workbench| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.label == "Save approval mode")
            .and_then(|item| item.action)
    };
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::RequireApproval));
    assert!(w.idle());
    assert_eq!(save_action(&w), None);
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
    assert!(w.idle(), "choosing a mode must not write it");
    for item in rendered_board(&w).items {
        match item.action {
            Some(Action::Mode(_)) => assert_eq!(item.rect.width, 136.),
            Some(Action::SaveMode) => assert_eq!(item.rect.width, 160.),
            _ => {}
        }
    }
    let save = save_action(&w).unwrap();
    assert_eq!(
        w.app.state.agent_board.snapshot.as_ref().unwrap().mode,
        ApprovalMode::RequireApproval
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let read = board_request(&w, id, Request::Board);
    w.app.activate_agent_board(save);
    assert!(w.idle(), "the reviewed write waits for the current read");
    board_reply(&mut w, id, read, Ok(Board::default()));
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::SetApprovalMode { mode },
        check,
        ..
    } = w.command()
    else {
        panic!("Save approval mode must send the chosen policy");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(mode, ApprovalMode::AutoStart);
    assert_eq!(check.mode, Some(ApprovalMode::RequireApproval));
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            mode,
            ..Board::default()
        }),
    );
    assert_eq!(save_action(&w), None);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::Mode(mode)));
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("Approval mode updated.")
    );
}

#[test]
fn approval_policy_save_retires_when_refresh_already_confirms_the_choice() {
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Approval policy refresh");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    let mode = ApprovalMode::AutoStart;
    w.app.activate_agent_board(Action::Mode(mode));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "Unsaved: Direct dispatch")
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let read = board_request(&w, id, Request::Board);
    w.app.activate_agent_board(Action::SaveMode);
    assert!(w.idle());
    board_reply(
        &mut w,
        id,
        read,
        Ok(Board {
            mode,
            ..Board::default()
        }),
    );
    assert!(w.idle(), "the latest policy already matches the choice");
    assert!(w.app.state.agent_board.approval_draft.is_none());
    assert!(!rendered_board(&w).items.iter().any(|item| {
        item.label == "Unsaved: Direct dispatch" || item.action == Some(Action::SaveMode)
    }));
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, failed)| (message.as_str(), *failed)),
        Some(("Approval mode is already current.", false))
    );
    assert_eq!(w.app.state.agent_board.focused, Some(Action::Mode(mode)));
}

#[test]
fn manual_board_refresh_waits_for_timeline_and_keeps_recovery_after_a_failed_read() {
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let workspace = workspace("Board refresh recovery");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    show_board(&mut w, id, Board::default());
    w.app.state.agent_board.needs_review = true;
    w.app.activate_agent_board(Action::Tab(Tab::Activity));
    let timeline = board_request(&w, id, Request::Timeline { after: 0 });
    w.app.activate_agent_board(Action::CheckBoard);
    assert!(w.app.state.agent_board.refresh_queued);
    assert!(!w.app.state.agent_board.checking);
    assert!(w.idle());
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
fn activity_distinguishes_loading_empty_and_failed_refreshes() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Activity states");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    let has = |w: &Workbench, text: &str| {
        rendered_board(w)
            .items
            .iter()
            .any(|item| item.label == text)
    };
    let loading = "Loading activity…";
    let empty = "The Agent Board has no recorded activity.";
    w.app.activate_agent_board(Action::Tab(Tab::Activity));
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
    let timeline = board_request(&w, id, Request::Timeline { after: 0 });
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
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    assert!(!has(&w, "Activity refresh unavailable"));
}

#[test]
fn inbox_restores_a_saved_selection_and_loads_a_fallback_after_removal() {
    use daedalus_proto::agent_bus::{EventPage, Participant, Reply};
    use daedalus_ui::agent_board::Tab;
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
                board_tab: Tab::Inbox,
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
    board_reply(&mut w, id, builder, Ok(snapshot));
    assert!(
        w.idle(),
        "an unchanged roster must not trigger another read"
    );
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let refresh = board_request(&w, id, inbox("builder"));
    w.app.activate_agent_board(Action::RefreshActivity);
    w.app.activate_agent_board(Action::Tab(Tab::Inbox));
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
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Inbox))
    );
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "No participants are registered.")
    );
    assert!(w.idle());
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

#[test]
fn workspace_terminal_focus_and_board_return_restores_the_task_and_filter_after_a_fresh_snapshot() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{self, Details};

    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    let scenario = &fixtures["workspace_terminal_focus_and_board_return"];
    let seed = &scenario["seed"];
    let expected = &scenario["expected"];
    let mut w = Workbench::new();
    let mut ws = workspace(seed["workspace"].as_str().unwrap());
    let other = workspace("Other workspace");
    let other_id = other.id;
    let id = ws.id;
    let pane = ws.panes[0].id;
    let name = seed["participant"].as_str().unwrap();
    ws.panes[0].session_name = Some(seed["session"].as_str().unwrap().into());
    let queued = Task {
        id: uuid::Uuid::new_v4(),
        from: name.into(),
        to: name.into(),
        goal: seed["goal"].as_str().unwrap().into(),
        done_when: "Collect the evidence".into(),
        artifacts: vec![],
        claimed: false,
    };
    let snapshot = Board {
        orchestrator: Some(name.into()),
        participants: vec![Participant {
            name: name.into(),
            pane,
            online: true,
        }],
        tasks: vec![queued.clone()],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws, other]);
    show_board(&mut w, id, snapshot.clone());
    w.app
        .activate_agent_board(Action::Filter(Some(name.into())));
    w.app.activate_agent_board(Action::TaskDetails(queued.id));
    let terminal = rendered_board(&w)
        .items
        .into_iter()
        .find(|item| item.label == expected["terminalAction"].as_str().unwrap())
        .unwrap();
    w.app.activate_agent_board(terminal.action.unwrap());
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert_eq!(
        agent_board::terminal_context(&w.app.state, pane).as_deref(),
        expected["terminalContext"].as_str()
    );
    assert!(!agent_board::is_visible(&w.app.state));
    assert!(
        w.app
            .state
            .terminal_tabs(w.app.state.active_workspace().unwrap())
            .iter()
            .any(|(id, label)| *id == pane && label == seed["session"].as_str().unwrap())
    );

    w.app.open_agent_board();
    assert!(w.app.state.agent_board.details.is_none());
    w.app.poll_agent_board(Instant::now());
    let fresh = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, fresh, Ok(snapshot.clone()));
    assert_eq!(w.app.state.agent_board.filter.as_deref(), Some(name));
    assert_eq!(
        w.app.state.agent_board.details,
        Some(Details::Task(queued.id))
    );

    w.app.activate_agent_board(Action::Focus(pane));
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let fresh = board_request(&w, id, Request::Board);
    board_reply(
        &mut w,
        id,
        fresh,
        Ok(Board {
            tasks: vec![],
            ..snapshot
        }),
    );
    assert!(w.app.state.agent_board.details.is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));
    w.app.state.select_workspace(other_id);
    assert!(agent_board::terminal_context(&w.app.state, pane).is_none());
}

fn rendered_board(w: &Workbench) -> daedalus_ui::agent_board::BoardLayout {
    use daedalus_ui::layout::Rect;
    daedalus_ui::agent_board::layout(&w.app.state, Rect::new(0., 0., 440., 780.), 1.)
}

fn show_board(w: &mut Workbench, id: WorkspaceId, snapshot: Board) {
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let ticket = board_request(w, id, Request::Board);
    board_reply(w, id, ticket, Ok(snapshot));
}

#[test]
fn empty_agent_board_opens_registration_for_the_available_terminal() {
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Setup guidance");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());

    let rendered = rendered_board(&w);
    assert!(
        rendered
            .items
            .iter()
            .any(|item| item.label == "Register an open Agent terminal in Participants.")
    );
    let setup = rendered
        .items
        .into_iter()
        .find(|item| item.label == "Register a terminal")
        .unwrap();
    w.app.activate_agent_board(setup.action.unwrap());
    assert_eq!(w.app.state.agent_board.tab, Tab::Participants);
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .is_some_and(|editor| editor.kind == daedalus_ui::agent_board::EditorKind::Join(pane))
    );
    w.app.activate_agent_board(Action::CancelEdit);
    assert!(
        !rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "Register a terminal")
    );
    let compact = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 320., 640.),
        1.,
    );
    let registration = compact
        .items
        .iter()
        .find(|item| {
            item.action
                == Some(Action::Edit(daedalus_ui::agent_board::EditorKind::Join(
                    pane,
                )))
        })
        .unwrap();
    assert!(registration.rect.width >= 168. && registration.rect.right() <= 320.);
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.label == "No participants are registered.")
    );
    assert!(
        compact
            .items
            .iter()
            .all(|item| item.label != "Start an Agent terminal to register a participant.")
    );

    w.app.activate_agent_board(Action::Tab(Tab::Tasks));
    w.app.focus_agent_board(Action::SetupNext);
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let ticket = board_request(&w, id, Request::Board);
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("builder".into()),
            participants: vec![daedalus_proto::agent_bus::Participant {
                name: "builder".into(),
                pane,
                online: true,
            }],
            ..Default::default()
        }),
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
}

#[test]
fn task_creation_returns_focus_to_the_board_when_the_orchestrator_goes_offline() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Tab};

    let mut w = Workbench::new();
    let ws = workspace("Orchestrator status");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut snapshot = Board {
        participants: vec![Participant {
            name: "lead".into(),
            pane,
            online: true,
        }],
        orchestrator: Some("lead".into()),
        ..Default::default()
    };
    let dispatch = Action::Edit(EditorKind::Dispatch);
    show_board(&mut w, id, snapshot.clone());
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&dispatch))
    );
    w.app.focus_agent_board(dispatch.clone());
    snapshot.participants[0].online = false;
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(snapshot));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&dispatch))
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
}

#[test]
fn workspace_views_are_two_persistent_tabs() {
    let mut w = Workbench::new();
    let metrics = ViewportMetrics {
        size: (2560, 1440).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    let empty = w.app.layout_for(metrics);
    assert!(empty.workspace_header.is_some(), "empty Workbench header");
    assert!(empty.sidebar.is_some(), "empty Workbench sidebar");

    let ws = workspace("Testing workspace tabs");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.select_workspace(id);
    w.app.state.agent_board.supported = true;
    for (name, board_open) in [
        ("Agent Board", true),
        ("Agent Board", true),
        ("Terminals", false),
        ("Terminals", false),
    ] {
        let layout = w.app.layout_for(metrics);
        let toolbar = layout.workspace_toolbar(metrics.scale_factor).unwrap();
        let (_, tab) = toolbar
            .controls
            .into_iter()
            .find(|(control, _)| control.label(&w.app.state) == name)
            .expect(name);
        w.app.pointer.position = (tab.x + tab.width / 2., tab.y + tab.height / 2.);
        w.app.click_at(metrics);
        assert_eq!(
            daedalus_ui::agent_board::is_visible(&w.app.state),
            board_open
        );
    }

    w.app.open_agent_board();
    let short = w.app.layout_for(ViewportMetrics {
        size: (2560, 210).into(),
        ..metrics
    });
    assert!(short.workspace_header.is_some(), "short Workbench header");
    assert!(short.sidebar.is_some(), "short Workbench sidebar");
}

#[test]
fn desktop_agent_board_keeps_the_workbench_header_and_workspace_rail() {
    use daedalus_ui::{layout::WorkspaceControl, sidebar_content::SidebarRow};

    let mut w = Workbench::new();
    let first = workspace("Staging workspace");
    let second = workspace("Release workspace");
    let (first_id, second_id) = (first.id, second.id);
    w.app.state.set_workspaces(vec![first, second]);
    w.app.state.select_workspace(first_id);
    w.app.state.agent_board.supported = true;
    let metrics = ViewportMetrics {
        size: (2160, 1350).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    w.app.open_agent_board();
    let layout = w.app.layout_for(metrics);
    let header = layout.workspace_header.expect("shared workspace header");
    let sidebar = layout.sidebar.expect("shared workspace rail");
    let board = layout.agent_board.as_ref().unwrap();
    assert!(board.bounds.x >= sidebar.right());
    assert!(board.bounds.y >= header.bottom());
    assert!(layout.panes.is_empty());

    let rail = layout.sidebar_content.as_ref().unwrap();
    let row = rail.rows[rail.visible.clone()]
        .iter()
        .zip(&rail.rects)
        .find_map(|(row, rect)| matches!(row, SidebarRow::Workspace(1)).then_some(rect))
        .expect("second workspace in the rail");
    w.app.pointer.position = (row.x + 30., row.y + row.height / 2.);
    w.app.click_at(metrics);
    assert_eq!(w.app.state.active_workspace_id, Some(second_id));
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));

    let toolbar = layout.workspace_toolbar(metrics.scale_factor).unwrap();
    let settings = toolbar.rect(WorkspaceControl::Settings);
    w.app.pointer.position = (
        settings.x + settings.width / 2.,
        settings.y + settings.height / 2.,
    );
    w.app.click_at(metrics);
    assert_eq!(w.app.state.active_overlay(), Some(ActiveOverlay::Settings));

    let compact = w.app.layout_for(ViewportMetrics {
        size: (540, 1000).into(),
        ..metrics
    });
    assert!(compact.sidebar.is_none());
    let reveal_workspaces = compact.workspace_disclosure(metrics.scale_factor).unwrap();
    let compact_board = compact.agent_board.as_ref().unwrap();
    assert_eq!(compact_board.bounds.x, 0.);
    assert!(compact_board.bounds.y >= reveal_workspaces.bottom());
}

#[test]
fn workspace_shortcut_keeps_agent_board_open_in_the_destination() {
    use daedalus_ui::agent_board::Tab;
    use daedalus_ui::view_preferences::WorkspaceViewPreferences;

    let mut w = Workbench::new();
    let source = workspace("Staging workspace");
    let destination = workspace("Release workspace");
    let destination_pane = destination.panes[0].id;
    let (source, destination) = {
        let ids = (source.id, destination.id);
        w.app.state.set_workspaces(vec![source, destination]);
        ids
    };
    w.app.state.select_workspace(source);
    w.app
        .preferences
        .save_workspace(
            destination,
            &WorkspaceViewPreferences {
                board_tab: Tab::Participants,
                ..Default::default()
            },
        )
        .unwrap();
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let stale = board_request(&w, source, Request::Board);

    w.app.switch_workspace_by(1);
    assert_eq!(w.app.state.active_workspace_id, Some(destination));
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
    assert_eq!(w.app.state.agent_board.tab, Tab::Participants);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::WorkspacePicker)
    );
    w.app.poll_agent_board(Instant::now());
    let current = board_request(&w, destination, Request::Board);
    board_reply(&mut w, source, stale, Ok(Board::default()));
    assert!(w.app.state.agent_board.snapshot.is_none());
    board_reply(&mut w, destination, current, Ok(Board::default()));
    assert!(w.app.state.agent_board.snapshot.is_some());
    w.app.activate_agent_board(Action::Toggle);
    assert_eq!(w.app.state.active_workspace_id, Some(destination));
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));
    assert_eq!(w.app.state.focused_pane_id(), Some(destination_pane));
}

#[test]
fn workspace_picker_switches_from_a_visible_board_and_escape_preserves_it() {
    let mut w = Workbench::new();
    let source = workspace("Staging workspace");
    let destination = workspace("Release workspace");
    let (source, destination) = {
        let ids = (source.id, destination.id);
        w.app.state.set_workspaces(vec![source, destination]);
        ids
    };
    w.app.state.select_workspace(source);
    show_board(&mut w, source, Board::default());

    let find_action = |w: &Workbench, action| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.action.as_ref() == Some(&action))
    };
    assert_eq!(
        find_action(&w, Action::WorkspacePicker).unwrap().label,
        "Staging workspace"
    );
    w.app.activate_agent_board(Action::WorkspacePicker);
    let selected = find_action(&w, Action::ChooseWorkspace(source)).unwrap();
    assert_eq!(
        selected.appearance,
        daedalus_ui::agent_board::Appearance::Selected
    );
    assert!(find_action(&w, Action::ChooseWorkspace(destination)).is_some());
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
    assert!(find_action(&w, Action::ChooseWorkspace(destination)).is_none());
    assert_eq!(w.app.state.active_workspace_id, Some(source));
    assert!(w.app.state.agent_board.snapshot.is_some());

    w.app.activate_agent_board(Action::WorkspacePicker);
    w.app.activate_agent_board(
        find_action(&w, Action::ChooseWorkspace(destination))
            .unwrap()
            .action
            .unwrap(),
    );
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
    assert_eq!(w.app.state.active_workspace_id, Some(destination));
    assert_eq!(
        find_action(&w, Action::WorkspacePicker).unwrap().label,
        "Release workspace"
    );
    assert!(find_action(&w, Action::ChooseWorkspace(source)).is_none());
}

#[test]
fn rejected_checked_dispatch_preserves_the_draft_until_the_operator_retries() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};

    for (before, after) in [
        (ApprovalMode::RequireApproval, ApprovalMode::AutoStart),
        (ApprovalMode::AutoStart, ApprovalMode::RequireApproval),
    ] {
        let mut w = Workbench::new();
        let ws = workspace("Reviewed dispatch policy");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        let mut board = Board {
            mode: before,
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "lead".into(),
                pane: daedalus_proto::PaneId::new(),
                online: true,
            }],
            ..Default::default()
        };
        show_board(&mut w, id, board.clone());
        w.app
            .activate_agent_board(Action::Edit(EditorKind::Dispatch));
        let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
        for (field, value) in [
            (Field::To, "lead"),
            (Field::Goal, "Review the change"),
            (Field::DoneWhen, "Record the decision"),
            (Field::Artifacts, "review.md"),
        ] {
            w.app
                .activate_agent_board(Action::SetField(field, session, value.into()));
        }
        w.app.activate_agent_board(Action::Submit);
        let UiCommand::AgentBoard {
            ticket,
            request,
            check,
            ..
        } = w.command()
        else {
            panic!("expected the reviewed dispatch");
        };
        assert!(matches!(request, Request::Dispatch { .. }));
        assert_eq!(check.mode, Some(before));

        board_reply(
            &mut w,
            id,
            ticket,
            Err("The approval policy changed. Review the draft and submit again.".into()),
        );
        assert!(w.app.state.agent_board.needs_review);
        w.app.activate_agent_board(Action::Submit);
        assert!(w.idle());

        w.app.activate_agent_board(Action::CheckBoard);
        let refresh = board_request(&w, id, Request::Board);
        board.mode = after;
        board_reply(&mut w, id, refresh, Ok(board));
        let editor = w.app.state.agent_board.editor.as_ref().unwrap();
        assert_eq!(editor.session, session);
        assert_eq!(editor.mode, after);
        assert_eq!(editor.request().unwrap(), request);
        assert!(w.idle());

        w.app.activate_agent_board(Action::Submit);
        let UiCommand::AgentBoard {
            request: retry,
            check,
            ..
        } = w.command()
        else {
            panic!("expected a new reviewed dispatch");
        };
        assert_eq!(retry, request);
        assert_eq!(check.mode, Some(after));
        assert!(w.idle());
    }
}

#[test]
fn standalone_claim_control_explains_managed_work_until_it_is_released() {
    use daedalus_proto::agent_bus::{Participant, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Managed claim blocker");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut snapshot = Board {
        participants: vec![Participant {
            name: "builder".into(),
            pane: PaneId::new(),
            online: true,
        }],
        tasks: vec![Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: "Check the output".into(),
            done_when: "Record checks".into(),
            artifacts: vec![],
            claimed: false,
        }],
        managed_busy: vec!["builder".into()],
        ..Board::default()
    };
    let claim = Action::Request(Request::Claim {
        name: "builder".into(),
    });
    let blocker = "builder has a managed task to finish or recover.";
    show_board(&mut w, id, snapshot.clone());
    let layout = rendered_board(&w);
    assert!(layout.items.iter().any(|item| item.label == blocker));
    assert!(
        layout
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&claim))
    );

    snapshot.managed_busy.clear();
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(snapshot.clone()));
    let layout = rendered_board(&w);
    assert!(layout.items.iter().all(|item| item.label != blocker));
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&claim))
    );

    w.app.activate_agent_board(claim.clone());
    let ticket = board_request(
        &w,
        id,
        Request::Claim {
            name: "builder".into(),
        },
    );
    board_detail(&mut w, id, ticket, Reply::Claimed { task: None });
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("No standalone task is ready to claim.")
    );
    snapshot.managed_busy.push("builder".into());
    board_reply(&mut w, id, ticket, Ok(snapshot));
    let layout = rendered_board(&w);
    assert!(layout.items.iter().any(|item| item.label == blocker));
    assert!(
        layout
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&claim))
    );
}

#[test]
fn failed_agent_write_keeps_the_editor_and_drops_the_waiting_action() {
    use daedalus_proto::agent_bus::{Outcome, Participant};
    use daedalus_ui::agent_board::{EditorKind, Field, Tab};

    let mut w = Workbench::new();
    let ws = workspace("Finish review");
    let id = ws.id;
    let task = uuid::Uuid::new_v4();
    let initial = Board {
        tasks: vec![Task {
            id: task,
            from: "lead".into(),
            to: "builder".into(),
            goal: "Check the release".into(),
            done_when: "Result recorded".into(),
            artifacts: Vec::new(),
            claimed: true,
        }],
        participants: vec![Participant {
            name: "builder".into(),
            pane: ws.panes[0].id,
            online: true,
        }],
        ..Board::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, initial.clone());
    w.app.activate_agent_board(Action::Edit(EditorKind::Finish {
        name: "builder".into(),
        task,
    }));
    let editor = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("result")
    );

    w.app
        .activate_agent_board(Action::SetOutcome(Outcome::Blocked));
    w.app.commit_text("Waiting for credentials".into());
    w.app.activate_agent_board(Action::Submit);
    let finish = Request::Finish {
        name: "builder".into(),
        task,
        outcome: Outcome::Blocked,
        result: "Waiting for credentials".into(),
    };
    let mutation = board_request(&w, id, finish.clone());
    assert!(w.app.agent_board_deadline().is_none());
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    w.app.activate_agent_board(Action::Lead("builder".into()));
    assert!(w.idle());
    assert_eq!(
        w.app.state.agent_board.deferred,
        Some(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart
        })
    );
    assert!(
        matches!(w.app.state.toast.as_ref(), Some((message, false, _)) if message.contains("Wait for the current"))
    );

    board_reply(
        &mut w,
        id,
        mutation,
        Err("The task changed while you were editing.".into()),
    );
    assert!(w.idle());
    let panel = &w.app.state.agent_board;
    assert!(panel.pending.is_none() && panel.deferred.is_none());
    assert_eq!(panel.snapshot.as_ref(), Some(&initial));
    assert_eq!(
        panel.error.as_deref(),
        Some("The task changed while you were editing.")
    );
    assert_eq!(panel.editor.as_ref().unwrap().session, editor);
    assert_eq!(
        panel.editor.as_ref().unwrap().value(Field::Result),
        "Waiting for credentials"
    );
    assert!(
        matches!(w.app.state.toast.as_ref(), Some((message, true, _)) if message.contains("was not sent"))
    );

    let rendered = rendered_board(&w);
    assert!(
        rendered
            .items
            .iter()
            .any(|item| item.label == "The task changed while you were editing.")
    );
    assert!(
        rendered
            .items
            .iter()
            .any(|item| item.label == "Result · Waiting for credentials")
    );

    let due = w.app.agent_board_deadline().unwrap();
    w.app.poll_agent_board(due);
    let refresh = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, refresh, Ok(initial.clone()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(w.app.state.agent_board.error.is_some());
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    w.app.activate_agent_board(Action::CheckBoard);
    let check = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, check, Ok(initial));
    assert!(w.app.state.agent_board.error.is_none());
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        editor
    );
    w.app.activate_agent_board(Action::Submit);
    let retry = board_request(&w, id, finish);
    assert_ne!(retry, mutation);
    board_reply(&mut w, id, retry, Ok(Board::default()));
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
    assert!(
        w.app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .tasks
            .is_empty()
    );
    assert!(w.idle());
}

#[test]
fn activity_polling_resumes_from_its_cursor_and_replaces_truncated_history() {
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};
    use daedalus_ui::agent_board::Tab;
    use std::time::Duration;

    let mut w = Workbench::new();
    let ws = workspace("Activity replay");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    w.app.activate_agent_board(Action::Tab(Tab::Activity));
    let request = board_request(&w, id, Request::Timeline { after: 0 });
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
    assert!(
        !board
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Inbox(_))))
    );
    w.app.activate_agent_board(Action::InboxPicker);
    let picker = layout(&w);
    assert!(
        picker
            .list_scroll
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
            }],
            cursor: sequence,
            gap: false,
        },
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
        "../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    let scenario = &fixtures["board_participants_and_inbox"];
    let seed = &scenario["seed"];
    let expected = &scenario["expected"];
    let lead = seed["orchestrator"].as_str().unwrap();
    let builder = seed["onlineAssignee"].as_str().unwrap();
    let reviewer_name = seed["offlineAssignee"].as_str().unwrap();
    use daedalus_proto::agent_bus::{Event, EventKind, EventPage, Reply};
    use daedalus_ui::agent_board::Tab;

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
        },
        daedalus_proto::agent_bus::Participant {
            name: builder.into(),
            pane: reviewer.id,
            online: true,
        },
    ];
    for index in 1..=seed["rosterSize"].as_u64().unwrap() - 3 {
        let mut pane = ws.panes[0].clone();
        pane.id = PaneId::new();
        participants.push(daedalus_proto::agent_bus::Participant {
            name: format!("member-{index}"),
            pane: pane.id,
            online: true,
        });
        ws.panes.push(pane);
    }
    participants.push(daedalus_proto::agent_bus::Participant {
        name: reviewer_name.into(),
        pane: PaneId::new(),
        online: false,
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
        })
        .to_vec(),
        ..Board::default()
    };
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::Tab(Tab::Participants));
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
    assert_eq!(
        primary.appearance,
        daedalus_ui::agent_board::Appearance::Primary
    );
    assert!(
        visual
            .items
            .iter()
            .any(|item| item.label == format!("{builder} · Participant · Online · 1 in progress"))
    );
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
    let roster = wide
        .items
        .iter()
        .find(|item| item.action == Some(Action::Inbox(lead.into())))
        .unwrap();
    let thread = wide
        .items
        .iter()
        .find(|item| item.label == format!("Inbox for {lead}"))
        .unwrap();
    assert!(roster.rect.right() < thread.rect.x);
    assert!(
        !wide
            .items
            .iter()
            .any(|item| item.action == Some(Action::InboxPicker))
    );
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
            }],
            cursor,
            gap,
        },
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

    w.app.state.select_workspace(id);
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let restored = board_request(&w, id, Request::Board);
    assert_eq!(w.app.state.agent_board.tab, Tab::Inbox);
    assert_eq!(
        w.app.state.agent_board.inbox_member.as_deref(),
        Some("reviewer")
    );
    assert!(w.app.state.agent_board.inboxes.is_empty());
    board_reply(&mut w, id, restored, Ok(Board::default()));
}

#[test]
fn agent_board_keyboard_edits_a_join_request_and_escape_returns_terminal_focus() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field, Tab, is_visible};
    use winit::keyboard::{KeyCode, ModifiersState};

    let mut w = Workbench::new();
    let ws = workspace("Keyboard registration");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    let shortcut = Key::Character("G".into());
    w.app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
    w.app
        .key_pressed(KeyCode::KeyG.into(), &shortcut, None, false);
    assert!(is_visible(&w.app.state));
    w.app
        .key_pressed(KeyCode::KeyG.into(), &shortcut, None, true);
    assert!(is_visible(&w.app.state));
    w.app.modifiers = ModifiersState::empty();
    w.app.poll_agent_board(Instant::now());
    let opened = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, opened, Ok(Board::default()));

    w.app.activate_agent_board(Action::Tab(Tab::Participants));
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    let initial_session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.commit_text("ignored old draft".into());
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Participants))
    );
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    w.app.activate_agent_board(Action::SetField(
        Field::Name,
        initial_session,
        "stale draft".into(),
    ));
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name)
            .is_empty()
    );
    w.app.commit_text("replaced name".into());
    w.app.modifiers = ModifiersState::CONTROL;
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("a".into()),
        Some("a"),
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    w.app.commit_text("review\n".into());
    w.app.key_pressed(
        KeyCode::KeyP.into(),
        &Key::Character("p".into()),
        Some("p"),
        false,
    );
    w.app.key_pressed(
        KeyCode::Backspace.into(),
        &Key::Named(NamedKey::Backspace),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::KeyE.into(),
        &Key::Character("e".into()),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::KeyR.into(),
        &Key::Character("r".into()),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::Home.into(),
        &Key::Named(NamedKey::Home),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::ArrowRight.into(),
        &Key::Named(NamedKey::ArrowRight),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1200.,
        900.,
        1.,
        &mut Default::default(),
        None,
        Some(&layout),
    );
    let (_, field) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(field.label(), Some("Participant name"));
    let selection = field.text_selection().unwrap();
    assert_eq!(
        (
            selection.anchor.character_index,
            selection.focus.character_index
        ),
        (0, 1)
    );
    w.app.commit_text("R".into());
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name),
        "Reviewer"
    );
    w.app.key_pressed(
        KeyCode::Home.into(),
        &Key::Named(NamedKey::Home),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::Delete.into(),
        &Key::Named(NamedKey::Delete),
        None,
        false,
    );
    w.app.commit_text("r".into());
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name),
        "reviewer"
    );
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        true,
    );
    assert!(w.idle());
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    let joined = board_request(
        &w,
        id,
        Request::Join {
            name: "reviewer".into(),
            pane,
        },
    );
    board_reply(
        &mut w,
        id,
        joined,
        Ok(Board {
            participants: vec![Participant {
                name: "reviewer".into(),
                pane,
                online: true,
            }],
            ..Board::default()
        }),
    );
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Participants))
    );
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(w.app.state.agent_board.focused.is_none());
    w.app.key_pressed(
        KeyCode::KeyX.into(),
        &Key::Character("x".into()),
        Some("x"),
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == pane && data == b"x")
    );
}

#[test]
fn stale_painted_agent_board_controls_cannot_apply_to_a_new_draft_or_removed_proposal() {
    use daedalus_ui::agent_board::{EditorKind, Field};

    let mut w = Workbench::new();
    let ws = workspace("Snapshot safety");
    let id = ws.id;
    let pane = ws.panes[0].id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review stale input".into(),
        done_when: "Review recorded".into(),
        artifacts: Vec::new(),
        claimed: false,
    };
    let metrics = ViewportMetrics {
        size: (1450, 840).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Board::default()
        },
    );
    let paint = |w: &mut Workbench, action: Action| {
        let board = w.app.layout_for(metrics).agent_board.unwrap();
        let button = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect;
        w.app.pointer.position = (button.x + 2., button.y + 2.);
        w.app.pointer.painted_agent_board = Some((id, board));
        assert_eq!(w.app.agent_board_action_at(metrics), Some(action));
    };
    w.app.activate_agent_board(Action::TaskDetails(proposal.id));
    paint(&mut w, Action::Reject(proposal.id));
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let refresh = board_request(&w, id, Request::Board);
    let replacement = Task {
        id: uuid::Uuid::new_v4(),
        goal: "Review the new proposal".into(),
        ..proposal
    };
    board_reply(
        &mut w,
        id,
        refresh,
        Ok(Board {
            proposals: vec![replacement.clone()],
            ..Board::default()
        }),
    );
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    w.app
        .activate_agent_board(Action::TaskDetails(replacement.id));
    paint(&mut w, Action::Reject(replacement.id));
    w.app.click_at(metrics);
    w.app.handle_left_mouse_up();
    let reject = board_request(
        &w,
        id,
        Request::Reject {
            task: replacement.id,
        },
    );
    board_reply(&mut w, id, reject, Ok(Board::default()));

    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    paint(&mut w, Action::Field(Field::Name, session));
    w.app.activate_agent_board(Action::CancelEdit);
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    assert!(w.idle());
}

#[test]
fn unavailable_bridge_releases_the_board_and_disconnect_retires_pending_actions() {
    use daedalus_proto::agent_bus::Reply;

    let mut w = Workbench::new();
    let ws = workspace("Board reconnect");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();

    let bridge = w.app.bridge.take();
    w.app.poll_agent_board(Instant::now());
    assert!(w.app.state.agent_board.pending.is_none());
    assert!(w.app.state.agent_board.active_request.is_none());
    assert!(w.idle());
    w.app.bridge = bridge;

    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let bootstrap = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, bootstrap, Ok(Board::default()));
    let claim = Request::Claim {
        name: "builder".into(),
    };
    w.app.activate_agent_board(Action::Request(claim.clone()));
    let pending = board_request(&w, id, claim);
    board_detail(&mut w, id, pending, Reply::Claimed { task: None });
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("No standalone task is ready to claim.")
    );
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    let panel = &w.app.state.agent_board;
    assert!(panel.pending.is_none() && panel.deferred.is_none());
    assert!(panel.snapshot.is_none());
    assert!(panel.error.as_deref().unwrap().contains("Reconnect"));
    board_reply(&mut w, id, pending, Ok(Board::default()));
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_agent_board(Instant::now());
    let recovered = board_request(&w, id, Request::Board);
    assert_ne!(recovered, pending);
    board_reply(&mut w, id, recovered, Ok(Board::default()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(
        w.app
            .state
            .agent_board
            .error
            .as_deref()
            .unwrap()
            .contains("Operation succeeded")
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let check = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, check, Ok(Board::default()));
    assert!(w.app.state.agent_board.error.is_none());
    assert!(w.idle());
}

#[test]
fn cancellation_keeps_the_activity_tab_at_the_same_pointer_target() {
    use daedalus_proto::agent_bus::{Event, EventKind, Participant, Reply};
    use daedalus_ui::agent_board::Tab;

    let mut w = Workbench::new();
    let ws = workspace("Queued cancellation");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review the queued work".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    let mut board = Board {
        tasks: vec![task.clone()],
        participants: vec![
            Participant {
                name: "lead".into(),
                pane: ws.panes[0].id,
                online: true,
            },
            Participant {
                name: "builder".into(),
                pane: PaneId::new(),
                online: true,
            },
        ],
        orchestrator: Some("lead".into()),
        mode: ApprovalMode::AutoStart,
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board.clone());
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: false,
    });
    w.app.activate_agent_board(Action::CancelTask {
        task: task.id,
        redispatch: false,
    });
    let job = board_request(
        &w,
        id,
        Request::Cancel {
            from: "lead".into(),
            task: task.id,
        },
    );

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1450, 840),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let activity = Action::Tab(Tab::Activity);
    let bounds = |w: &Workbench| {
        w.app
            .layout_for(metrics)
            .agent_board
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.action.as_ref() == Some(&activity))
            .unwrap()
            .rect
    };
    let pending = bounds(&w);
    assert_eq!(
        daedalus_ui::agent_board::feedback(&w.app.state),
        Some(("Canceling task…", false))
    );

    board_detail(&mut w, id, job, Reply::Updated { sequence: 5 });
    board.tasks.clear();
    board.recent.push(Event {
        sequence: 5,
        kind: EventKind::TaskCancelled {
            by: "lead".into(),
            to: "builder".into(),
            task: task.id,
        },
    });
    board_reply(&mut w, id, job, Ok(board));

    assert_eq!(
        bounds(&w),
        pending,
        "Activity moves while a pointer click is in flight"
    );
    w.app.activate_agent_board(activity);
    let model = w.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        model
            .items
            .iter()
            .any(|item| item.label == "Task cancelled · lead → builder")
    );
}

#[test]
fn a_confirmed_offline_cancellation_keeps_the_redispatch_draft_after_a_failed_refresh() {
    use daedalus_proto::agent_bus::{Participant, Reply};
    use daedalus_ui::agent_board::{Field, Stage};

    let mut w = Workbench::new();
    let ws = workspace("Offline recovery");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec!["report".into()],
        claimed: true,
    };
    let board = Board {
        tasks: vec![task.clone()],
        participants: vec![
            Participant {
                name: "lead".into(),
                pane: ws.panes[0].id,
                online: true,
            },
            Participant {
                name: "builder".into(),
                pane: PaneId::new(),
                online: false,
            },
        ],
        orchestrator: Some("lead".into()),
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: true,
    });
    w.app.activate_agent_board(Action::CancelTask {
        task: task.id,
        redispatch: true,
    });
    let UiCommand::AgentBoard {
        ticket,
        request,
        check,
        ..
    } = w.command()
    else {
        panic!("cancellation must use the current workspace board");
    };
    assert_eq!(
        request,
        Request::Cancel {
            from: "lead".into(),
            task: task.id
        }
    );
    assert_eq!(check.cancel_stage, Some(Stage::Claimed));
    board_detail(&mut w, id, ticket, Reply::Updated { sequence: 5 });
    board_reply(&mut w, id, ticket, Err("Refresh failed".into()));
    let panel = &w.app.state.agent_board;
    assert!(
        panel
            .error
            .as_deref()
            .unwrap()
            .contains("Operation succeeded")
    );
    let draft = panel.editor.as_ref().unwrap();
    assert_eq!(draft.value(Field::Goal), task.goal);
    assert_eq!(draft.value(Field::DoneWhen), task.done_when);
    assert_eq!(draft.value(Field::Artifacts), "report");
    assert!(draft.value(Field::To).is_empty());
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
}

#[test]
fn late_approval_keeps_a_new_task_detail_open() {
    use daedalus_proto::agent_bus::Reply;
    use daedalus_ui::agent_board::Details;

    let mut w = Workbench::new();
    let ws = workspace("Concurrent review");
    let id = ws.id;
    let first = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "First proposal".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    let second = Task {
        id: uuid::Uuid::new_v4(),
        goal: "Second proposal".into(),
        ..first.clone()
    };
    let board = Board {
        proposals: vec![first.clone(), second.clone()],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    w.app.activate_agent_board(Action::TaskDetails(first.id));
    w.app.activate_agent_board(Action::Approve(first.id));
    let ticket = board_request(&w, id, Request::Approve { task: first.id });
    w.app.activate_agent_board(Action::TaskDetails(second.id));
    board_detail(
        &mut w,
        id,
        ticket,
        Reply::Dispatched {
            task: first.clone(),
        },
    );
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            proposals: vec![second.clone()],
            tasks: vec![first],
            ..Default::default()
        }),
    );
    assert_eq!(
        w.app.state.agent_board.details,
        Some(Details::Task(second.id))
    );
}

#[test]
fn agent_board_keeps_a_scrolled_task_visible_through_inspection_and_cancel_review() {
    use daedalus_ui::agent_board::{Details, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Long task list");
    let id = ws.id;
    let tasks: Vec<_> = (1..=30)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review task {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
        })
        .collect();
    let target = tasks.last().unwrap().id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            tasks,
            orchestrator: Some("lead".into()),
            ..Default::default()
        },
    );

    let frame = |w: &Workbench| layout(&w.app.state, Rect::new(0., 0., 1200., 620.), 1.);
    let task_visible = |w: &Workbench| {
        let view = frame(w);
        assert!(
            view.items
                .iter()
                .any(|item| item.action == Some(Action::TaskDetails(target))),
            "the last scrolled task stays visible"
        );
        view.list_scroll.unwrap().offset
    };
    let end = frame(&w).list_scroll.unwrap().max_offset;
    assert!(end > 0.);
    w.app.state.agent_board.list_offset = end;
    assert_eq!(task_visible(&w), end);
    w.app.activate_agent_board(Action::TaskDetails(target));
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: target,
        redispatch: false,
    });
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.details, Some(Details::Task(target)));
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(task_visible(&w), end);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::TaskDetails(target))
    );
    w.app.activate_agent_board(Action::TaskDetails(target));
    let list = frame(&w).list_scroll.unwrap();
    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::List,
        &list,
        0.,
    );
    assert_eq!(frame(&w).list_scroll.unwrap().offset, 0.);
}

#[test]
fn agent_board_keeps_the_selected_task_beside_its_inspector_on_wide_windows() {
    use daedalus_ui::agent_board::layout;
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Inspector layout");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review the readiness probe".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Default::default()
        },
    );
    let review = w.app.state.agent_board.first_task_approval().unwrap();
    w.app.activate_agent_board(review.clone());

    let board = layout(&w.app.state, Rect::new(0., 0., 1800., 760.), 1.);
    let by_action = |action| {
        board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
    };
    let back = by_action(Action::Toggle);
    let task = by_action(review.clone());
    let approve = by_action(Action::Approve(proposal.id));
    assert!(back.width <= 160., "the back action should fit its label");
    assert!(
        task.right() < approve.x,
        "leave room between task list and inspector"
    );
    assert!(
        approve.right() < 1300.,
        "keep the inspector within reading distance"
    );

    let narrow = layout(&w.app.state, Rect::new(0., 0., 440., 760.), 1.);
    assert!(
        narrow
            .items
            .iter()
            .any(|item| item.action == Some(Action::Approve(proposal.id)))
    );
    assert!(
        !narrow
            .items
            .iter()
            .any(|item| item.action == Some(review.clone()))
    );
}

#[test]
fn compact_task_inspector_keeps_board_controls_and_can_switch_sections() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{Appearance, EditorKind, Tab, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Compact inspection");
    let id = ws.id;
    let lead = ws.panes[0].id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Review deployment".into(),
        done_when: "Check each deployment note in the release log. ".repeat(35),
        artifacts: vec![],
        claimed: false,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "lead".into(),
                pane: lead,
                online: true,
            }],
            proposals: vec![task.clone()],
            ..Default::default()
        },
    );
    w.app.activate_agent_board(Action::TaskDetails(task.id));

    for height in [480., 218.] {
        let board = layout(&w.app.state, Rect::new(0., 0., 376., height), 1.);
        let inspector = board.inspector.unwrap();
        let scroll = board.inspector_scroll.as_ref().unwrap();
        assert!(scroll.viewport.height >= 32.);
        assert!(scroll.scrollbar.is_some());
        let refresh = board
            .items
            .iter()
            .find(|item| item.action == Some(Action::CheckBoard))
            .expect("compact board keeps Refresh available");
        assert!(refresh.rect.width <= 44., "the icon uses a compact button");
        for tab in [Tab::Tasks, Tab::Participants, Tab::Inbox, Tab::Activity] {
            let item = board
                .items
                .iter()
                .find(|item| item.action == Some(Action::Tab(tab)))
                .expect("board section stays reachable from task details");
            assert!(item.visible_rect().bottom() <= inspector.y);
            assert_eq!(item.appearance == Appearance::Selected, tab == Tab::Tasks);
        }
        let dispatch = Action::Edit(EditorKind::Dispatch);
        assert!(
            board
                .items
                .iter()
                .any(|item| item.action == Some(dispatch.clone()))
                || scroll.actions.contains(&dispatch)
        );
        assert!(
            board
                .items
                .iter()
                .any(|item| item.action == Some(Action::CloseDetails))
        );
        assert!(
            !board
                .items
                .iter()
                .any(|item| item.action == Some(Action::TaskDetails(task.id)))
        );
    }

    let metrics = ViewportMetrics {
        size: (376, 480).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let refresh = w
        .app
        .layout_for(metrics)
        .agent_board
        .unwrap()
        .items
        .into_iter()
        .find(|item| item.action == Some(Action::CheckBoard))
        .unwrap();
    w.app
        .move_pointer(refresh.rect.x + 10., refresh.rect.y + 10., Some(metrics));
    assert_eq!(
        w.app.state.agent_board.hovered_action,
        Some(Action::CheckBoard)
    );
    w.app.leave_pointer();
    assert_eq!(w.app.state.agent_board.hovered_action, None);
    let has_refresh_tooltip = |app: &DaedalusApp| {
        daedalus_ui::renderer::collect_quads(
            &app.state,
            &app.layout_for(metrics),
            &daedalus_ui::theme::Theme::dark(),
            376.,
            480.,
            1.,
            metrics.cell,
        )
        .0
        .iter()
        .any(|quad| {
            quad.rect[1] == refresh.rect.bottom() + 2.
                && quad.rect[2] > refresh.rect.width
                && quad.rect[3] == 25.
        })
    };
    assert!(!has_refresh_tooltip(&w.app));
    w.app.focus_agent_board(Action::CheckBoard);
    assert!(
        has_refresh_tooltip(&w.app),
        "keyboard focus shows the icon's label"
    );

    let section = Action::Tab(Tab::Participants);
    w.app.focus_agent_board(section.clone());
    assert!(
        !has_refresh_tooltip(&w.app),
        "moving focus dismisses the label"
    );
    w.app.activate_agent_board(section.clone());
    assert_eq!(w.app.state.agent_board.tab, Tab::Participants);
    assert_eq!(w.app.state.agent_board.focused, Some(section));
    assert!(w.app.state.agent_board.details.is_none());
    let board = layout(&w.app.state, Rect::new(0., 0., 376., 480.), 1.);
    assert!(board.inspector.is_none());
    assert!(
        board
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Mode(_))))
    );
}

#[test]
fn agent_board_accessibility_has_distinct_scrollbars_for_the_list_and_inspector() {
    use accesskit::{Action as AccessAction, ActionData, ActionRequest, Role, TreeId};

    let mut w = Workbench::new();
    let ws = workspace("Board scrolling");
    let id = ws.id;
    let proposals: Vec<_> = (0..30)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "reviewer".into(),
            goal: format!("Check report {index}"),
            done_when: "Check each deployment note in the release log. ".repeat(35),
            artifacts: vec!["tests/report.txt".into()],
            claimed: false,
        })
        .collect();
    let first = proposals[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (1200, 360).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    w.app.activate_agent_board(Action::TaskDetails(first));
    let tree = |app: &mut DaedalusApp, layout: &daedalus_ui::layout::WorkspaceLayout| {
        accessibility::workbench_tree_with_layout(
            &app.state,
            1200.,
            360.,
            1.,
            &mut app.terminal_controls,
            None,
            Some(layout),
        )
    };
    let layout = w.app.layout_for(metrics);
    let initial = tree(&mut w.app, &layout);
    let scroll = |label| {
        let (id, node) = initial
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ScrollBar && node.label() == Some(label))
            .unwrap_or_else(|| panic!("missing scrollbar for {label}"));
        assert!(node.supports_action(AccessAction::SetValue));
        assert_eq!(node.numeric_value(), Some(0.));
        assert_eq!(node.max_numeric_value(), Some(100.));
        ActionRequest {
            action: AccessAction::SetValue,
            data: Some(ActionData::NumericValue(100.)),
            target_tree: TreeId::ROOT,
            target_node: *id,
        }
    };
    let list_request = scroll("Agent Board list");
    let details_request = scroll("Agent Board details");
    let contains = |tree: &accesskit::TreeUpdate, label| {
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label))
    };
    assert!(!contains(&initial, "Check report 29"));
    assert!(!contains(&initial, "Approve task"));
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &details_request)
    );
    let layout = w.app.layout_for(metrics);
    let details_end = tree(&mut w.app, &layout);
    assert!(contains(&details_end, "Approve task"));
    assert!(!contains(&details_end, "Check report 29"));
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &list_request)
    );
    let layout = w.app.layout_for(metrics);
    let list_end = tree(&mut w.app, &layout);
    assert!(contains(&list_end, "Check report 29"));
    assert!(contains(&list_end, "Approve task"));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDetails));
    let task_node = list_end
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Review task")
                && node.description() == Some("Check report 29. To reviewer · Awaiting approval")
        })
        .unwrap()
        .0;
    let focus_request = ActionRequest {
        action: AccessAction::Focus,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: task_node,
    };
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &focus_request)
    );
    let layout = w.app.layout_for(metrics);
    let list_start = ActionRequest {
        data: Some(ActionData::NumericValue(0.)),
        ..list_request
    };
    assert!(w.app.handle_agent_board_accessibility(&layout, &list_start));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::Toggle));
    w.app.activate_agent_board(Action::CloseDetails);
    let layout = w.app.layout_for(metrics);
    assert!(
        !w.app
            .handle_agent_board_accessibility(&layout, &details_request)
    );
}

#[test]
fn task_inspector_scrolls_long_briefs_and_keeps_back_visible() {
    use daedalus_ui::agent_board::{Appearance, Tab};
    use winit::event::MouseScrollDelta;
    let mut w = Workbench::new();
    let ws = workspace("Long task brief");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Review the deployment notes".into(),
        done_when: "Check each deployment note in the release log. ".repeat(35),
        artifacts: vec!["tests/report.txt".into()],
        claimed: false,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Default::default()
        },
    );
    for width in [440, 1200] {
        let metrics = ViewportMetrics {
            size: (width, 360).into(),
            scale_factor: 1.,
            cell: (8., 18.),
        };
        w.app.activate_agent_board(Action::TaskDetails(proposal.id));
        let top = w.app.layout_for(metrics).agent_board.unwrap();
        let back = |board: &daedalus_ui::agent_board::BoardLayout| {
            board
                .items
                .iter()
                .find(|item| item.action == Some(Action::CloseDetails))
                .unwrap()
                .rect
        };
        let scroll = top.inspector_scroll.as_ref().unwrap();
        assert!(scroll.max_offset > 0. && scroll.scrollbar.is_some());
        assert_eq!(scroll.offset, 0.);
        let prose = top
            .items
            .iter()
            .filter(|item| item.appearance == Appearance::BriefLine)
            .flat_map(|item| item.label.split_whitespace())
            .collect::<Vec<_>>();
        assert!(prose.contains(&"deployment"));
        assert!(
            prose.iter().all(|word| [
                "Goal",
                "Done",
                "when",
                "·",
                "Review",
                "the",
                "deployment",
                "notes",
                "Check",
                "each",
                "note",
                "in",
                "release",
                "log."
            ]
            .contains(word)),
            "{prose:?}"
        );
        if width == 440 {
            assert!(
                !top.items
                    .iter()
                    .any(|item| matches!(item.label.as_str(), "Previous" | "Next"))
            );
        }
        let tab = Action::Tab(Tab::Tasks);
        w.app.focus_agent_board(tab.clone());
        assert_eq!(top.list_scroll.is_none(), width == 440);
        assert!(w.app.scroll_agent_board_by_key(&top, &tab, NamedKey::End));
        let end = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(
            end.inspector_scroll.as_ref().unwrap().offset,
            if width == 440 { scroll.max_offset } else { 0. }
        );
        assert_eq!(w.app.state.agent_board.focused, Some(tab.clone()));
        assert!(w.app.scroll_agent_board_by_key(&end, &tab, NamedKey::Home));
        w.app.focus_agent_board(Action::CloseDetails);
        w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
        w.app.scroll_at(
            Some(metrics),
            MouseScrollDelta::PixelDelta((0., -6.).into()),
        );
        let partially_scrolled = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(
            partially_scrolled.inspector_scroll.as_ref().unwrap().offset,
            6.
        );
        assert_eq!(
            partially_scrolled
                .list_scroll
                .as_ref()
                .map(|scroll| scroll.offset),
            top.list_scroll.as_ref().map(|scroll| scroll.offset),
        );
        assert_eq!(back(&partially_scrolled), back(&top));
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1000.));
        let bottom = w.app.layout_for(metrics).agent_board.unwrap();
        let scrolled = bottom.inspector_scroll.as_ref().unwrap();
        assert_eq!(scrolled.offset, scrolled.max_offset);
        assert_eq!(
            bottom.list_scroll.as_ref().map(|scroll| scroll.offset),
            top.list_scroll.as_ref().map(|scroll| scroll.offset),
            "scrolling the inspector leaves the task list in place"
        );
        assert_eq!(back(&top), back(&bottom));
        assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDetails));
        assert!(
            bottom
                .items
                .iter()
                .any(|item| item.action == Some(Action::Approve(proposal.id)))
        );
        let (track, thumb) = scrolled.scrollbar.unwrap();
        let x = thumb.x + thumb.width / 2.;
        w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
        w.app.click_at(metrics);
        w.app.move_pointer(x, track.y + 1., Some(metrics));
        w.app.handle_left_mouse_up();
        let dragged = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(dragged.inspector_scroll.unwrap().offset, 0.);
        w.app.focus_agent_board(Action::Approve(proposal.id));
        let focused = w.app.layout_for(metrics).agent_board.unwrap();
        assert!(
            focused
                .items
                .iter()
                .any(|item| item.action == Some(Action::Approve(proposal.id)))
        );
        w.app.activate_agent_board(Action::CloseDetails);
        assert_eq!(
            w.app.state.agent_board.focused,
            Some(Action::TaskDetails(proposal.id))
        );
    }
}

#[test]
fn task_rows_expose_descriptions_for_identical_goals() {
    let mut w = Workbench::new();
    let ws = workspace("Duplicate task goals");
    let id = ws.id;
    let proposals = ["reviewer", "lead"].map(|to| Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: to.into(),
        goal: "Review deployment notes".into(),
        done_when: format!("Check {to} notes"),
        artifacts: Vec::new(),
        claimed: false,
    });
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            tasks: proposals.to_vec(),
            ..Default::default()
        },
    );
    for (width, height) in [(320, 900), (1100, 660)] {
        let layout = w.app.layout_for(ViewportMetrics {
            size: (width, height).into(),
            scale_factor: 1.,
            cell: (8., 18.),
        });
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            width as f32,
            height as f32,
            1.,
            &mut accessibility::TerminalControls::default(),
            None,
            Some(&layout),
        );
        let descriptions = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == accesskit::Role::Button
                    && node.label() == Some("Review deployment notes")
            })
            .map(|(_, node)| node.description())
            .collect::<Vec<_>>();
        assert_eq!(descriptions, [Some("To reviewer"), Some("To lead")]);
    }

    w.app
        .activate_agent_board(Action::TaskDetails(proposals[1].id));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "Done when · Check lead notes")
    );
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::TaskDetails(proposals[1].id))
    );
}

#[test]
fn task_filter_keeps_the_roster_collapsed_and_supports_keyboard_selection() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::Tab;
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Task filter");
    let id = ws.id;
    let names = (0..20)
        .map(|i| format!("worker-{i:02}"))
        .collect::<Vec<_>>();
    let participants = names
        .iter()
        .enumerate()
        .map(|(index, name)| Participant {
            name: name.clone(),
            pane: PaneId::new(),
            online: index == 0,
        })
        .collect();
    let board = Board {
        participants,
        tasks: vec![Task {
            id: uuid::Uuid::new_v4(),
            from: names[0].clone(),
            to: names.last().unwrap().clone(),
            goal: "Collect the build output".into(),
            done_when: "Output is recorded".into(),
            artifacts: vec![],
            claimed: false,
        }],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(440, 520),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let items = |w: &Workbench| w.app.layout_for(metrics).agent_board.unwrap().items;
    let collapsed = items(&w);
    let filter = collapsed
        .iter()
        .find(|item| item.action == Some(Action::TaskFilter))
        .unwrap();
    assert_eq!(filter.label, "Standalone tasks for · All participants");
    assert_eq!(filter.rect.height, 34.);
    assert_eq!(filter.rect.width, 316.);
    assert!(
        !collapsed
            .iter()
            .any(|item| matches!(item.action, Some(Action::Filter(_))))
    );

    w.app.activate_agent_board(Action::TaskFilter);
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        440.,
        520.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus
            && node.label() == Some("Standalone tasks for · All participants")
            && node.is_expanded() == Some(true)
    }));
    for _ in 0..=names.len() {
        assert!(
            w.app
                .agent_board_key(&Key::Named(NamedKey::ArrowDown), None, false)
        );
    }
    let last = Action::Filter(names.last().cloned());
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&last));
    assert!(
        items(&w)
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    assert_eq!(w.app.state.agent_board.filter.as_ref(), names.last());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));
    assert!(!w.app.state.agent_board.task_filter_open);

    w.app.activate_agent_board(Action::TaskFilter);
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
    assert!(!w.app.state.agent_board.task_filter_open);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));
    assert_eq!(w.app.state.agent_board.filter.as_ref(), names.last());
    assert!(w.idle(), "the filter uses the current snapshot");

    let mut snapshot = w.app.state.agent_board.snapshot.clone().unwrap();
    snapshot.tasks.push(Task {
        id: uuid::Uuid::new_v4(),
        from: names[0].clone(),
        to: names.last().unwrap().clone(),
        goal: "Keep focus in the task list".into(),
        done_when: "The next control is usable".into(),
        artifacts: vec![],
        claimed: false,
    });
    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(snapshot.clone()));
    w.app
        .focus_agent_board(Action::TaskDetails(snapshot.tasks[0].id));
    w.app
        .poll_agent_board(Instant::now() + std::time::Duration::from_secs(5));
    let ticket = board_request(&w, id, Request::Board);
    snapshot.tasks.clear();
    board_reply(&mut w, id, ticket, Ok(snapshot));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));

    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert!(w.app.state.agent_board.filter.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
}

#[test]
fn keyboard_focus_recovers_when_the_last_approval_disappears() {
    use daedalus_ui::agent_board::Tab;
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Approval count focus");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![Task {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                to: "reviewer".into(),
                goal: "Review readiness".into(),
                done_when: "Checks pass".into(),
                artifacts: vec![],
                claimed: false,
            }],
            ..Default::default()
        },
    );
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| { item.action == Some(Action::FocusApprovals) })
    );
    w.app.focus_agent_board(Action::FocusApprovals);
    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));

    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
    w.app
        .agent_board_key(&Key::Named(NamedKey::Enter), None, false);
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
}

#[test]
fn task_inspector_returns_focus_and_announces_successful_approval() {
    use accesskit::{Live, Role};
    use daedalus_ui::agent_board::{Tab, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Task review");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review readiness".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    let mut proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            goal: format!("Earlier proposal {index}"),
            ..proposal.clone()
        })
        .collect::<Vec<_>>();
    proposals.push(proposal.clone());
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: proposals.clone(),
            ..Default::default()
        },
    );
    let review = layout(&w.app.state, Rect::new(0., 0., 440., 560.), 1.)
        .list_scroll
        .unwrap()
        .actions
        .into_iter()
        .find(
            |action| matches!(action, Action::Attention(target) if target.opens_task(proposal.id)),
        )
        .unwrap();
    w.app.activate_agent_board(review.clone());
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&review));
    let compact = layout(&w.app.state, Rect::new(0., 0., 440., 560.), 1.);
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&review))
    );

    w.app.activate_agent_board(review);
    w.app.activate_agent_board(Action::Approve(proposal.id));
    let ticket = board_request(&w, id, Request::Approve { task: proposal.id });
    proposals.pop();
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            proposals,
            tasks: vec![proposal.clone()],
            ..Default::default()
        }),
    );
    assert!(w.app.state.agent_board.details.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        w.app.state.agent_board.first_task_approval()
    );
    let layout = w.app.layout_for(ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(440, 560),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        440.,
        560.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Status
                && node.live() == Some(Live::Polite)
                && node.label() == Some("Task approved."))
    );
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus
            && node.label() == Some("Review task")
            && node.description() == Some("Earlier proposal 0. To builder · Awaiting approval")
    }));

    w.app.activate_agent_board(Action::TaskDetails(proposal.id));
    w.app.activate_agent_board(Action::CheckBoard);
    let refresh = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, refresh, Ok(Board::default()));
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Tab(Tab::Tasks))
    );
}

#[test]
fn offline_task_inspector_explains_reconnect_and_retires_stale_redispatch() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::layout;
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Offline review");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Verify the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: true,
    };
    let mut snapshot = Board {
        orchestrator: Some("lead".into()),
        participants: vec![
            Participant {
                name: "lead".into(),
                pane: ws.panes[0].id,
                online: true,
            },
            Participant {
                name: "builder".into(),
                pane: PaneId::new(),
                online: false,
            },
        ],
        tasks: vec![task.clone()],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    let render = |w: &Workbench| layout(&w.app.state, Rect::new(0., 0., 1200., 760.), 1.);
    assert!(
        render(&w)
            .items
            .iter()
            .any(|item| item.label.contains("recipient is offline"))
    );

    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: true,
    });
    let confirm = Action::CancelTask {
        task: task.id,
        redispatch: true,
    };
    assert!(
        render(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&confirm))
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let refresh = board_request(&w, id, Request::Board);
    snapshot.participants[1].online = true;
    board_reply(&mut w, id, refresh, Ok(snapshot));
    let inspector = render(&w);
    assert!(
        inspector
            .items
            .iter()
            .any(|item| item.label.contains("participant reconnected"))
    );
    assert!(
        !inspector
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&confirm))
    );
    w.app.activate_agent_board(confirm);
    assert!(w.idle());
}

#[test]
fn compact_accessible_dispatch_shows_its_validation_error() {
    use accesskit::{Action as AccessAction, ActionRequest, Live, Role, TreeId};
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::EditorKind;

    let mut w = Workbench::new();
    let ws = workspace("Compact dispatch");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: ["lead", "builder"]
                .into_iter()
                .map(|name| Participant {
                    name: name.into(),
                    pane: PaneId::new(),
                    online: true,
                })
                .collect(),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    assert!(matches!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(_, _))
    ));

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(820, 300),
        scale_factor: 2.,
        cell: (16., 36.),
    };
    let layout = w.app.layout_for(metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        820.,
        300.,
        2.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (submit, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Propose task") && node.supports_action(AccessAction::Click)
        })
        .unwrap();
    let request = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: *submit,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    assert!(w.idle(), "invalid drafts stay local");
    let layout = w.app.layout_for(metrics);
    assert!(
        layout
            .agent_board
            .as_ref()
            .unwrap()
            .items
            .iter()
            .any(|item| item.label == "Enter goal."),
        "the validation error is visible even when Recipient previously held focus"
    );
    let updated = accessibility::workbench_tree_with_layout(
        &w.app.state,
        820.,
        300.,
        2.,
        &mut controls,
        None,
        Some(&layout),
    );
    assert_eq!(updated.focus, *submit);
    let feedback: Vec<_> = updated
        .nodes
        .iter()
        .filter_map(|(_, node)| (node.label() == Some("Enter goal.")).then_some(node))
        .collect();
    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].role(), Role::Alert);
    assert_eq!(feedback[0].live(), Some(Live::Assertive));

    let footer = layout.agent_board.as_ref().unwrap().editor_footer.unwrap();
    let theme = daedalus_ui::theme::Theme::dark();
    let (quads, _) = daedalus_ui::renderer::collect_quads(
        &w.app.state,
        &layout,
        &theme,
        820.,
        300.,
        2.,
        metrics.cell,
    );
    assert!(quads.iter().any(|quad| {
        quad.rect == [footer.x, footer.y, footer.width, 2.]
            && quad.color == theme.border_unfocused.to_array()
    }));
}

#[test]
fn the_short_scaled_report_form_exposes_every_control_within_its_board() {
    use daedalus_ui::agent_board::{EditorKind, Field, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Scaled report");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".repeat(8),
        done_when: "Checks pass".into(),
        artifacts: vec!["report".into()],
        claimed: true,
    };
    w.app
        .state
        .set_workspaces(vec![ws, workspace("Another workspace")]);
    w.app.state.select_workspace(id);
    show_board(
        &mut w,
        id,
        Board {
            tasks: vec![task.clone()],
            ..Default::default()
        },
    );
    w.app.activate_agent_board(Action::Edit(EditorKind::Finish {
        name: task.to,
        task: task.id,
    }));
    use accesskit::{Role, Toggled};
    use daedalus_proto::agent_bus::Outcome;

    let wide_metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1100, 800),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let wide_layout = w.app.layout_for(wide_metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1100.,
        800.,
        1.,
        &mut controls,
        None,
        Some(&wide_layout),
    );
    let (_, group) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::RadioGroup && node.label() == Some("Outcome"))
        .expect("a single accessible Outcome group");
    let radios: Vec<_> = group
        .children()
        .iter()
        .map(|id| {
            tree.nodes
                .iter()
                .find(|(node_id, _)| node_id == id)
                .unwrap()
        })
        .map(|(_, node)| (node.role(), node.label(), node.toggled()))
        .collect();
    assert_eq!(
        radios,
        [
            (Role::RadioButton, Some("Completed"), Some(Toggled::True)),
            (Role::RadioButton, Some("Blocked"), Some(Toggled::False)),
        ]
    );
    w.app
        .focus_agent_board(Action::SetOutcome(Outcome::Completed));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::ArrowRight), None, false)
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::SetOutcome(Outcome::Blocked))
    );
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().outcome,
        Outcome::Blocked
    );
    assert!(w.idle(), "changing the selection stays in the draft");

    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let bounds = Rect::new(0., 0., 820., 300.);
    let first = layout(&w.app.state, bounds, 2.);
    assert!(first.list_scroll.as_ref().unwrap().scrollbar.is_some());
    assert!(
        first
            .items
            .iter()
            .any(|item| item.action == Some(Action::WorkspacePicker))
    );
    let action_bounds = |layout: &daedalus_ui::agent_board::BoardLayout, action| {
        layout
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
    };
    assert!(
        first.items.iter().any(|item| {
            item.action == Some(Action::Submit) && item.label == "Save task outcome"
        })
    );
    assert!(first.items.iter().any(|item| item.label == "Report result"));
    let submit = action_bounds(&first, Action::Submit);
    let cancel = action_bounds(&first, Action::CancelEdit);
    assert!(cancel.width < submit.width && cancel.right() <= submit.x);
    let footer = first.editor_footer.unwrap();
    assert!(footer.y <= submit.y && footer.y <= cancel.y);
    assert!(footer.bottom() >= submit.bottom() && footer.bottom() <= bounds.bottom());
    let mut reached = Vec::new();
    w.app.focus_agent_board(Action::CancelEdit);
    loop {
        let current = layout(&w.app.state, bounds, 2.);
        let scroll = current.list_scroll.as_ref().unwrap();
        assert_eq!(action_bounds(&current, Action::Submit), submit);
        assert_eq!(action_bounds(&current, Action::CancelEdit), cancel);
        assert_eq!(current.editor_footer, Some(footer));
        for item in current.items {
            if !matches!(item.action, Some(Action::Submit | Action::CancelEdit)) {
                assert!(item.visible_rect().bottom() <= footer.y);
            }
            assert!(item.visible_rect().bottom() <= bounds.bottom());
            reached.extend(item.action);
        }
        if scroll.offset >= scroll.max_offset {
            break;
        }
        w.app.state.agent_board.list_offset = scroll.offset + scroll.page_step();
    }
    assert!(reached.contains(&Action::Field(Field::Result, session)));
    assert!(reached.contains(&Action::SetOutcome(
        daedalus_proto::agent_bus::Outcome::Blocked
    )));
    assert!(reached.contains(&Action::Submit));
    w.app.state.agent_board.list_offset = 0.;
    w.app.activate_agent_board(Action::Submit);
    let invalid = layout(&w.app.state, bounds, 2.);
    assert!(
        invalid
            .items
            .iter()
            .any(|item| item.label.contains("result"))
    );
}

#[test]
fn agent_board_list_scrolls_and_keyboard_focus_reveals_offscreen_tasks() {
    use daedalus_ui::agent_board::is_visible;

    let mut w = Workbench::new();
    let ws = workspace("Board scrolling");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review change {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
        })
        .collect();
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (820, 300).into(),
        scale_factor: 2.,
        cell: (16., 36.),
    };
    let first = w.app.layout_for(metrics).agent_board.unwrap();
    let scroll = first.list_scroll.as_ref().unwrap();
    assert!(scroll.max_offset > 32.);
    let last = scroll
        .actions
        .iter()
        .rev()
        .find(|action| matches!(action, Action::Attention(_)))
        .unwrap()
        .clone();
    assert!(
        !first
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    w.app.focus_agent_board(last.clone());
    let focused = w.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        focused
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    assert!(focused.list_scroll.as_ref().unwrap().offset > scroll.offset);

    use winit::event::MouseScrollDelta;
    w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
    for (delta, expected) in [(1000., 0.), (-1000., scroll.max_offset)] {
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., delta));
        let landed = w.app.layout_for(metrics).agent_board.unwrap();
        assert!(is_visible(&w.app.state));
        assert_eq!(landed.list_scroll.as_ref().unwrap().offset, expected);
        assert!(landed.list_scroll.as_ref().unwrap().scrollbar.is_some());
        assert!(
            !landed
                .items
                .iter()
                .any(|item| matches!(item.label.as_str(), "Previous" | "Next"))
        );
        assert!(landed.items.iter().any(|item| item.action.is_some() && item.action == w.app.state.agent_board.focused));
    }
}

#[test]
fn agent_board_list_moves_on_a_subrow_trackpad_delta() {
    use winit::event::MouseScrollDelta;

    let mut w = Workbench::new();
    let ws = workspace("Board trackpad scrolling");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review change {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
        })
        .collect();
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (1200, 500).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    let start = w.app.layout_for(metrics).agent_board.unwrap();
    let scroll = start.list_scroll.as_ref().unwrap();
    assert!(scroll.scrollbar.is_some());
    let action = start
        .items
        .iter()
        .filter(|item| item.rect.y >= scroll.viewport.y + 6.)
        .filter_map(|item| item.action.as_ref())
        .find(|action| scroll.actions.contains(action))
        .unwrap()
        .clone();
    let action_top = |board: &daedalus_ui::agent_board::BoardLayout| {
        board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
            .y
    };
    w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -6.).into()),
    );
    let moved = w.app.layout_for(metrics).agent_board.unwrap();
    assert_eq!(action_top(&moved), action_top(&start) - 6.);

    let distance = action_top(&start) - scroll.viewport.y;
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -f64::from(distance)).into()),
    );
    let clipped = w.app.layout_for(metrics).agent_board.unwrap();
    let item = clipped
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&action))
        .unwrap();
    let visible = item.visible_rect();
    let x = visible.x + visible.width / 2.;
    assert_eq!(item.rect.y, scroll.viewport.y - 6.);
    assert_eq!(visible.y, scroll.viewport.y);
    assert_ne!(
        clipped
            .action_at(x, visible.y - 3.)
            .and_then(|item| item.action.as_ref()),
        Some(&action)
    );
    assert_eq!(
        clipped
            .action_at(x, visible.y + 3.)
            .and_then(|item| item.action.as_ref()),
        Some(&action)
    );
}

#[test]
fn a_retained_outcome_without_its_brief_can_seed_an_editable_follow_up() {
    use daedalus_proto::agent_bus::{Event, EventKind, Outcome};
    use daedalus_ui::agent_board::{Appearance, Field, Tab};

    let mut w = Workbench::new();
    let ws = workspace("Retained history");
    let id = ws.id;
    let task_id = uuid::Uuid::new_v4();
    let result = "Waiting for a decision\n\nKeep the investigation open.";
    w.app.state.set_workspaces(vec![ws]);
    let snapshot = Board {
        recent: vec![Event {
            sequence: 600,
            kind: EventKind::TaskFinished {
                task: task_id,
                name: "builder".into(),
                outcome: Outcome::Blocked,
                result: result.into(),
            },
        }],
        ..Default::default()
    };
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::Tab(Tab::Activity));
    let ticket = board_request(&w, id, Request::Timeline { after: 0 });
    let page = daedalus_proto::agent_bus::EventPage {
        cursor: 600,
        gap: true,
        events: snapshot.recent.clone(),
    };
    board_detail(
        &mut w,
        id,
        ticket,
        daedalus_proto::agent_bus::Reply::Timeline { page },
    );
    board_reply(&mut w, id, ticket, Ok(snapshot));
    w.app.activate_agent_board(Action::ResultDetails(600));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label.contains(&task_id.to_string()))
    );
    let layout = daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1100., 780.),
        1.,
    );
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.action == Some(Action::ResultDetails(600))
                && item.appearance == Appearance::Selected)
    );
    let body: Vec<_> = layout
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::ResultBody)
        .collect();
    let [first, second] = body.as_slice() else {
        panic!("expected two visible result lines");
    };
    assert_eq!(first.label, "Waiting for a decision");
    assert_eq!(second.label, "Keep the investigation open.");
    assert_eq!(second.rect.y - first.rect.y, 2. * first.rect.height);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ResultDetails(600))
    );
    w.app.activate_agent_board(Action::ResultDetails(600));
    w.app.activate_agent_board(Action::FollowUp(600));
    let editor = w.app.state.agent_board.editor.as_mut().unwrap();
    assert_eq!(editor.context.as_deref(), Some(result));
    assert!(editor.value(Field::Goal).is_empty());
    editor.set_value(Field::Goal, "Resolve dependency".into());
    assert_eq!(editor.value(Field::Goal), "Resolve dependency");
}

#[test]
fn managed_goal_submission_preserves_the_selected_team_and_goal_id_on_retry() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_bus::Participant;
    use daedalus_proto::agent_plan::{self, Command};
    use daedalus_ui::agent_board::{Field, PlanAction};

    let mut w = Workbench::new();
    let ws = workspace("Managed goal");
    let id = ws.id;
    let other = workspace("Another workspace");
    let other_id = other.id;
    w.app.state.set_workspaces(vec![ws, other]);
    w.app.state.agent_board.plans_supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentPlan {
        ticket,
        request: ActionRequest::AgentPlanGet { workspace_id },
        ..
    } = w.command()
    else {
        panic!("opening the board should read the typed plan snapshot");
    };
    assert_eq!(workspace_id, id);

    let participant = |name: &str, online| Participant {
        name: name.into(),
        pane: PaneId::new(),
        online,
    };
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(agent_plan::Board {
            lead: Some("lead".into()),
            participants: vec![
                participant("lead", true),
                participant("builder", true),
                participant("offline", false),
            ],
            ..Default::default()
        })),
    });
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| { item.action == Some(Action::Plan(PlanAction::NewGoal)) })
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::NewGoal));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Field(Field::Goal, session))
    );
    w.app.commit_text("Deliver patch".into());
    w.app
        .activate_agent_board(Action::Plan(PlanAction::ToggleTeammate(
            session,
            "offline".into(),
        )));
    w.app.activate_agent_board(Action::Submit);

    let UiCommand::AgentPlan {
        ticket,
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
        ..
    } = w.command()
    else {
        panic!("submitting a goal should use the typed plan action");
    };
    assert_eq!(workspace_id, id);
    let Command::Create {
        goal, lead, team, ..
    } = &command
    else {
        panic!("expected the create command");
    };
    assert_eq!(goal, "Deliver patch");
    assert_eq!(lead, "lead");
    assert_eq!(team, &["builder"]);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Request interrupted.".into())),
    });
    w.app.activate_agent_board(Action::Submit);
    let UiCommand::AgentPlan {
        request: ActionRequest::AgentPlanApply { command: retry, .. },
        scope,
        ..
    } = w.command()
    else {
        panic!("retry should resubmit the same goal directly");
    };
    assert_eq!(command, retry);
    assert!(scope.is_current());
    w.app.state.select_workspace(other_id);
    assert!(!scope.is_current());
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
    }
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
        .find(|item| item.label == "Require approval")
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
        Action::Request(Request::Leave {
            name: "builder".into(),
        }),
    ];
    for (width, columns) in [(320., 2), (1120., 5)] {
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
        for (index, (item, action)) in controls.iter().zip(&actions).enumerate() {
            assert_eq!(item.action.as_ref(), Some(action));
            assert!(
                (140. ..=152.).contains(&item.rect.width),
                "{} width: {}",
                item.label,
                item.rect.width
            );
            let row = index / columns;
            assert_eq!(item.rect.y, controls[row * columns].rect.y);
            assert_eq!(item.rect.x, controls[index % columns].rect.x);
            if row > 0 {
                assert!(item.rect.y > controls[(row - 1) * columns].rect.y);
            }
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
                },
                Participant {
                    name: name.into(),
                    pane: daedalus_proto::PaneId::new(),
                    online: false,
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
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&leave))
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
            }],
            ..Default::default()
        };
        show_board(&mut w, id, roster.clone());
        w.app.state.agent_board.tab = Tab::Participants;
        let remove = Action::Request(Request::Leave {
            name: "builder".into(),
        });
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
fn managed_board_refreshes_after_a_stale_approval_without_approving_a_new_revision() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_plan::{self, Command, PlanStatus, TaskStatus};
    use daedalus_ui::agent_board::{PlanAction, PlanView};

    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    let id = start_managed_board(
        &mut w,
        workspace("Plan approval"),
        agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Plan(plan_id))));

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(500, 780),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let rendered = w.app.layout_for(metrics).agent_board.unwrap();
    let approval = Action::Plan(PlanAction::Approve {
        plan_id,
        revision: 2,
    });
    let control = rendered
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&approval))
        .unwrap()
        .rect;
    assert!(rendered.bounds.contains(control.x, control.y));
    w.app.pointer.painted_agent_board = Some((id, rendered));
    w.app.pointer.position = (control.x + 2., control.y + 2.);
    w.app.click_at(metrics);
    let UiCommand::AgentPlan {
        ticket,
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command:
                    Command::Approve {
                        plan_id: approved,
                        revision: 2,
                    },
            },
        ..
    } = w.command()
    else {
        panic!("approval must name the rendered proposal revision");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(approved, plan_id);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Revision changed to 3.".into())),
    });
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let UiCommand::AgentPlan {
        ticket: refresh,
        request: ActionRequest::AgentPlanGet { workspace_id },
        ..
    } = w.command()
    else {
        panic!("a stale approval must refresh the proposal");
    };
    assert_eq!(workspace_id, id);
    plan.revision = 3;
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket: refresh,
        result: Box::new(Ok(agent_plan::Board {
            active: Some(plan),
            ..Default::default()
        })),
    });

    assert!(rendered_board(&w).items.iter().any(|item| {
        item.action
            == Some(Action::Plan(PlanAction::Approve {
                plan_id,
                revision: 3,
            }))
    }));
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    w.app.activate_agent_board(approval);
    assert!(
        w.idle(),
        "an old keyboard or accessibility action cannot approve revision 3"
    );
    w.app.focus_agent_board(Action::Plan(PlanAction::Approve {
        plan_id,
        revision: 3,
    }));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    assert!(matches!(
        w.command(),
        UiCommand::AgentPlan {
            request: ActionRequest::AgentPlanApply {
                workspace_id,
                command: Command::Approve { plan_id: approved, revision: 3 },
            },
            ..
        } if workspace_id == id && approved == plan_id
    ));
}

#[test]
fn desktop_recovery_requires_writer_confirmation_and_preserves_the_attempt_id() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_bus::Participant;
    use daedalus_proto::agent_plan::{
        self, Artifact, ArtifactKind, Attempt, Command, PlanStatus, TaskResult, TaskStatus,
        WriteHold,
    };
    use daedalus_ui::agent_board::{EditorKind, PlanAction, PlanView};

    let mut w = Workbench::new();
    let ws = workspace("Interrupted writer");
    let pane = ws.panes[0].id;
    let mut plan = managed_plan(PlanStatus::Running, TaskStatus::Interrupted);
    let plan_id = plan.id;
    let attempt_id = uuid::Uuid::new_v4();
    plan.tasks[0].attempts.push(Attempt {
        id: attempt_id,
        assignee: "builder".into(),
        pane,
        outcome: None,
        result: Some(TaskResult {
            summary: "Patch available for a retry".into(),
            artifacts: vec![Artifact {
                kind: ArtifactKind::WorkspacePath,
                value: "src/lib.rs".into(),
            }],
        }),
    });
    let id = start_managed_board(
        &mut w,
        ws,
        agent_plan::Board {
            active: Some(plan),
            participants: vec![
                Participant {
                    name: "builder".into(),
                    pane,
                    online: false,
                },
                Participant {
                    name: "reviewer".into(),
                    pane: PaneId::new(),
                    online: false,
                },
                Participant {
                    name: "unselected".into(),
                    pane: PaneId::new(),
                    online: true,
                },
            ],
            write_holds: vec![WriteHold {
                pane,
                can_confirm: true,
            }],
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Overview)));
    assert!(
        rendered_board(&w).items.iter().all(|item| {
            item.action != Some(Action::Edit(EditorKind::ConfirmPlanStopped(pane)))
        })
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Task(
            plan_id,
            "patch".into(),
        ))));
    let layout = rendered_board(&w);
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.label.contains("src/lib.rs"))
    );
    let recovery = layout
        .items
        .iter()
        .find_map(|item| match &item.action {
            Some(action @ Action::Edit(EditorKind::RecoverPlan { .. })) => Some(action.clone()),
            _ => None,
        })
        .unwrap();
    w.app.activate_agent_board(recovery);
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let choices = rendered_board(&w);
    assert!(
        choices
            .items
            .iter()
            .all(|item| !item.label.contains("unselected"))
    );
    assert!(choices.items.iter().any(|item| {
        item.label.contains("reviewer")
            && item.label.contains("Offline")
            && item.action
                == Some(Action::Plan(PlanAction::SelectAssignee(
                    session,
                    Some("reviewer".into()),
                )))
    }));
    assert!(
        choices
            .items
            .iter()
            .all(|item| item.action != Some(Action::Submit))
    );
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle(), "writer recovery must wait for confirmation");
    w.app
        .activate_agent_board(Action::Plan(PlanAction::SelectAssignee(
            session,
            Some("reviewer".into()),
        )));
    w.app
        .activate_agent_board(Action::Plan(PlanAction::ConfirmStopped(session)));
    w.app.activate_agent_board(Action::Submit);
    let UiCommand::AgentPlan {
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
        ..
    } = w.command()
    else {
        panic!("recovery should send a typed plan command");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(
        command,
        Command::Recover {
            plan_id,
            task_id: "patch".into(),
            attempt_id,
            assignee: Some("reviewer".into()),
            confirm_stopped: true,
        }
    );
}

mod plans;

#[test]
fn submitted_standalone_board_editor_pauses_edits_until_failure() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Submitted standalone draft");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = Board {
        mode: ApprovalMode::RequireApproval,
        orchestrator: Some("lead".into()),
        participants: vec![Participant {
            name: "lead".into(),
            pane: daedalus_proto::PaneId::new(),
            online: true,
        }],
        ..Default::default()
    };
    show_board(&mut w, id, board.clone());
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    for (field, value) in [
        (Field::To, "lead"),
        (Field::DoneWhen, "Checks pass"),
        (Field::Goal, "Run checks"),
    ] {
        w.app
            .activate_agent_board(Action::SetField(field, session, value.into()));
    }
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    let UiCommand::AgentBoard {
        request: Request::Dispatch { goal, .. },
        ticket,
        ..
    } = w.command()
    else {
        panic!("expected standalone dispatch");
    };
    assert_eq!(goal, "Run checks");
    w.app.commit_text(" with newer text".into());
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.value(Field::Goal), "Run checks");
    w.app.activate_agent_board(Action::SetField(
        Field::Goal,
        session,
        "stale accessibility edit".into(),
    ));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Goal),
        "Run checks"
    );
    let pending = rendered_board(&w);
    assert!(
        pending
            .items
            .iter()
            .any(|item| item.action == Some(Action::CancelEdit))
    );
    assert!(
        !pending
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Field(..))))
    );

    board_reply(
        &mut w,
        id,
        ticket,
        Err("Could not complete dispatch".into()),
    );
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        session
    );
    w.app.activate_agent_board(Action::SetField(
        Field::Goal,
        session,
        "Retry these checks".into(),
    ));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Goal),
        "Retry these checks"
    );
    assert!(w.idle());
}
