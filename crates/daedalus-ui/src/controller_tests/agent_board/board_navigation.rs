use super::*;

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
fn workspace_terminal_focus_and_board_return_restores_the_task_and_filter_after_a_fresh_snapshot() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{self, Details};

    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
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
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let snapshot = Board {
        orchestrator: Some(name.into()),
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
