use super::*;

#[test]
fn clicked_links_follow_the_scrollback_view_and_remote_host_boundary() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::links::DetectedLink;
    let mut w = Workbench::new();
    let mut ws = workspace("links");
    ws.root_dir = w.root.path().into();
    let id = ws.panes[0].id;
    let role = ws.panes[0].role;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let row = |text: &str| GridRow {
        images: Vec::new(),
        row_index: 0,
        abs_row: 0,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: text
            .chars()
            .map(|ch| Cell {
                text: ch.to_string(),
                ..Default::default()
            })
            .collect(),
    };
    let path = w.root.path().join("source.rs");
    std::fs::write(&path, "").unwrap();
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.viewport_rows = vec![row("source.rs:42")];
    assert!(matches!(
        w.app.clicked_link(role, 0, 0),
        Some(DetectedLink::File { line: Some(42), .. })
    ));
    w.app.state.remote_host = Some("build-host".into());
    assert!(w.app.clicked_link(role, 0, 0).is_none());
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.scroll_offset = 10;
    pane.scrolled_rows = Some(vec![row("https://scrollback.example")]);
    assert_eq!(
        w.app.clicked_link(role, 4, 0),
        Some(DetectedLink::Url("https://scrollback.example".into()))
    );
    assert!(w.app.clicked_link(role, 0, 10).is_none());
}

#[test]
fn clicked_workspace_png_requests_preview_from_the_daemon() {
    use daedalus_proto::{Cell, GridRow};

    let mut w = Workbench::new();
    let ws = workspace("Image links");
    let workspace_id = ws.id;
    let pane_id = ws.panes[0].id;
    let role = ws.panes[0].role;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.remote_host = Some("build-host".into());
    let row = |index, text: &str| GridRow {
        images: Vec::new(),
        row_index: index,
        abs_row: u64::from(index),
        wraps: index == 0,
        wrap_column: (index == 0).then_some(8),
        links: vec![],
        cells: text
            .chars()
            .map(|ch| Cell {
                text: ch.to_string(),
                ..Cell::default()
            })
            .collect(),
    };
    w.app.state.panes.get_mut(&pane_id).unwrap().viewport_rows =
        vec![row(0, "reports/  "), row(1, "build.PNG")];
    w.app.open_clicked_link(role, 3, 1);
    assert!(matches!(w.command(), UiCommand::PreviewImage {
        workspace_id: workspace, pane_id: pane, path, ..
    } if workspace == workspace_id && pane == pane_id && path == "reports/build.PNG"));
}

#[test]
fn pointer_routes_header_sidebar_and_overlay_clicks_using_the_rendered_layout() {
    use daedalus_ui::layout::{
        Rect,
        overlays::{
            close_modal_cancel_rect, close_workspace_modal_rect, worktree_button_rects,
            worktree_modal_rect,
        },
        picker::choice_picker_layout,
        sidebar_workspace_close_rect,
    };
    use daedalus_ui::{sidebar_content::SidebarRow, state::AgentPickerChoice};
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let click = |app: &mut DaedalusApp, r: Rect| {
        app.handle_cursor_moved(r.x + r.width / 2., r.y + r.height / 2.);
        app.click_at(metrics);
    };
    let mut w = Workbench::new();
    let first = workspace("One");
    let mut second = workspace("Two");
    let runner = second.panes[2].id;
    second.panes[2].last_exit_code = Some(2);
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        first.clone(),
        second.clone(),
    ]));
    w.app.state.set_zoomed(false);
    let layout = w.app.layout_for(metrics);
    let list = layout.sidebar_content.as_ref().unwrap();
    let second_rect = list.rows[list.visible.clone()]
        .iter()
        .zip(&list.rects)
        .find_map(|(row, rect)| matches!(row, SidebarRow::Workspace(1)).then_some(*rect))
        .unwrap();
    click(&mut w.app, second_rect);
    w.app.handle_left_mouse_up();
    assert_eq!(w.app.state.active_workspace_id, Some(second.id));
    click(&mut w.app, sidebar_workspace_close_rect(second_rect, 1.));
    assert_eq!(w.app.state.close_modal.workspace_id, Some(second.id));
    click(
        &mut w.app,
        close_modal_cancel_rect(close_workspace_modal_rect(1440., 900., 1.), 1.),
    );
    assert!(!w.app.state.close_modal.open);
    click(&mut w.app, layout.failed_run_buttons[0].1);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    assert!(
        w.idle(),
        "a failure without a captured trace opens its terminal"
    );
    w.app
        .state
        .panes
        .get_mut(&runner)
        .unwrap()
        .summary
        .has_failure_trace = true;
    w.app.state.select_workspace(first.id);
    click(&mut w.app, layout.failed_run_buttons[0].1);
    assert_eq!(w.app.state.active_workspace_id, Some(second.id));
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    let UiCommand::InspectFailureTrace { pane_id, ticket } = w.command() else {
        panic!("clicking the failed run must read the selected Runner's trace");
    };
    assert_eq!(pane_id, runner);
    w.app.handle_daemon_event(UiEvent::RunnerFailureTrace {
        pane_id,
        ticket,
        result: Box::new(Ok(Some(daedalus_proto::FailureTrace {
            pane_id,
            exit_code: 2,
            command: None,
            cwd: None,
            output: "Failed checks".into(),
            captured_at_ms: 0,
            git_branch: None,
            git_diff_stat: None,
            runner_assignment: None,
        }))),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.dialog_title(), "Runner failure");
    let agent = second.panes[0].id;
    let original = w.app.state.panes[&agent].summary.status;
    w.app.state.panes.get_mut(&agent).unwrap().summary.status =
        PaneStatus::Exited { code: Some(0) };
    let tree = accessibility::workbench_tree(
        &w.app.state,
        1440.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
    );
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Status
            && node.label() == Some("Start an Agent to forward this failure.")
    }));
    w.app.state.panes.get_mut(&agent).unwrap().summary.status = original;
    assert_eq!(w.app.state.runner_report_recipient(), Ok(Some(agent)));
    w.app
        .handle_settings_action(daedalus_ui::settings::SettingsAction::Cancel);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    let returned = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1440.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&returned),
    );
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus && node.label() == Some("Inspect runner failure in Two")
    }));
    click(&mut w.app, layout.pane(PaneRole::Service).unwrap().viewport);
    assert_eq!(w.app.state.focused_role, PaneRole::Service);
    click(
        &mut w.app,
        layout.pane(PaneRole::Agent).unwrap().action_pill.unwrap(),
    );
    assert!(w.app.state.picker.open);
    let picker = choice_picker_layout(
        1440.,
        900.,
        1.,
        w.app.state.picker.choice_count(),
        w.app.state.picker.selected_index,
        false,
    );
    let index = w
        .app
        .state
        .picker
        .choices()
        .iter()
        .position(|choice| *choice == AgentPickerChoice::Preset(AgentPreset::ALL[0]))
        .unwrap();
    click(&mut w.app, picker.row(index));
    assert!(
        matches!(w.command(), UiCommand::AddAgent { workspace_id, preset, .. }
            if workspace_id == second.id && preset == AgentPreset::ALL[0])
    );
    click(&mut w.app, list.new_worktree);
    assert!(w.app.state.worktree_modal.open);
    click(
        &mut w.app,
        worktree_button_rects(worktree_modal_rect(1440., 900., 1.), 1.).0,
    );
    assert!(!w.app.state.worktree_modal.open);
    click(&mut w.app, list.new_workspace);
    assert!(w.app.state.workspace_form.open);
    use daedalus_ui::workspace_form;
    let form = &w.app.state.workspace_form;
    let cancel = form
        .controls(form.modal_rect(1440., 900., 1.))
        .into_iter()
        .find(|(control, _)| *control == workspace_form::Control::Cancel)
        .unwrap()
        .1;
    click(&mut w.app, cancel);
    assert!(!w.app.state.workspace_form.open);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let zoom = w.app.layout_for(metrics);
    let tab = zoom
        .named_tabs
        .iter()
        .find(|tab| tab.kind.session() == Some(runner))
        .unwrap();
    click(&mut w.app, tab.rect);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    let (_, close) = w.app.layout_for(metrics).close_tab.unwrap();
    click(&mut w.app, close);
    assert!(w.idle());
    let (_, [_, confirm]) = daedalus_ui::layout::overlays::confirmation_rects(1440., 900., 1.);
    click(&mut w.app, confirm);
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: id, .. } if id == runner)
    );
}

#[test]
fn keyboard_and_ime_route_unicode_to_the_active_editor_and_suppress_modal_confirm_repeats() {
    use daedalus_ui::{settings, setup_review, workspace_form};
    use winit::keyboard::KeyCode;
    let mut w = Workbench::new();
    let ws = workspace("input");
    let pane = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.commit_text("日本語".into());
    assert!(
        matches!(w.command(), UiCommand::SendTerminalText { pane_id, text } if pane_id == pane && text == "日本語")
    );
    w.app.commit_text("mixed\tinput".into());
    assert!(matches!(
        w.command(),
        UiCommand::SendInput { pane_id, data } if pane_id == pane && data == b"mixed\tinput"
    ));
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("a".into()),
        Some("a"),
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data} if pane_id == pane && data == b"a")
    );
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app.commit_text("état".into());
    assert!(matches!(w.command(), UiCommand::SearchPane { query, .. } if query == "état"));
    w.app.handle_ui_action(UiAction::SearchCancel);
    w.app.handle_ui_action(UiAction::ToggleAgentPicker);
    w.app.commit_text("ignored".into());
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::PickerCancel);
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    w.app.commit_text("étape".into());
    assert_eq!(w.app.state.worktree_modal.branch_input, "étape");
    w.app.handle_ui_action(UiAction::WorktreeModalCancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.commit_text("/projets/été".into());
    assert_eq!(
        w.app
            .state
            .workspace_form
            .value(workspace_form::Control::Folder),
        Some("/projets/été")
    );
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(!w.app.state.workspace_form.open);
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app.state.settings.set_focus(settings::Control::Name);
    w.app.commit_text("Vérifier".into());
    assert_eq!(
        w.app.state.settings.value(settings::Control::Name),
        Some("codexVérifier")
    );
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(!w.app.state.settings.open);
    w.app
        .state
        .setup_review
        .begin("review".into(), w.root.path().into(), inspection());
    w.app
        .state
        .setup_review
        .set_focus(setup_review::Control::Command(0));
    w.app.commit_text("agent".into());
    assert_eq!(w.app.state.setup_review.command(0), "agent");
    w.app
        .key_pressed(KeyCode::Tab.into(), &Key::Named(NamedKey::Tab), None, false);
    assert_ne!(
        w.app.state.setup_review.focus,
        setup_review::Control::Command(0)
    );
    w.app.handle_setup_action(SetupAction::Cancel);
    let mut failed = workspace("choices");
    failed.panes[2].has_failure_trace = true;
    let mut agent = failed.panes[0].clone();
    agent.id = PaneId::new();
    failed.panes.push(agent);
    let first_agent = failed.panes[0].id;
    w.app.handle_daemon_event(UiEvent::WorkspaceCreated(failed));
    w.app
        .activate_session(HitTarget::SelectSession(first_agent));
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    let old = w.app.state.failure_recipients().unwrap().selected;
    w.app.key_pressed(
        KeyCode::ArrowDown.into(),
        &Key::Named(NamedKey::ArrowDown),
        None,
        false,
    );
    assert_ne!(old, w.app.state.failure_recipients().unwrap().selected);
    w.app.key_pressed(
        KeyCode::ArrowUp.into(),
        &Key::Named(NamedKey::ArrowUp),
        None,
        false,
    );
    assert_eq!(old, w.app.state.failure_recipients().unwrap().selected);
    w.app.commit_text("ignored".into());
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
    assert!(matches!(
        w.command(),
        UiCommand::ForwardRunnerFailureToAgent { .. }
    ));
    assert!(w.app.state.failure_recipients().is_none());
}

#[test]
fn resize_retries_once_and_ignores_superseded_geometry() {
    use daedalus_ui::bridge::TerminalResizeOutcome;

    let mut w = Workbench::new();
    let ws = workspace("Sizing");
    let pane_id = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let mut metrics = ViewportMetrics {
        size: (900, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let failure = |ticket| UiEvent::TerminalResizeFinished {
        pane_id,
        ticket,
        outcome: TerminalResizeOutcome::Failed {
            retryable: true,
            message: "PTY resize refused".into(),
        },
    };
    let request = |w: &Workbench| {
        let UiCommand::ResizePane {
            pane_id: pane,
            cols,
            rows,
            ticket,
        } = w.command()
        else {
            panic!("expected a resize command");
        };
        assert_eq!(pane, pane_id);
        (ticket, (cols, rows))
    };

    w.app.resize_panes(&layout);
    let (first, target) = request(&w);
    w.app.resize_panes(&layout);
    assert!(w.idle());
    w.app.handle_daemon_event(failure(first));
    w.app.resize_panes(&layout);
    let (retry, retried) = request(&w);
    assert_ne!(first, retry);
    assert_eq!(retried, target);

    w.app.handle_daemon_event(failure(first));
    w.app.resize_panes(&layout);
    assert!(w.idle());
    w.app.handle_daemon_event(failure(retry));
    w.app.resize_panes(&layout);
    assert!(w.idle());

    metrics.size.height += 120;
    let newer = w.app.layout_for(metrics);
    w.app.resize_panes(&newer);
    let (old, old_target) = request(&w);
    metrics.size.height += 120;
    let latest = w.app.layout_for(metrics);
    w.app.resize_panes(&latest);
    assert!(w.idle());
    w.app.handle_daemon_event(failure(old));
    w.app.resize_panes(&latest);
    let (new, new_target) = request(&w);
    assert_ne!(new_target, old_target);
    w.app.handle_daemon_event(UiEvent::TerminalResizeFinished {
        pane_id,
        ticket: new,
        outcome: TerminalResizeOutcome::Confirmed,
    });
    w.app.resize_panes(&latest);
    assert!(w.idle());
}

#[test]
fn terminal_dimensions_retry_rejected_commands_and_drag_selection_uses_absolute_rows() {
    use daedalus_proto::{GridRow, GridSnapshot};
    use daedalus_ui::selection::{CellPos, Selection};
    let mut w = Workbench::new();
    let ws = workspace("sizing");
    let pane = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let agent = layout.pane(PaneRole::Agent).unwrap();
    let transport = w.app.bridge.take();
    w.app.resize_panes(&layout);
    assert!(w.app.resize_requests.is_empty());
    w.app.bridge = transport;
    w.app.resize_panes(&layout);
    assert!(
        matches!(w.command(), UiCommand::ResizePane { pane_id, rows, cols, ..}
            if pane_id == pane && (cols, rows) == (agent.cols, agent.rows))
    );
    w.app.resize_panes(&layout);
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: pane,
        seq: 1,
        cols: agent.cols,
        rows: agent.rows,
        cursor: Default::default(),
        history_generation: 0,
        scrollback_len: 50,
        rows_data: (0..agent.rows)
            .map(|row| GridRow {
                images: Vec::new(),
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
                row_index: row,
                abs_row: 50 + u64::from(row),
                cells: vec![],
            })
            .collect(),
    }));
    w.app.pointer.position = (agent.viewport.x + 8.5, agent.viewport.y + 1.);
    w.app.click_at(metrics);
    assert!(w.app.state.panes[&pane].selection.is_none());
    w.app.pointer.position = (agent.viewport.right() + 100., agent.viewport.y + 32.5);
    w.app.drag_selection(metrics);
    let expected = Selection::new(CellPos::new(1, 50), CellPos::new(agent.cols - 1, 52));
    assert_eq!(w.app.state.panes[&pane].selection, Some(expected));
    w.app.pointer.end_drag();
    w.app.pointer.position = (0., 0.);
    w.app.drag_selection(metrics);
    assert_eq!(w.app.state.panes[&pane].selection, Some(expected));
    w.app.handle_ui_action(UiAction::SendBytes(vec![b'x']));
    assert!(w.app.state.panes[&pane].selection.is_none());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(w.app.resize_requests.is_empty());
}

#[test]
fn terminal_mouse_reports_live_clicks_and_shift_preserves_selection() {
    use daedalus_proto::{
        GridDelta, GridRow, GridSnapshot, MouseTracking, ServerEvent, TerminalModes,
    };
    use daedalus_ui::selection::{CellPos, Selection};
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let ws = workspace("mouse");
    let pane = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let agent = layout.pane(PaneRole::Agent).unwrap();
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        terminal_modes: TerminalModes {
            mouse: MouseTracking::Button,
            sgr_mouse: true,
            ..TerminalModes::default()
        },
        activity: None,
        insight: None,
        pane_id: pane,
        seq: 1,
        cols: agent.cols,
        rows: agent.rows,
        cursor: Default::default(),
        history_generation: 0,
        scrollback_len: 0,
        rows_data: vec![GridRow {
            images: Vec::new(),
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
            row_index: 0,
            abs_row: 0,
            cells: vec![],
        }],
    }));
    w.app.pointer.position = (agent.viewport.x + 8.5, agent.viewport.y + 1.);
    w.app.click_at(metrics);
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
        if pane_id == pane && data == b"\x1b[<0;2;1M"));
    w.app.handle_left_mouse_up();
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
        if pane_id == pane && data == b"\x1b[<0;2;1m"));
    w.app
        .key_pressed(KeyCode::Tab.into(), &Key::Named(NamedKey::Tab), None, false);
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
        if pane_id == pane && data == b"\t"));

    w.app.modifiers = winit::keyboard::ModifiersState::SHIFT;
    w.app.click_at(metrics);
    w.app.pointer.position = (agent.viewport.x + 24.5, agent.viewport.y + 1.);
    w.app.drag_selection(metrics);
    w.app.handle_left_mouse_up();
    assert_eq!(
        w.app.state.panes[&pane].selection,
        Some(Selection::new(CellPos::new(1, 0), CellPos::new(3, 0)))
    );
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
            terminal_modes: TerminalModes::default(),
            activity: None,
            insight: None,
            pane_id: pane,
            seq: 2,
            cols: agent.cols,
            rows: agent.rows,
            cursor: Default::default(),
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: vec![],
        })));
    w.app.modifiers = winit::keyboard::ModifiersState::empty();
    w.app.pointer.position = (agent.viewport.x + 40.5, agent.viewport.y + 1.);
    w.app.click_at(metrics);
    w.app.pointer.position = (agent.viewport.x + 56.5, agent.viewport.y + 1.);
    w.app.drag_selection(metrics);
    w.app.handle_left_mouse_up();
    assert_eq!(
        w.app.state.panes[&pane].selection,
        Some(Selection::new(CellPos::new(5, 0), CellPos::new(7, 0)))
    );
    assert!(w.idle());
}

#[test]
fn daemon_activity_updates_the_visible_workspace_and_invalidates_a_search_when_history_resets() {
    use daedalus_proto::{
        ActivityCursor, ActivityEntry, ActivityKind, ActivityPage, AgentState, ExternalStatus,
        GridDelta, GridRow, ServerEvent, StatusLevel,
    };
    let mut w = Workbench::new();
    let ws = workspace("Activity");
    let id = ws.id;
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.focused = true;
    w.app.state.recap.focus(true);
    w.app.handle_daemon_event(UiEvent::JournalCapability(true));
    w.app.handle_daemon_event(UiEvent::AgentStateChanged {
        workspace_id: id,
        pane_id: agent,
        state: AgentState::Thinking,
    });
    assert_eq!(
        w.app.state.panes[&agent].summary.agent_state,
        Some(AgentState::Thinking)
    );
    let UiCommand::ReadActivity { token, .. } = w.app.history.request(Instant::now()).unwrap()
    else {
        panic!("expected initial read")
    };
    let page = ActivityPage {
        workspace_id: id,
        cursor: ActivityCursor { epoch: id, seq: 1 },
        gap: true,
        entries: vec![ActivityEntry {
            seq: 1,
            at_ms: 7,
            kind: ActivityKind::Git,
        }],
    };
    w.app.handle_daemon_event(UiEvent::ActivityRead {
        token: token + 1,
        page: page.clone(),
    });
    assert!(
        !w.app
            .state
            .recap
            .lines(id)
            .iter()
            .any(|s| s.contains("partial history"))
    );
    w.app
        .handle_daemon_event(UiEvent::ActivityRead { token, page });
    assert!(
        w.app
            .state
            .recap
            .lines(id)
            .iter()
            .any(|s| s.contains("partial history"))
    );
    w.app.history.presented();
    w.app.handle_daemon_event(UiEvent::WorkspaceRuntimeUpdated {
        workspace_id: id,
        bound_ports: vec![],
        containers: vec![],
        git_status: None,
        git_branch: Some("feature".into()),
    });
    assert_eq!(
        w.app
            .state
            .active_workspace()
            .unwrap()
            .git_branch
            .as_deref(),
        Some("feature")
    );
    let time = Instant::now() + Duration::from_secs(2);
    let UiCommand::ReadActivity { token, cursor, .. } = w.app.history.request(time).unwrap() else {
        panic!("expected activity refresh")
    };
    assert_eq!(cursor.unwrap().seq, 1);
    w.app
        .handle_daemon_event(UiEvent::ActivityReadFailed(token));
    assert!(w.app.history.request(Instant::now()).is_none());
    let UiCommand::ReadActivity { token, .. } = w
        .app
        .history
        .request(time + Duration::from_secs(10))
        .unwrap()
    else {
        panic!("expected retry")
    };
    w.app.handle_daemon_event(UiEvent::ActivityRead {
        token,
        page: ActivityPage {
            workspace_id: id,
            cursor: ActivityCursor { epoch: id, seq: 2 },
            gap: false,
            entries: vec![ActivityEntry {
                seq: 2,
                at_ms: 8,
                kind: ActivityKind::Git,
            }],
        },
    });
    w.app.history.presented();
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::ExternalStatusUpdated {
            workspace_id: id,
            status: ExternalStatus {
                pane_id: None,
                sequence: None,
                source: "CI".into(),
                level: StatusLevel::Warn,
                label: "Delayed".into(),
                detail: None,
                updated_at_ms: 8,
            },
        }));
    assert_eq!(
        w.app.state.active_workspace().unwrap().external_statuses[0].label,
        "Delayed"
    );
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app.handle_ui_action(UiAction::SearchText("agent".into()));
    let UiCommand::SearchPane { generation, .. } = w.command() else {
        panic!("expected search")
    };
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: agent,
            seq: 1,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            dirty_rows: vec![GridRow {
                images: Vec::new(),
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
                row_index: 0,
                abs_row: 0,
                cells: vec![],
            }],
            history_generation: 1,
            scrollback_len: Some(0),
        })));
    assert_eq!(w.app.state.panes[&agent].last_seq, 1);
    assert!(
        matches!(w.command(), UiCommand::SearchPane { generation: next, .. } if next != generation)
    );
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::ResyncRequired {
            pane_id: agent,
        }));
    assert!(matches!(w.command(), UiCommand::RecoverSnapshot { pane_id} if pane_id == agent));
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::CommandFinished {
            pane_id: runner,
            command: None,
            exit_code: 8,
            has_failure_trace: true,
        }));
    assert!(w.app.state.panes[&runner].summary.has_failure_trace);
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::PaneExited {
            pane_id: runner,
            exit_code: Some(8),
        }));
    assert_eq!(
        w.app.state.panes[&runner].summary.status,
        PaneStatus::Exited { code: Some(8) }
    );
}

#[test]
fn workspace_rail_scrollbar_drags_without_activating_a_workspace() {
    let metrics = ViewportMetrics {
        size: (1440, 600).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    let mut w = Workbench::new();
    let workspaces = (0..24)
        .map(|n| workspace(&format!("project-{n}")))
        .collect();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(workspaces));
    w.app.state.sidebar.override_panel = Some(true);
    let active = w.app.state.active_workspace_id;
    let pane = w.app.state.focused_pane_id();
    let layout = w.app.layout_for(metrics);
    let sidebar = layout.sidebar.unwrap();
    let list = layout.sidebar_content.unwrap();
    let gutter_x = sidebar.right() - 3. * metrics.scale_factor;
    let top = list.rects[0].y + 3. * metrics.scale_factor;

    w.app.move_pointer(gutter_x, top, Some(metrics));
    w.app.click_at(metrics);
    w.app
        .move_pointer(gutter_x, sidebar.bottom(), Some(metrics));
    assert_eq!(w.app.state.sidebar.scroll, list.max_scroll);
    assert!(list.max_scroll > 0.);
    w.app.handle_left_mouse_up();
    w.app.move_pointer(gutter_x, top, Some(metrics));
    assert_eq!(w.app.state.sidebar.scroll, list.max_scroll);

    w.app.click_at(metrics);
    assert_eq!(w.app.state.sidebar.scroll, 0.);
    w.app.handle_left_mouse_up();
    assert_eq!(w.app.state.active_workspace_id, active);
    assert_eq!(w.app.state.focused_pane_id(), pane);
    assert!(w.idle());
}

#[test]
fn overflowing_tall_workspace_cards_leave_creation_controls_reachable() {
    let metrics = ViewportMetrics {
        size: (1440, 1830).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let mut w = Workbench::new();
    let workspaces = (0..18)
        .map(|n| {
            let mut workspace = workspace(&format!("project-{n}"));
            workspace
                .external_statuses
                .push(daedalus_proto::ExternalStatus {
                    pane_id: None,
                    sequence: None,
                    source: "checks.build".into(),
                    label: "Ready".into(),
                    level: daedalus_proto::StatusLevel::Ok,
                    detail: Some("Build succeeded".into()),
                    updated_at_ms: 0,
                });
            workspace
        })
        .collect();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(workspaces));
    w.app.state.sidebar.override_panel = Some(true);
    let layout = w.app.layout_for(metrics);
    let rail = layout.sidebar_content.as_ref().unwrap();
    assert!(rail.max_scroll > 0.);
    for (bounds, target) in [
        (rail.new_workspace, HitTarget::SidebarNewWorkspace),
        (rail.new_worktree, HitTarget::SidebarNewWorktree),
    ] {
        assert!(bounds.y >= rail.viewport.bottom());
        assert_eq!(
            daedalus_ui::layout::hit_test(
                &layout,
                18,
                1.,
                8.,
                16.,
                bounds.x + bounds.width / 2.,
                bounds.y + bounds.height / 2.
            ),
            target
        );
    }
}

#[test]
fn wheel_gestures_target_hovered_panel_and_modal_without_scrolling_the_terminal_behind_it() {
    let metrics = ViewportMetrics {
        size: (1440, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let mut w = Workbench::new();
    let workspaces: Vec<_> = (0..24)
        .map(|n| workspace(&format!("project-{n}")))
        .collect();
    let pane = workspaces[0].panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(workspaces));
    let layout = w.app.layout_for(metrics);
    let sidebar = layout.sidebar.unwrap();
    w.app.pointer.position = (sidebar.x + 12., sidebar.y + 20.);
    let wheel = |app: &mut DaedalusApp, lines| {
        app.scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., lines))
    };
    wheel(&mut w.app, -1.);
    assert!(w.app.state.sidebar.scroll > 0.);
    assert!(w.idle());
    wheel(&mut w.app, 1.);
    assert_eq!(w.app.state.sidebar.scroll, 0.);
    let viewport = layout.pane(PaneRole::Agent).unwrap().viewport;
    w.app.pointer.position = (viewport.x + 3., viewport.y + 3.);
    wheel(&mut w.app, 1.);
    assert!(
        matches!(w.command(), UiCommand::RequestScrollback { pane_id, offset_from_bottom, .. }
            if pane_id == pane && offset_from_bottom>0)
    );
    let offset = w.app.state.panes[&pane].requested_scroll_offset;
    w.app.handle_ui_action(UiAction::ToggleAgentPicker);
    wheel(&mut w.app, 20.);
    assert_eq!(w.app.state.picker.selected_index, 0);
    wheel(&mut w.app, -20.);
    assert!(
        w.app
            .state
            .picker
            .is_custom_choice(w.app.state.picker.selected_index)
    );
    assert_eq!(w.app.state.panes[&pane].requested_scroll_offset, offset);
    w.app.handle_ui_action(UiAction::PickerCancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    wheel(&mut w.app, 1.);
    assert!(!w.app.wheel_scroll.has_target());
    assert!(w.idle());
}

#[test]
fn native_workspace_selection_disambiguates_names_restores_focus_and_rejects_stale_controls() {
    use accesskit::{Action, ActionRequest, TreeId};

    let mut w = Workbench::new();
    let mut first = workspace("Same name");
    first.root_dir = "/first".into();
    let selected_pane = first.panes[1].id;
    let mut second = workspace("Same name");
    second.root_dir = "/second".into();
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        first.clone(),
        second.clone(),
    ]));
    assert!(w.app.state.open_close_modal_for_workspace(second.id));
    assert_eq!(
        w.app.state.close_modal.workspace_name,
        "Same name · /second"
    );
    w.app.state.close_modal.close();
    w.app.state.select_workspace(first.id);
    w.app
        .state
        .select_session(first.id, PaneRole::Service, selected_pane);
    let tree =
        accessibility::workbench_tree(&w.app.state, 1200., 700., 1., &mut w.app.terminal_controls);
    let node = |path| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some(path))
            .unwrap()
            .0
    };
    let first_node = node("Same name · /first");
    let second_node = node("Same name · /second");
    let click = |target_node| ActionRequest {
        target_tree: TreeId::ROOT,
        target_node,
        action: Action::Click,
        data: None,
    };
    for (node, workspace) in [(second_node, second.id), (first_node, first.id)] {
        let action = accessibility::action(&w.app.state, &click(node), &w.app.terminal_controls)
            .expect("workspace action missing");
        w.app.handle_ui_action(action);
        assert_eq!(w.app.state.active_workspace_id, Some(workspace));
    }
    assert_eq!(w.app.state.focused_pane_id(), Some(selected_pane));
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![first]));
    assert!(
        accessibility::action(&w.app.state, &click(second_node), &w.app.terminal_controls)
            .is_none()
    );
}

#[test]
fn workspace_rail_moves_on_a_subrow_trackpad_delta() {
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    let mut w = Workbench::new();
    let workspaces = (0..20)
        .map(|n| workspace(&format!("project-{n}")))
        .collect();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(workspaces));
    w.app.state.sidebar.override_panel = Some(true);
    let initial = w.app.layout_for(metrics).sidebar_content.unwrap();
    let row = initial.rects[0];
    w.app.pointer.position = (row.x + 8., row.y + 32.);
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -12.).into()),
    );
    let layout = w.app.layout_for(metrics);
    let scrolled = layout.sidebar_content.as_ref().unwrap();
    assert_eq!(scrolled.visible.start, initial.visible.start);
    assert_eq!(scrolled.rects[0].y, row.y - 12.);
    let hit = |y| {
        daedalus_ui::layout::hit_test(&layout, 20, metrics.scale_factor, 12., 24., row.x + 8., y)
    };
    assert_ne!(
        hit(scrolled.rects[0].y + 3.),
        HitTarget::SidebarWorkspace(0)
    );
    assert_eq!(
        hit(scrolled.viewport.y + 3.),
        HitTarget::SidebarWorkspace(0)
    );
    assert!(w.idle());
}

#[test]
fn draggable_gutters_resize_terminal_cells_without_changing_focus() {
    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![workspace("pairing")]));
    w.app.state.set_zoomed(false);
    let focus = w.app.state.focused_pane_id();
    for (width, first, second, vertical) in [
        (1440, PaneRole::Agent, PaneRole::Service, true),
        (1440, PaneRole::Service, PaneRole::Runner, false),
        (480, PaneRole::Agent, PaneRole::Service, false),
        (480, PaneRole::Service, PaneRole::Runner, false),
    ] {
        let metrics = ViewportMetrics {
            size: (width, 900).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let layout = w.app.layout_for(metrics);
        let a = *layout.pane(first).unwrap();
        let b = layout.pane(second).unwrap().outer;
        let (x, y) = if vertical {
            ((a.outer.right() + b.x) * 0.5, b.y + b.height * 0.5)
        } else {
            (b.x + b.width * 0.5, (a.outer.bottom() + b.y) * 0.5)
        };
        w.app.handle_cursor_moved(x, y);
        w.app.click_at(metrics);
        if vertical {
            w.app.handle_cursor_moved(x + 60., y);
        } else {
            w.app.handle_cursor_moved(x, y + 50.);
        }
        let changed = *w.app.layout_for(metrics).pane(first).unwrap();
        assert!(if vertical {
            changed.cols > a.cols
        } else {
            changed.rows > a.rows
        });
        w.app.pointer.end_drag();
        w.app.handle_cursor_moved(x, y);
        assert_eq!(w.app.layout_for(metrics).pane(first).unwrap(), &changed);
        assert_eq!(w.app.state.focused_pane_id(), focus);
    }
}

#[test]
fn right_click_route() {
    use daedalus_proto::MouseTracking;
    use daedalus_ui::state::TerminalMenuAction;
    use daedalus_ui::view_preferences::ViewPreferences;
    use winit::keyboard::ModifiersState;

    let mut w = Workbench::new();
    let ws = workspace("mouse");
    let agent = ws.panes[0].id;
    let service = ws.panes[1].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.state.set_zoomed(false);
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let prefs = || {
        ViewPreferences::new(
            &w.root.path().join("profile"),
            &w.root.path().join("socket"),
        )
    };
    w.app.preferences = prefs();
    for (role, mouse, shift, menu) in [
        (PaneRole::Agent, MouseTracking::Off, false, true),
        (PaneRole::Agent, MouseTracking::Button, false, true),
        (PaneRole::Agent, MouseTracking::Button, false, false),
        (PaneRole::Agent, MouseTracking::Button, true, true),
        (PaneRole::Agent, MouseTracking::Off, false, true),
        (PaneRole::Service, MouseTracking::Button, false, true),
        (PaneRole::Agent, MouseTracking::Button, false, false),
    ] {
        let pane = if role == PaneRole::Agent {
            agent
        } else {
            service
        };
        let modes = &mut w.app.state.panes.get_mut(&pane).unwrap().terminal_modes;
        modes.mouse = mouse;
        modes.sgr_mouse = true;
        w.app.modifiers.set(ModifiersState::SHIFT, shift);
        let layout = w.app.layout_for(metrics);
        let rect = layout.pane(role).unwrap().viewport;
        w.app.pointer.position = (rect.x + 8.5, rect.y + 1.);
        w.app.right_click_at(metrics);
        assert_eq!(w.app.state.focused_pane_id(), Some(pane));
        assert_eq!(
            w.app.state.action_palette.is_terminal_actions_picker(),
            menu
        );
        if !menu {
            w.app.state.focus_clicked_pane(PaneRole::Service);
        }
        w.app.handle_right_mouse_up();
        if menu {
            w.app.state.action_palette.close();
            if pane == agent && mouse == MouseTracking::Button && !shift {
                w.app.confirm_terminal_menu_action(
                    pane,
                    w.app.state.terminal_navigation(),
                    TerminalMenuAction::RightClickProgram,
                );
                w.app.preferences = prefs();
                let other = ViewPreferences::new(
                    &w.root.path().join("other-profile"),
                    &w.root.path().join("socket"),
                );
                assert!(!other.right_click_program(agent));
            }
        } else {
            for expected in [b"\x1b[<2;2;1M", b"\x1b[<2;2;1m"] {
                assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
                    if pane_id == pane && data == expected));
            }
        }
        assert!(w.idle());
    }

    w.app.state.focus_clicked_pane(PaneRole::Agent);
    let pane = w.app.state.panes.get_mut(&agent).unwrap();
    pane.viewport_rows = vec![daedalus_proto::GridRow {
        images: vec![],
        row_index: 0,
        abs_row: 0,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: vec![daedalus_proto::Cell::default()],
    }];
    w.app.right_click_at(metrics);
    w.app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
    w.app.key_pressed(
        winit::keyboard::KeyCode::Space.into(),
        &Key::Named(NamedKey::Space),
        None,
        false,
    );
    assert!(w.app.state.panes[&agent].in_copy_mode());
    for expected in [b"\x1b[<2;2;1M", b"\x1b[<2;2;1m"] {
        assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
            if pane_id == agent && data == expected));
    }
    w.app.handle_right_mouse_up();
    assert!(w.idle());
    w.app.confirm_terminal_menu_action(
        agent,
        w.app.state.terminal_navigation(),
        TerminalMenuAction::RightClickMenu,
    );
    assert!(!prefs().right_click_program(agent));
}
