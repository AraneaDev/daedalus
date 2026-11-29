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
        !layout.panes.is_empty(),
        "wide boards keep the terminals visible"
    );
    let board = layout.agent_board.unwrap();
    let approve = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Approve(task.id)))
        .unwrap()
        .rect;
    workbench.app.pointer.painted_agent_board = Some((id, board));
    workbench.app.pointer.position = (approve.x + 2., approve.y + 2.);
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
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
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
    let (_, goal) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Goal"))
        .unwrap();
    assert_eq!(goal.role(), Role::TextInput);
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
    let submit = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Submit"))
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
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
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
    let node = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Goal"))
        .unwrap()
        .0;
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Run checks".into())),
        target_tree: TreeId::ROOT,
        target_node: node,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    w.app.activate_agent_board(Action::SetField(
        Field::DoneWhen,
        session,
        "Checks pass".into(),
    ));
    w.app.activate_agent_board(Action::Submit);
    assert!(
        matches!(w.command(), UiCommand::AgentBoard { request: Request::Dispatch { from, to, goal, done_when, .. }, .. } if from == "lead" && to == "builder" && goal == "Run checks" && done_when == "Checks pass")
    );
    assert_eq!(
        w.app.state.agent_board.snapshot.as_ref().unwrap().mode,
        ApprovalMode::RequireApproval
    );
}

#[test]
fn board_participant_controls_read_list_and_inbox_for_the_visible_workspace() {
    use daedalus_proto::agent_bus::{EventPage, Participant, Reply};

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
        participants: vec![Participant {
            name: "builder".into(),
            pane,
            online: true,
        }],
        ..Default::default()
    };
    w.app.receive_agent_board(id, ticket, Ok(board.clone()));

    click(&mut w.app, "Agents");
    click(&mut w.app, "Refresh participants");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::List,
    } = w.command()
    else {
        panic!("refreshing participants did not list the board");
    };
    assert_eq!(workspace_id, id);
    w.app.receive_agent_board(id, ticket, Ok(board.clone()));

    click(&mut w.app, "Inbox");
    click(&mut w.app, "Open inbox");
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Inbox { name, after },
    } = w.command()
    else {
        panic!("opening the participant inbox did not request its messages");
    };
    assert_eq!((workspace_id, name.as_str(), after), (id, "builder", 0));
    w.app.receive_agent_detail(
        id,
        ticket,
        Reply::Inbox {
            tasks: vec![],
            messages: EventPage {
                events: vec![],
                cursor: 12,
                gap: true,
            },
        },
    );
    w.app.receive_agent_board(id, ticket, Ok(board));
    click(&mut w.app, "Refresh inbox");
    assert!(matches!(
        w.command(),
        UiCommand::AgentBoard { workspace_id, request: Request::Inbox { name, after: 12 }, .. }
            if workspace_id == id && name == "builder"
    ));
}
