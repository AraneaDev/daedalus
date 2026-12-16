use super::*;

#[test]
fn image_preview_accepts_one_soft_wrapped_path_and_rejects_a_hard_break() {
    use daedalus_proto::{Cell, GridRow};

    let mut w = Workbench::new();
    let ws = workspace("Wrapped preview");
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index, wraps, text: &str| GridRow {
        images: Vec::new(),
        row_index: index,
        abs_row: u64::from(index) * 2,
        wraps,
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
    let view = w.app.state.panes.get_mut(&pane).unwrap();
    view.viewport_rows = vec![row(0, true, "reports/ima"), row(1, false, "ge.png   ")];
    assert_eq!(
        daedalus_ui::links::workspace_png_at(view.visible_rows(), 1, 0).as_deref(),
        Some("reports/image.png")
    );
    w.app.state.panes.get_mut(&pane).unwrap().viewport_rows[0].wraps = false;
    assert_eq!(
        daedalus_ui::links::workspace_png_at(w.app.state.panes[&pane].visible_rows(), 1, 0)
            .as_deref(),
        Some("ge.png")
    );
}

#[test]
fn terminal_activity_restores_title_and_only_marks_new_background_attention() {
    use daedalus_proto::{GridDelta, GridSnapshot, ServerEvent, types::TerminalActivity};
    let mut w = Workbench::new();
    let ws = workspace("Attention");
    let agent = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.state.session_names.insert(agent, "Reviewer".into());
    let activity = |seq, title: &str| {
        Some(TerminalActivity {
            title: title.into(),
            attention_seq: seq,
        })
    };
    let snapshot = GridSnapshot {
        terminal_modes: Default::default(),
        pane_id: agent,
        seq: 1,
        cols: 80,
        rows: 24,
        cursor: Default::default(),
        rows_data: vec![],
        history_generation: 0,
        scrollback_len: 0,
        insight: None,
        activity: activity(3, "◐ Claude Code"),
    };
    w.app
        .handle_daemon_event(UiEvent::Snapshot(snapshot.clone()));
    assert_eq!(w.app.state.panes[&agent].tab_indicator(false), Some('◐'));
    assert_eq!(w.app.state.panes[&agent].tab_indicator(true), Some('•'));
    assert_eq!(w.app.state.session_names[&agent], "Reviewer");
    let delta = |seq, attention| {
        UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
            terminal_modes: Default::default(),
            pane_id: agent,
            seq,
            activity: activity(attention, "✳ Claude Code"),
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            dirty_rows: vec![],
            history_generation: 0,
            scrollback_len: None,
            insight: None,
        }))
    };
    w.app.ui_config.notification_ping = true;
    w.app
        .state
        .panes
        .get_mut(&agent)
        .unwrap()
        .summary
        .agent_state = Some(daedalus_proto::AgentState::Thinking);
    w.app.handle_daemon_event(delta(2, 4));
    assert_eq!(w.app.state.panes[&agent].tab_indicator(false), Some('●'));
    w.app.focused = true;
    w.app.sync_history_visit();
    assert_eq!(w.app.state.panes[&agent].tab_indicator(false), None);
    w.app.focused = false;
    w.app.handle_daemon_event(delta(2, 4));
    w.app.handle_daemon_event(delta(3, 4));
    assert!(!w.app.state.panes[&agent].unread_attention);
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        seq: 6,
        activity: activity(6, "codex"),
        ..snapshot
    }));
    assert!(!w.app.state.panes[&agent].unread_attention);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_copy_with_no_selection_never_sends_terminal_input() {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut workbench = Workbench::new();
    let workspace = workspace("Windows clipboard");
    let pane_id = workspace.panes[0].id;
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.modifiers = ModifiersState::CONTROL;
    workbench.app.key_pressed(
        PhysicalKey::Code(KeyCode::KeyC),
        &Key::Character("c".into()),
        Some("\x03"),
        false,
    );
    assert!(workbench.idle());

    workbench.app.key_pressed(
        PhysicalKey::Code(KeyCode::Period),
        &Key::Character(".".into()),
        None,
        false,
    );
    assert!(matches!(
        workbench.command(),
        UiCommand::SendInput { pane_id: target, data } if target == pane_id && data == b"\x03"
    ));
}

#[test]
fn ime_commit_reaches_form_opened_by_native_action_with_recap_selected() {
    use accesskit::{Action, ActionRequest, TreeId};
    use daedalus_ui::{recap::RecapEntry, workspace_form::Control};

    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![workspace("Recap")]));
    w.app.state.recap.keyboard_row = Some(RecapEntry::from("Runner completed"));
    let tree =
        accessibility::workbench_tree(&w.app.state, 900., 600., 1., &mut w.app.terminal_controls);
    let node = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("New workspace"))
        .unwrap()
        .0;
    let request = ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: node,
        action: Action::Click,
        data: None,
    };
    let action = accessibility::action(&w.app.state, &request, &w.app.terminal_controls).unwrap();
    w.app.handle_ui_action(action);
    assert!(w.app.state.workspace_form.open);
    assert!(w.app.state.recap.keyboard_row.is_some());
    w.app.commit_text("日本語".into());
    assert!(
        w.app
            .state
            .workspace_form
            .value(Control::Folder)
            .unwrap()
            .contains("日本語"),
        "the active form lost committed Japanese text"
    );
}

#[test]
fn temporary_persistence_warning_clears_on_healthy_or_legacy_reconnect() {
    use daedalus_proto::PersistenceHealth::{Durable, TemporarySnapshotRejected};
    let mut w = Workbench::new();
    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(280, 600),
        scale_factor: 1.,
        cell: (8., 19.),
    };
    for health in [
        Some(TemporarySnapshotRejected),
        Some(Durable),
        Some(TemporarySnapshotRejected),
        None,
    ] {
        w.app.handle_daemon_event(UiEvent::Disconnected);
        w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
            persistence_health: health,
            home_dir: None,
            recent_projects: false,
            project_setups: false,
            agent_board: false,
        });
        w.app.handle_daemon_event(UiEvent::Connected);
        let layout = w.app.layout_for(metrics);
        assert_eq!(
            layout.persistence_notice.is_some(),
            health == Some(TemporarySnapshotRejected)
        );
        assert!(layout.banner.is_none());
        if let Some(notice) = layout.persistence_notice {
            assert!(notice.height > 25.);
            assert!(
                layout
                    .panes
                    .iter()
                    .all(|pane| pane.outer.y >= notice.bottom())
            );
        }
    }
}

#[test]
fn terminal_gestures_retire_when_the_screen_generation_or_tab_changes() {
    use daedalus_proto::{Cell, GridDelta, GridRow, ServerEvent};
    use daedalus_ui::selection::{CellPos, Selection};

    for screen_switch in [false, true] {
        let mut w = Workbench::new();
        let mut ws = workspace("Selection");
        let first = ws.panes[0].id;
        let other = PaneId::new();
        let mut new_agent = ws.panes[0].clone();
        new_agent.id = other;
        ws.panes.push(new_agent);
        let workspace = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .state
            .select_session(workspace, PaneRole::Agent, first);
        let row = |text: &str| GridRow {
            images: Vec::new(),
            row_index: 0,
            abs_row: 0,
            wraps: false,
            wrap_column: None,
            links: Vec::new(),
            cells: text
                .chars()
                .map(|ch| Cell {
                    text: ch.to_string(),
                    ..Default::default()
                })
                .collect(),
        };
        w.app
            .state
            .panes
            .get_mut(&first)
            .unwrap()
            .viewport_rows
            .push(row("old"));
        let metrics = ViewportMetrics {
            size: (960, 640).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let area = w
            .app
            .layout_for(metrics)
            .pane(PaneRole::Agent)
            .unwrap()
            .viewport;
        w.app.pointer.position = (area.x + 1., area.y + 1.);
        w.app.click_at(metrics);
        w.app.move_pointer(area.x + 9., area.y + 1., Some(metrics));
        let selection = Selection::new(CellPos::new(0, 0), CellPos::new(1, 0));
        assert_eq!(w.app.state.panes[&first].selection, Some(selection));

        if screen_switch {
            let pane = &w.app.state.panes[&first];
            w.app
                .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                    pane_id: first,
                    seq: 1,
                    cols: pane.summary.cols,
                    rows: pane.summary.rows,
                    cursor: Default::default(),
                    dirty_rows: vec![row("new")],
                    scrollback_len: Some(0),
                    history_generation: 1,
                    terminal_modes: Default::default(),
                    activity: None,
                    insight: None,
                })));
        } else {
            w.app.activate_session(HitTarget::SelectSession(other));
            assert_eq!(w.app.state.focused_pane_id(), Some(other));
        }
        w.app.move_pointer(area.x + 17., area.y + 1., Some(metrics));
        assert_eq!(
            w.app.state.panes[&first].selection,
            (!screen_switch).then_some(selection)
        );
        assert!(w.app.state.panes[&other].selection.is_none());
        if screen_switch {
            // The same physical click on the new screen begins a new gesture.
            w.app.pointer.position = (area.x + 1., area.y + 1.);
            w.app.click_at(metrics);
            assert!(w.app.state.panes[&first].selection.is_none());
        }
    }
}

#[test]
fn rejected_terminal_input_preserves_history_and_selection() {
    use daedalus_ui::selection::{CellPos, Selection};

    let mut w = Workbench::new();
    let ws = workspace("Disconnected terminal");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let selection = Selection::new(CellPos::new(1, 7), CellPos::new(6, 7));
    let view = w.app.state.panes.get_mut(&pane_id).unwrap();
    view.selection = Some(selection);
    view.scroll_offset = 7;
    view.requested_scroll_offset = 7;
    w.app.bridge = Some(Box::new(|_| false));
    w.app
        .handle_ui_action(UiAction::SendBytes(b"test".to_vec()));
    let view = &w.app.state.panes[&pane_id];
    assert_eq!((view.scroll_offset, view.selection), (7, Some(selection)));
    w.app.bridge = Some(Box::new(|_| true));
    w.app
        .handle_ui_action(UiAction::SendBytes(b"test".to_vec()));
    let view = &w.app.state.panes[&pane_id];
    assert_eq!((view.scroll_offset, view.selection), (0, None));
}

#[test]
fn vanished_recap_focus_does_not_consume_terminal_ime_or_keypresses() {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    let ws = workspace("Recap");
    let pane_id = ws.panes[0].id;
    let closed = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let row = daedalus_ui::recap::RecapEntry {
        pane: Some(closed),
        label: "Runner finished".into(),
    };
    w.app.state.recap.keyboard_row = Some(row.clone());
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: closed });
    w.app.commit_text("日本語".into());
    assert!(
        matches!(w.command(), UiCommand::SendTerminalText { pane_id: target, text }
        if target == pane_id && text == "日本語")
    );

    w.app.state.recap.keyboard_row = Some(row);
    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::KeyA),
        &Key::Character("a".into()),
        Some("a"),
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id: target, data }
        if target == pane_id && data == b"a")
    );
    assert!(w.app.state.recap.keyboard_row.is_none());
}

#[test]
fn painted_recap_activity_exposes_a_pane_action_to_accessibility() {
    use accesskit::{Action, ActionRequest, Role, TreeId};
    use daedalus_proto::{ActivityCursor, ActivityEntry, ActivityKind, ActivityPage};

    let mut w = Workbench::new();
    let ws = workspace("Recap activity");
    let workspace_id = ws.id;
    let pane_id = ws.panes[2].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.recap.select(Some(workspace_id));
    w.app.state.recap.focus(true);
    w.app.state.recap.journal(
        &ActivityPage {
            workspace_id,
            cursor: ActivityCursor {
                epoch: workspace_id,
                seq: 2,
            },
            gap: false,
            entries: vec![
                ActivityEntry {
                    seq: 1,
                    at_ms: 1,
                    kind: ActivityKind::Command {
                        pane_id,
                        role: PaneRole::Runner,
                        exit_code: 1,
                    },
                },
                ActivityEntry {
                    seq: 2,
                    at_ms: 2,
                    kind: ActivityKind::Git,
                },
            ],
        },
        false,
        false,
        &w.app.state.panes,
    );
    let row = w
        .app
        .state
        .recap_rows(w.app.state.active_workspace().unwrap())
        .into_iter()
        .find(|row| row.pane == Some(pane_id))
        .unwrap();
    let (width, height, scale) = (1200., 800., 1.);
    w.app.state.set_zoomed(false);
    let layout = w.app.layout_for(ViewportMetrics {
        size: (width as u32, height as u32).into(),
        scale_factor: scale,
        cell: (8., 16.),
    });
    let divider = layout.dividers(scale)[0].divider;
    w.app.focus_divider(Some(divider));
    w.app.terminal_controls.register_recap(
        &w.app.state,
        &[(
            daedalus_ui::layout::Rect::new(5., 5., 200., 30.),
            row.clone(),
        )],
    );
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        width,
        height,
        scale,
        &mut w.app.terminal_controls,
        None,
        Some(&layout),
    );
    let (node_id, control) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(row.label.as_str()) && node.role() == Role::Button)
        .expect("actionable rendered recap row");
    let node_id = *node_id;
    assert_ne!(node_id, tree.focus);
    assert!(control.supports_action(Action::Click));
    assert!(
        tree.nodes
            .iter()
            .all(|(_, node)| node.label() != Some("Git state changed")
                || !node.supports_action(Action::Click))
    );
    let mut request = ActionRequest {
        target_tree: TreeId::ROOT,
        target_node: node_id,
        action: Action::Focus,
        data: None,
    };
    assert!(w.app.handle_recap_accessibility(&request));
    assert_eq!(w.app.state.focused_divider(), None);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        width,
        height,
        scale,
        &mut w.app.terminal_controls,
        None,
        Some(&layout),
    );
    assert_eq!(tree.focus, node_id);
    request.action = Action::Click;
    assert!(w.app.handle_recap_accessibility(&request));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane_id));
    w.app.state.remove_session(pane_id);
    assert!(!w.app.handle_recap_accessibility(&request));
}

#[test]
fn wheel_reports_live_terminal_cell_and_shift_keeps_native_history() {
    use daedalus_proto::MouseTracking;
    let mut w = Workbench::new();
    let workspace = workspace("Wheel reporting");
    let pane_id = workspace.panes[0].id;
    w.app.state.set_workspaces(vec![workspace]);
    let pane = w.app.state.panes.get_mut(&pane_id).unwrap();
    pane.terminal_modes.mouse = MouseTracking::Drag;
    pane.terminal_modes.sgr_mouse = true;
    pane.scrollback_len = 100;
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let viewport = w
        .app
        .layout_for(metrics)
        .pane(PaneRole::Agent)
        .unwrap()
        .viewport;
    w.app.pointer.position = (viewport.x + 18., viewport.y + 50.);
    let wheel = MouseScrollDelta::LineDelta(0., 1.);
    w.app.scroll_at(Some(metrics), wheel);
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id: id, data } if id == pane_id && data == b"\x1b[<64;3;4M")
    );
    assert!(w.app.state.panes[&pane_id].follows_live());
    w.app.modifiers = ModifiersState::SHIFT;
    w.app.scroll_at(Some(metrics), wheel);
    assert!(
        matches!(w.command(), UiCommand::RequestScrollback { pane_id: id, .. } if id == pane_id)
    );
}

#[test]
fn cursor_mode_changes_plain_navigation_at_the_focused_pane_only() {
    use winit::keyboard::KeyCode;
    let mut w = Workbench::new();
    let workspace = workspace("Cursor key modes");
    let agent = workspace.panes[0].id;
    let service = workspace.panes[1].id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app
        .state
        .panes
        .get_mut(&agent)
        .unwrap()
        .terminal_modes
        .application_cursor = true;
    for (code, key, expected) in [
        (KeyCode::ArrowUp, NamedKey::ArrowUp, b"\x1bOA"),
        (KeyCode::ArrowDown, NamedKey::ArrowDown, b"\x1bOB"),
        (KeyCode::ArrowRight, NamedKey::ArrowRight, b"\x1bOC"),
        (KeyCode::ArrowLeft, NamedKey::ArrowLeft, b"\x1bOD"),
        (KeyCode::Home, NamedKey::Home, b"\x1bOH"),
        (KeyCode::End, NamedKey::End, b"\x1bOF"),
    ] {
        w.app
            .key_pressed(code.into(), &Key::Named(key), None, false);
        assert!(
            matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == agent && data == expected)
        );
    }
    w.app.modifiers = ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::ArrowUp.into(),
        &Key::Named(NamedKey::ArrowUp),
        None,
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == agent && data == b"\x1b[1;2A")
    );
    w.app.modifiers = ModifiersState::empty();
    w.app.activate_session(HitTarget::SelectSession(service));
    w.app.key_pressed(
        KeyCode::ArrowUp.into(),
        &Key::Named(NamedKey::ArrowUp),
        None,
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == service && data == b"\x1b[A")
    );
}

#[test]
fn double_click_selects_the_wrapped_png_path_through_unused_padding() {
    use daedalus_proto::{Cell, GridRow};

    let mut w = Workbench::new();
    let ws = workspace("Wrapped word");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index, abs_row, text: &str, wrap_column: Option<u16>| GridRow {
        images: Vec::new(),
        row_index: index,
        abs_row,
        wraps: wrap_column.is_some(),
        wrap_column,
        links: vec![],
        cells: text
            .chars()
            .map(|ch| Cell {
                text: ch.to_string(),
                ..Default::default()
            })
            .collect(),
    };
    w.app.state.panes.get_mut(&pane_id).unwrap().viewport_rows = vec![
        row(0, 31, "reports/ima ", Some(11)),
        row(1, 35, "ge.png next", None),
        row(2, 36, "unrelated.png", None),
    ];
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let area = layout.pane(PaneRole::Agent).unwrap().viewport;
    w.app.pointer.position = (area.x + 1., area.y + 17.);
    for _ in 0..2 {
        w.app.click_at(metrics);
        w.app.handle_left_mouse_up();
    }
    let view = &w.app.state.panes[&pane_id];
    assert_eq!(
        daedalus_ui::selection::extract_selected_text(
            view.visible_rows(),
            &view.selection.unwrap()
        ),
        "reports/image.png"
    );
    assert!(w.idle());

    let pane = w.app.state.panes.get_mut(&pane_id).unwrap();
    pane.viewport_rows[0].wrap_column = None;
    pane.viewport_rows[0].wraps = false;
    for _ in 0..2 {
        w.app.click_at(metrics);
        w.app.handle_left_mouse_up();
    }
    let view = &w.app.state.panes[&pane_id];
    assert_eq!(
        daedalus_ui::selection::extract_selected_text(
            view.visible_rows(),
            &view.selection.unwrap()
        ),
        "ge.png"
    );
    assert!(w.idle());
}

#[test]
fn stationary_hover_tracks_a_terminal_link_update_without_sending_pty_motion() {
    use daedalus_proto::{
        Cell, GridDelta, GridRow, MouseTracking, ServerEvent, TerminalModes,
        terminal_grid::LinkSpan,
    };
    use daedalus_ui::links::DetectedLink;

    let mut w = Workbench::new();
    let ws = workspace("Stationary link");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |url: &str| GridRow {
        images: Vec::new(),
        abs_row: 20,
        row_index: 0,
        wraps: false,
        wrap_column: None,
        links: vec![LinkSpan {
            start: 0,
            end: 1,
            url: url.into(),
        }],
        cells: vec![Cell {
            text: "link".into(),
            ..Default::default()
        }],
    };
    let modes = TerminalModes {
        mouse: MouseTracking::Any,
        sgr_mouse: true,
        ..Default::default()
    };
    let first = "https://first.example/path";
    let second = "https://second.example/path";
    let pane = w.app.state.panes.get_mut(&pane_id).unwrap();
    pane.terminal_modes = modes;
    pane.viewport_rows.push(row(first));
    let (cols, rows) = (pane.summary.cols, pane.summary.rows);
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let area = layout.pane(PaneRole::Agent).unwrap().viewport;
    w.app.move_pointer(area.x + 2., area.y + 2., Some(metrics));
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some(first));
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id: id, .. } if id == pane_id));

    let update = |seq, url| {
        UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
            pane_id,
            seq,
            cols,
            rows,
            cursor: Default::default(),
            dirty_rows: vec![row(url)],
            history_generation: 0,
            scrollback_len: None,
            terminal_modes: modes,
            activity: None,
            insight: None,
        }))
    };
    w.app.handle_daemon_event(update(1, second));
    assert_eq!(
        w.app.clicked_link(PaneRole::Agent, 0, 0),
        Some(DetectedLink::Url(second.into()))
    );
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some(first));
    assert_eq!(w.app.reviewed_clicked_link(PaneRole::Agent, 0, 0), None);
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some(second));
    assert_eq!(
        w.app.reviewed_clicked_link(PaneRole::Agent, 0, 0),
        Some(DetectedLink::Url(second.into()))
    );
    w.app.handle_daemon_event(update(2, first));
    w.app.refresh_pointer_feedback(&layout, metrics);
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some(first));
    w.app.leave_pointer();
    w.app.refresh_pointer_feedback(&layout, metrics);
    assert!(w.app.pointer.hovered_url.is_none());
    assert!(w.idle(), "refreshing hover sent mouse motion to the PTY");
}

#[test]
fn linked_png_preview_preserves_terminal_focus_selection_and_scroll() {
    use daedalus_proto::{Cell, GridRow, rpc::ImagePreview};
    use daedalus_ui::selection::{CellPos, Selection};
    let mut w = Workbench::new();
    let ws = workspace("Preview");
    let pane = ws.panes[0].id;
    let workspace_id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let selection = Selection::new(CellPos::new(0, 3), CellPos::new(8, 3));
    let view = w.app.state.panes.get_mut(&pane).unwrap();
    view.scroll_offset = 4;
    view.requested_scroll_offset = 4;
    view.selection = Some(selection);
    view.scrolled_rows = Some(vec![GridRow {
        images: Vec::new(),
        row_index: 0,
        abs_row: 3,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: "image.png"
            .chars()
            .map(|c| Cell {
                text: c.to_string(),
                ..Default::default()
            })
            .collect(),
    }]);
    let metrics = ViewportMetrics {
        size: (1200, 700).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    w.app.pointer.hovered_url = Some("previous.png".into());
    w.app.open_clicked_link(PaneRole::Agent, 1, 0);
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some("image.png"));
    assert!(w.idle());
    w.app.open_clicked_link(PaneRole::Agent, 1, 0);
    let UiCommand::PreviewImage {
        workspace_id: ws,
        pane_id,
        token: older,
        path,
    } = w.command()
    else {
        panic!("expected image preview request");
    };
    assert_eq!(
        (ws, pane_id, path.as_str()),
        (workspace_id, pane, "image.png")
    );
    w.app.open_clicked_link(PaneRole::Agent, 2, 0);
    let UiCommand::PreviewImage { token, .. } = w.command() else {
        panic!("expected replacement image preview request");
    };
    let image = ImagePreview {
        width: 3,
        height: 1,
        rgba: vec![255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255],
    };
    w.app.handle_daemon_event(UiEvent::ImagePreview {
        pane_id: PaneId::new(),
        token,
        result: Ok(image.clone()),
    });
    w.app.handle_daemon_event(UiEvent::ImagePreview {
        pane_id: pane,
        token: older,
        result: Ok(image.clone()),
    });
    assert!(w.app.state.image_preview.current.is_none());
    w.app.handle_daemon_event(UiEvent::ImagePreview {
        pane_id: pane,
        token,
        result: Ok(image),
    });
    for width in [320, 1440] {
        let metrics = ViewportMetrics {
            size: (width, 700).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let layout = w.app.layout_for(metrics);
        let panel = layout.preview_panel(&w.app.state).unwrap();
        let view = layout.pane(PaneRole::Agent).unwrap().viewport;
        assert_eq!(
            (panel.x, panel.y, panel.width),
            (view.x, view.y, view.width)
        );
        assert!(panel.bottom() >= view.bottom());
        assert!(layout.preview_tab.is_some());
        let (quads, base) = daedalus_ui::renderer::collect_quads(
            &w.app.state,
            &layout,
            &daedalus_ui::theme::Theme::dark(),
            width as f32,
            700.,
            1.,
            (8., 16.),
        );
        assert!(
            quads[base as usize..]
                .iter()
                .any(|q| q.color == [1., 0., 0., 1.])
        );
        w.app.pointer.position = (panel.x + 1., panel.y + 1.);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
    }
    w.app.activate_session(HitTarget::SelectSession(pane));
    let layout = w.app.layout_for(metrics);
    assert!(layout.preview_panel(&w.app.state).is_none());
    let tab = layout.preview_tab.unwrap();
    w.app.pointer.position = (tab.rect.x + 1., tab.rect.y + 1.);
    w.app.click_at(metrics);
    assert!(w.app.state.image_preview_selected());
    for action in [
        UiAction::CopySelection,
        UiAction::PasteClipboard,
        UiAction::SendBytes(b"hidden terminal".to_vec()),
        UiAction::ScrollPageUp,
        UiAction::ScrollPageDown,
        UiAction::ScrollToBottom,
    ] {
        w.app.handle_ui_action(action);
    }
    assert!(w.app.state.toast.current.is_none());
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::CloseTerminal);
    assert!(w.app.state.terminal_close_modal.target.is_none());
    assert!(w.app.state.image_preview.current.is_none());
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    let view = &w.app.state.panes[&pane];
    assert_eq!(
        (
            view.scroll_offset,
            view.requested_scroll_offset,
            view.selection
        ),
        (4, 4, Some(selection))
    );
    assert!(w.idle());
}

#[test]
fn exited_terminal_preserves_history_and_selection_when_input_is_attempted() {
    use daedalus_proto::PaneStatus;
    use daedalus_ui::selection::{CellPos, Selection};

    let mut w = Workbench::new();
    let mut ws = workspace("Review exited runner");
    let pane_id = ws.panes[2].id;
    ws.panes[2].status = PaneStatus::Exited { code: Some(3) };
    let workspace_id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Runner, pane_id);
    let selection = Selection::new(CellPos::new(0, 20), CellPos::new(1, 20));
    let pane = w.app.state.panes.get_mut(&pane_id).unwrap();
    pane.scroll_offset = 7;
    pane.requested_scroll_offset = 7;
    pane.selection = Some(selection);

    w.app.handle_ui_action(UiAction::SendBytes(b"a".to_vec()));
    w.app.commit_text("日本語".into());
    w.app
        .send_focused_terminal_input(|pane_id| UiCommand::Paste {
            pane_id,
            data: b"paste".to_vec(),
        });

    assert_eq!(w.app.state.focused_pane_id(), Some(pane_id));
    let pane = &w.app.state.panes[&pane_id];
    assert_eq!(
        (
            pane.scroll_offset,
            pane.requested_scroll_offset,
            pane.selection
        ),
        (7, 7, Some(selection))
    );
    assert!(w.idle());
}

#[test]
fn selecting_terminal_text_claims_the_size_only_after_a_plain_click() {
    use daedalus_proto::{Cell, GridRow};

    // Another client owns the size. A press that claims it resizes the terminal, the
    // resize starts a new history generation and that clears the selection being
    // dragged, so Ctrl+C on Windows then found nothing to copy.
    let mut w = Workbench::new();
    let ws = workspace("Size claim");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.connection = ConnectionState::Connected;
    w.app.state.terminal_resize_ownership = true;
    w.app.state.panes.get_mut(&pane_id).unwrap().viewport_rows = vec![GridRow {
        images: Vec::new(),
        row_index: 0,
        abs_row: 0,
        wraps: false,
        wrap_column: None,
        links: Vec::new(),
        cells: "copy me"
            .chars()
            .map(|ch| Cell {
                text: ch.to_string(),
                ..Default::default()
            })
            .collect(),
    }];
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let area = w
        .app
        .layout_for(metrics)
        .pane(PaneRole::Agent)
        .unwrap()
        .viewport;

    w.app.pointer.position = (area.x + 1., area.y + 1.);
    w.app.click_at(metrics);
    w.app.move_pointer(area.x + 33., area.y + 1., Some(metrics));
    w.app.handle_left_mouse_up();
    let view = &w.app.state.panes[&pane_id];
    let selection = view.selection.expect("the drag selects text");
    assert_eq!(
        daedalus_ui::selection::extract_selected_text(view.visible_rows(), &selection),
        "copy"
    );
    assert!(w.idle(), "a selecting drag leaves the terminal size alone");

    // A plain click selects nothing, so it takes the size as before. It lands past the
    // text, away from the first press, so it is not read as a double click.
    w.app.pointer.position = (area.x + 81., area.y + 1.);
    w.app.click_at(metrics);
    w.app.handle_left_mouse_up();
    assert!(w.app.state.panes[&pane_id].selection.is_none());
    assert!(matches!(
        w.command(),
        UiCommand::ClaimTerminalSize(target) if target == pane_id
    ));
}

fn reviewer_workspaces() -> Vec<WorkspaceInfo> {
    let mut workspaces = vec![workspace("North"), workspace("South")];
    for ws in &mut workspaces {
        ws.panes[0].session_name = Some("Reviewer".into());
        ws.panes[0].agent_state = Some(daedalus_proto::AgentState::WaitingForApproval);
    }
    workspaces
}

fn inbox_reviewers() -> Workbench {
    let mut w = Workbench::new();
    w.app.state.set_workspaces(reviewer_workspaces());
    w
}

#[test]
fn agent_jump_order() {
    use daedalus_ui::machines::{HostRow, HostTarget};
    use daedalus_ui::state::inbox::AgentJump::{Index, Next, Previous};
    use winit::keyboard::KeyCode;
    let mut workspaces = reviewer_workspaces();
    workspaces[1].panes[0].pinned = true;
    let north = workspaces[0].panes[0].id;
    let south = workspaces[1].panes[0].id;
    let mut w = Workbench::new();
    let mut second = Workbench::new();
    w.app.state.set_workspaces(workspaces.clone());
    second.app.state.set_workspaces(workspaces);
    w.app.handle_ui_action(UiAction::OpenInbox);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("absent".into()));
    w.app.jump_agent(Next);
    assert_eq!(w.app.state.focused_pane_id(), Some(north));
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("Reviewer".into()));
    for index in [0, 3] {
        w.app.jump_agent(Index(index));
        assert!(w.app.state.action_palette.inbox);
    }
    w.app.modifiers = ModifiersState::ALT | ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::Digit1.into(),
        &Key::Character("!".into()),
        Some("!"),
        false,
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(south));
    assert_eq!(second.app.state.focused_pane_id(), Some(north));
    w.app.jump_agent(Previous);
    assert_eq!(w.app.state.focused_pane_id(), Some(north));
    w.app.jump_agent(Next);
    assert_eq!(w.app.state.focused_pane_id(), Some(south));
    assert!(w.app.state.panes[&south].summary.pinned);
    let state = &mut w.app.state;
    let local = state.urgent_agents()[0].clone();
    let remote = HostTarget {
        machine: uuid::Uuid::new_v4(),
        connection: uuid::Uuid::new_v4(),
        workspace: local.workspace,
        pane: local.pane,
        status: Some(local.status),
    };
    state.inbox.machines.push(HostRow {
        target: remote,
        label: "Reviewer".into(),
        search: "reviewer".into(),
        pinned: true,
    });
    state.rebuild_inbox();
    let target = state.agent_jump_target(Next).unwrap();
    assert_eq!(
        target.destination,
        daedalus_ui::state::inbox::Destination::Machine(remote)
    );
    let mut third = state.inbox.machines[0].clone();
    third.target.machine = uuid::Uuid::new_v4();
    state.inbox.rows_before_active_machine = 1;
    state.inbox.machines.push(third.clone());
    state.rebuild_inbox();
    assert_eq!(
        state.agent_jump_target(Next).unwrap().destination,
        daedalus_ui::state::inbox::Destination::Machine(third.target)
    );
    assert_eq!(state.agent_jump_target(Previous), Some(target.clone()));
    state.inbox.machines.clear();
    state.rebuild_inbox();
    assert!(state.inbox.command(&target).is_none());
    assert!(second.idle());
}

#[test]
fn agent_jump_order_parked_destination_preserves_source() {
    use daedalus_proto::actions_v2::{ActionRequest, TerminalTasks};
    use daedalus_ui::state::inbox::AgentJump;
    let mut w = inbox_reviewers();
    let agents = w.app.state.urgent_agents();
    let source = &agents[0];
    let destination = &agents[1];
    let workspace_id = destination.workspace;
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app
        .state
        .update_tasks(source.workspace, TerminalTasks::default());
    w.app.handle_ui_action(UiAction::OpenInbox);
    let unchanged = |w: &Workbench| {
        assert_eq!(w.app.state.active_workspace_id, Some(source.workspace));
        assert_eq!(w.app.state.focused_pane_id(), Some(source.pane));
        assert!(w.app.state.action_palette.inbox);
    };
    let jump = |w: &mut Workbench, tasks| {
        w.app.jump_agent(AgentJump::Next);
        unchanged(w);
        let UiCommand::TerminalTasks {
            request,
            navigation,
            select,
        } = w.command()
        else {
            panic!("expected destination membership check");
        };
        assert_eq!(*request, ActionRequest::TerminalTasks { workspace_id });
        w.app.handle_daemon_event(UiEvent::TerminalTasks {
            workspace_id,
            navigation,
            select,
            result: Ok(tasks),
        });
    };
    // A background index is not sufficient to authorize switching workspaces.
    w.app
        .state
        .inbox
        .task_index
        .insert(workspace_id, TerminalTasks::default());
    jump(
        &mut w,
        TerminalTasks {
            revision: 1,
            parked: vec![destination.pane],
            ..Default::default()
        },
    );
    unchanged(&w);
    // The destination still has a live sibling. A stale row cannot select it.
    assert!(!w.app.state.open_inbox_pane(destination));
    unchanged(&w);
    // Another viewer restores the agent before the next background refresh.
    jump(
        &mut w,
        TerminalTasks {
            revision: 2,
            ..Default::default()
        },
    );
    assert_eq!(w.app.state.active_workspace_id, Some(workspace_id));
    assert_eq!(w.app.state.focused_pane_id(), Some(destination.pane));
    assert!(!w.app.state.action_palette.inbox);
}

#[test]
fn agent_jump_order_membership_reply_respects_newer_navigation() {
    use daedalus_proto::actions_v2::TerminalTasks;
    use daedalus_ui::state::inbox::AgentJump;
    let mut w = inbox_reviewers();
    let agents = w.app.state.urgent_agents();
    let workspace_id = agents[1].workspace;
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app
        .state
        .update_tasks(agents[0].workspace, TerminalTasks::default());
    for stale in [true, false] {
        w.app.jump_agent(AgentJump::Next);
        let UiCommand::TerminalTasks {
            navigation, select, ..
        } = w.command()
        else {
            panic!("expected destination membership check");
        };
        if stale {
            w.app.state.advance_terminal_navigation();
        }
        w.app.handle_daemon_event(UiEvent::TerminalTasks {
            workspace_id,
            navigation,
            select,
            result: Ok(TerminalTasks::default()),
        });
        let expected = if stale { &agents[0] } else { &agents[1] };
        assert_eq!(w.app.state.active_workspace_id, Some(expected.workspace));
        assert_eq!(w.app.state.focused_pane_id(), Some(expected.pane));
    }
}

#[test]
fn inbox_opens_second_reviewer() {
    let mut w = inbox_reviewers();
    let target = w.app.state.urgent_agents()[1].clone();
    w.app.state.workspaces.reverse();
    assert!(w.app.state.open_inbox_pane(&target));
    assert_eq!(w.app.state.focused_pane_id(), Some(target.pane));
}

#[test]
fn inbox_rejects_replaced_pane() {
    let mut w = inbox_reviewers();
    let before = w.app.state.focused_pane_id();
    let target = w.app.state.urgent_agents()[1].clone();
    w.app.state.workspaces[1].panes[0] = PaneId::new();
    assert!(!w.app.state.open_inbox_pane(&target));
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert!(w.idle());
}

#[test]
fn inbox_rejects_old_connection() {
    let mut w = inbox_reviewers();
    let before = w.app.state.focused_pane_id();
    let target = w.app.state.urgent_agents()[1].clone();
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.state.connection = daedalus_ui::state::ConnectionState::Connected;
    assert!(!w.app.state.open_inbox_pane(&target));
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert!(w.idle());
}

#[test]
fn native_inbox_shares_pins() {
    let mut workspaces = reviewer_workspaces();
    let mut w = Workbench::new();
    let mut second = Workbench::new();
    w.app.state.set_workspaces(workspaces.clone());
    second.app.state.set_workspaces(workspaces.clone());
    second.app.handle_ui_action(UiAction::OpenInbox);
    second.app.handle_ui_action(UiAction::PinInbox);
    assert!(second.idle(), "Older daemons do not expose pinning");
    w.app.handle_daemon_event(UiEvent::PinCapability(true));
    let target = w.app.state.urgent_agents()[1].clone();
    w.app.handle_ui_action(UiAction::OpenInbox);
    w.app.handle_ui_action(UiAction::ActionPaletteUp);
    w.app.handle_ui_action(UiAction::PinInbox);
    assert!(
        matches!(w.command(),UiCommand::SetPinned{workspace_id,pane_id,pinned:true} if workspace_id==target.workspace && pane_id==target.pane)
    );
    let selected = w.app.state.action_palette.commands[1];
    workspaces[1].panes[0].pinned = true;
    for viewer in [&mut w, &mut second] {
        viewer
            .app
            .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(workspaces.clone()));
        let first = viewer.app.state.action_palette.commands[0];
        assert!(viewer.app.state.inbox.label(first).starts_with("★"));
        assert!(viewer.app.state.inbox.label(first).contains("South"));
    }
    assert_eq!(w.app.state.action_palette.commands[0], selected);
    assert_eq!(w.app.state.action_palette.selected_index, 0);
    w.app.handle_ui_action(UiAction::ActionPaletteUp);
    assert_eq!(w.app.state.action_palette.selected_index, 1);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    assert_eq!(w.app.state.action_palette.selected_index, 0);
    for query in [
        "reviewer".to_string(),
        "South".into(),
        target.pane.to_string(),
        "project".into(),
    ] {
        w.app
            .handle_ui_action(UiAction::CommandPaletteSetQuery(query));
        assert!(w.app.state.action_palette.commands.contains(&selected));
    }
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("absent".into()));
    assert!(w.app.state.action_palette.commands.is_empty());
}

#[test]
fn inbox_click_follows_the_painted_reviewer_after_reordering() {
    let mut w = inbox_reviewers();
    let target = w.app.state.urgent_agents()[1].clone();
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("agent inbox".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let viewport = ViewportMetrics {
        size: (900, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    w.app.record_painted_inbox(viewport);
    let (rect, _) = w.app.pointer.painted_inbox[1];
    w.app.state.workspaces.reverse();
    w.app.state.refresh_command_palette();
    w.app.handle_cursor_moved(rect.x + 4., rect.y + 4.);
    w.app.click_at(viewport);
    assert_eq!(w.app.state.focused_pane_id(), Some(target.pane));
    assert_eq!(w.app.state.active_workspace_id, Some(target.workspace));
}

#[test]
fn inbox_other_viewer_approved_before_activation() {
    use daedalus_proto::agent_bus::{Board, Request, Task};
    let mut w = Workbench::new();
    let ws = workspace("Review");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.handle_ui_action(UiAction::OpenInbox);
    let reply = |w: &mut Workbench, board: Board| {
        let UiCommand::AgentBoard {
            ticket,
            request: Request::Board,
            ..
        } = w.command()
        else {
            panic!("only a read is allowed")
        };
        w.app.handle_daemon_event(UiEvent::AgentBoard {
            workspace_id: id,
            ticket,
            result: Box::new(Ok(board)),
        });
    };
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Review changes".into(),
        done_when: "Tests pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    reply(
        &mut w,
        Board {
            proposals: vec![task],
            ..Default::default()
        },
    );
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    reply(&mut w, Board::default());
    assert!(w.app.state.action_palette.inbox);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(!w.app.state.agent_board_visible());
    assert!(w.idle());
}

#[test]
fn inbox_completions_are_individual_local_and_survive_reconnect() {
    use daedalus_proto::agent_bus::{Board, Event, EventKind, Outcome, Request};
    let ws = workspace("Review");
    let id = ws.id;
    let event = |sequence| Event {
        sequence,
        at_ms: 0,
        kind: EventKind::TaskFinished {
            name: "reviewer".into(),
            task: uuid::Uuid::new_v4(),
            outcome: Outcome::Completed,
            result: format!("Result {sequence}"),
        },
    };
    let recent = event(7);
    let older = event(2);
    let reply = |w: &mut Workbench, events: Vec<Event>| {
        let UiCommand::AgentBoard {
            ticket,
            request: Request::Board,
            ..
        } = w.command()
        else {
            panic!("expected a read")
        };
        let board = Board {
            recent: events,
            ..Default::default()
        };
        w.app.handle_daemon_event(UiEvent::AgentBoard {
            workspace_id: id,
            ticket,
            result: Box::new(Ok(board)),
        });
    };
    let profile = tempfile::tempdir().unwrap();
    let viewer = || {
        let mut w = Workbench::new();
        w.app.preferences = daedalus_ui::view_preferences::ViewPreferences::new(
            &profile.path().join("client"),
            &profile.path().join("daemon"),
        );
        w.app.state.set_workspaces(vec![ws.clone()]);
        w.app.state.agent_board.supported = true;
        w.app.handle_ui_action(UiAction::OpenInbox);
        w
    };
    let mut first = viewer();
    let mut second = viewer();
    reply(&mut first, vec![recent.clone(), recent.clone()]);
    assert_eq!(first.app.state.action_palette.commands.len(), 1);
    first
        .app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("reviewer".into()));
    first.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let both = vec![older, recent];
    reply(&mut first, both.clone());
    assert_eq!(
        first.app.state.agent_board.details,
        Some(daedalus_ui::agent_board::Details::Result(7))
    );
    first.app.handle_ui_action(UiAction::ToggleAgentBoard);
    assert!(first.app.state.action_palette.inbox);
    assert_eq!(first.app.state.action_palette.query, "reviewer");
    reply(&mut first, both.clone());
    assert_eq!(first.app.state.action_palette.commands.len(), 1);
    first.app.handle_daemon_event(UiEvent::Disconnected);
    first.app.handle_daemon_event(UiEvent::Connected);
    first.app.state.agent_board.supported = true;
    first.app.handle_ui_action(UiAction::OpenInbox);
    reply(&mut first, both.clone());
    assert_eq!(first.app.state.action_palette.commands.len(), 1);
    first.app.handle_ui_action(UiAction::ReadInbox);
    assert!(first.app.state.action_palette.commands.is_empty());
    let mut delayed = viewer();
    reply(&mut delayed, both.clone());
    assert_eq!(delayed.app.state.action_palette.commands.len(), 2);
    reply(&mut second, both.clone());
    second.app.handle_daemon_event(UiEvent::Disconnected);
    second.app.handle_daemon_event(UiEvent::Connected);
    second.app.state.agent_board.supported = true;
    second.app.handle_ui_action(UiAction::OpenInbox);
    reply(&mut second, both);
    second.app.state.action_palette.inbox_selection_removed = true;
    second.app.handle_ui_action(UiAction::ReadInbox);
    assert_eq!(second.app.state.action_palette.commands.len(), 2);
}

#[test]
fn inbox_removed_selection_cannot_activate_a_replacement() {
    let mut ws = reviewer_workspaces();
    let mut w = Workbench::new();
    w.app.state.set_workspaces(ws.clone());
    let before = w.app.state.focused_pane_id();
    w.app.handle_daemon_event(UiEvent::PinCapability(true));
    w.app.handle_ui_action(UiAction::OpenInbox);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    ws[1].panes[0].id = PaneId::new();
    w.app.state.set_workspaces(ws);
    w.app.state.refresh_command_palette();
    w.app.handle_ui_action(UiAction::PinInbox);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert_eq!(w.app.state.inbox.heading(), "Agent is no longer available");
    assert!(w.app.state.action_palette.inbox);
    assert!(w.idle());
}

#[test]
fn personalization_applies_swapped_shortcuts_only_outside_overlays() {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    w.app
        .state
        .set_workspaces(vec![workspace("Personal settings")]);
    w.app
        .ui_config
        .personalization
        .reload("[personalization.keys]\nzoom='F'\nfind='Z'")
        .unwrap();
    let primary = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    w.app.modifiers = primary | ModifiersState::SHIFT;
    let press = |w: &mut Workbench, code, letter: &str| {
        w.app.key_pressed(
            PhysicalKey::Code(code),
            &Key::Character(letter.into()),
            None,
            false,
        );
    };
    w.app.prepare_active_workbench_layout();
    let before = w.app.state.zoomed();
    press(&mut w, KeyCode::KeyF, "F");
    assert_ne!(w.app.state.zoomed(), before);
    assert!(w.app.state.active_overlay().is_none());
    press(&mut w, KeyCode::KeyZ, "Z");
    assert!(matches!(
        w.app.state.active_overlay(),
        Some(daedalus_ui::state::ActiveOverlay::Search)
    ));
    press(&mut w, KeyCode::KeyF, "F");
    assert_ne!(w.app.state.zoomed(), before);
}

#[test]
fn phase_04_rail_click_targets_the_painted_helper() {
    use daedalus_proto::{
        AgentState,
        actions_v2::{AutomationState, HelperLink},
    };
    let mut w = Workbench::new();
    let mut ws = workspace("Helpers");
    ws.panes[0].agent_state = Some(AgentState::Thinking);
    ws.panes[1].role = PaneRole::Agent;
    ws.panes[1].agent_state = Some(AgentState::WaitingForApproval);
    let id = ws.id;
    let parent = ws.panes[0].id;
    let helper = ws.panes[1].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    let connection = uuid::Uuid::new_v4();
    w.app
        .handle_daemon_event(UiEvent::AutomationCapability(Some(connection)));
    w.app.poll_inbox(std::time::Instant::now());
    let UiCommand::Automation { session, .. } = w.command() else {
        panic!("missing helper discovery")
    };
    w.app.handle_daemon_event(UiEvent::Automation {
        workspace_id: id,
        connection,
        session,
        result: Ok(AutomationState {
            helpers: vec![HelperLink {
                parent,
                helper,
                parent_name: "Lead".into(),
                name: "Scout".into(),
                stop_with_parent: false,
                status: String::new(),
            }],
            ..Default::default()
        }),
    });
    let metrics = ViewportMetrics {
        size: (1300, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let click = |w: &mut Workbench, toggle: bool| {
        w.app.pointer.painted_rail = w.app.layout_for(metrics).agent_rail_targets();
        let (rect, ..) = w
            .app
            .pointer
            .painted_rail
            .iter()
            .find(|(_, _, is_toggle)| *is_toggle == toggle)
            .unwrap();
        w.app.pointer.position = (rect.x + 4., rect.y + 4.);
        w.app.click_at(metrics);
    };
    click(&mut w, true);
    assert!(w.app.state.agent_rail()[0].collapsed);
    click(&mut w, false);
    assert_eq!(w.app.state.focused_pane_id(), Some(helper));
}

#[test]
fn keyboard_copy_mode_keeps_wrapped_wide_selections_local() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::selection::extract_selected_text;
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let ws = workspace("Copy");
    let id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index, cells: &[(&str, u8)]| GridRow {
        images: Vec::new(),
        row_index: index,
        abs_row: u64::from(index) + 10,
        wraps: index == 0,
        wrap_column: (index == 0).then_some(3),
        links: vec![],
        cells: cells
            .iter()
            .map(|(text, width)| Cell {
                text: text.to_string(),
                width: *width,
                ..Default::default()
            })
            .collect(),
    };
    w.app.state.panes.get_mut(&id).unwrap().viewport_rows = vec![
        row(0, &[("界", 2), ("", 0), ("a", 1)]),
        row(1, &[("é", 1), ("!", 1)]),
    ];
    let selected = |app: &DaedalusApp| {
        let pane = &app.state.panes[&id];
        extract_selected_text(pane.displayed_rows(), &pane.selection.unwrap())
    };
    w.app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::Space.into(),
        &Key::Named(NamedKey::Space),
        None,
        false,
    );
    assert_eq!(selected(&w.app), "界");
    w.app.modifiers = ModifiersState::empty();
    let press = |app: &mut DaedalusApp, code: KeyCode, key| {
        app.key_pressed(code.into(), &Key::Named(key), None, false)
    };
    press(&mut w.app, KeyCode::ArrowRight, NamedKey::ArrowRight);
    assert_eq!(selected(&w.app), "界a");
    press(&mut w.app, KeyCode::Space, NamedKey::Space);
    press(&mut w.app, KeyCode::ArrowRight, NamedKey::ArrowRight);
    assert_eq!(selected(&w.app), "aé");
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab);
    press(&mut w.app, KeyCode::ArrowLeft, NamedKey::ArrowLeft);
    assert_eq!(selected(&w.app), "界aé");
    w.app.commit_text("hidden".into());
    assert!(!w.app.send_command(UiCommand::SendInput {
        pane_id: id,
        data: vec![3],
    }));
    w.app.modifiers = ModifiersState::CONTROL;
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("a".into()),
        None,
        false,
    );
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.viewport_rows[0].cells[0].text = "新".into();
    assert_eq!(selected(&w.app), "界aé!");
    w.app.modifiers = ModifiersState::empty();
    press(&mut w.app, KeyCode::PageUp, NamedKey::PageUp);
    assert_eq!(selected(&w.app), "界");
    press(&mut w.app, KeyCode::PageDown, NamedKey::PageDown);
    assert_eq!(selected(&w.app), "界aé");
    w.app.captured_clipboard = Some("original".into());
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.summary.cols = 24;
    pane.summary.rows = 2;
    for (seq, generation, alternate_screen) in [(1, 1, false), (2, 1, true), (3, 1, false)] {
        let pane = w.app.state.panes.get_mut(&id).unwrap();
        pane.apply_delta(daedalus_proto::GridDelta {
            terminal_modes: daedalus_proto::TerminalModes {
                alternate_screen,
                ..Default::default()
            },
            activity: None,
            insight: None,
            pane_id: id,
            seq,
            cols: 24,
            rows: 2,
            cursor: Default::default(),
            history_generation: generation,
            scrollback_len: None,
            dirty_rows: vec![row(0, &[("Q", 1)])],
        });
        assert!(pane.in_copy_mode());
        assert!(pane.selection.is_none());
        assert!(pane.selected_text().is_err());
        press(&mut w.app, KeyCode::ArrowRight, NamedKey::ArrowRight);
        press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
        assert!(w.app.state.panes[&id].selection.is_none());
        assert_eq!(w.app.captured_clipboard.as_deref(), Some("original"));
        w.app.commit_text("hidden".into());
    }
    w.app.modifiers = ModifiersState::empty();
    press(&mut w.app, KeyCode::Escape, NamedKey::Escape);
    assert!(w.app.state.panes[&id].selection.is_none());
    assert!(w.idle());
    w.app.commit_text("live".into());
    assert!(matches!(w.command(), UiCommand::SendTerminalText {text, ..} if text == "live"));
}

#[test]
fn keyboard_copy_mode_preserves_full_range_after_resize() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::selection::extract_selected_text;
    use winit::keyboard::KeyCode;
    let mut w = Workbench::new();
    let ws = workspace("Clipped");
    let id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.viewport_rows = (0..2)
        .map(|row_index| GridRow {
            images: Vec::new(),
            row_index,
            abs_row: u64::from(row_index),
            wraps: true,
            wrap_column: Some(5),
            links: vec![],
            cells: "abcde"
                .chars()
                .map(|ch| Cell {
                    text: ch.to_string(),
                    width: 1,
                    ..Default::default()
                })
                .collect(),
        })
        .collect();
    pane.cursor.col = 4;
    pane.set_rendered_size(3, 2);
    pane.begin_copy_mode();
    assert_eq!(pane.selection.unwrap().head.col, 4);
    w.app.modifiers = ModifiersState::CONTROL;
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("a".into()),
        None,
        false,
    );
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    assert_eq!(
        extract_selected_text(pane.displayed_rows(), &pane.selection.unwrap()),
        "abcdeabcde"
    );
    pane.set_rendered_size(2, 1);
    assert_eq!(pane.selection.unwrap().head.abs_row, 1);
    assert_eq!(pane.selection.unwrap().head.col, 4);
    assert_eq!(pane.selected_text().unwrap(), "abcdeabcde");
    pane.apply_delta(daedalus_proto::GridDelta {
        pane_id: id,
        seq: 1,
        cols: 2,
        rows: 1,
        history_generation: 1,
        terminal_modes: Default::default(),
        cursor: Default::default(),
        activity: None,
        insight: None,
        scrollback_len: Some(0),
        dirty_rows: vec![],
    });
    assert_eq!(pane.selected_text().unwrap(), "abcdeabcde");
}

#[test]
fn live_shortcuts_use_the_palette_and_keep_last_valid_layout_settings() {
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    w.app
        .state
        .set_workspaces(vec![workspace("Personal settings")]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    w.app.machines.profile = path.clone();
    std::fs::write(
        &path,
        r#"
font_family="Base Mono"
[personalization]
line_height=1.2
[personalization.layouts.split]
font_family="Compact Mono"
font_size=11.0
cell_width=0.9
[personalization.bindings]
"i d"="workspace_details"
"#,
    )
    .unwrap();
    w.app.read_personalization(false);
    let config = w.app.ui_config.clone();
    let split = config.terminal_style(false);
    assert_eq!(split.family, Some("Compact Mono"));
    assert_eq!((split.size, split.width, split.height), (11., 0.9, 1.2));
    assert_eq!(config.terminal_style(true).family, Some("Base Mono"));
    for bad in [
        "[",
        "font_size=nan",
        "[personalization.layouts.split]\nline_height=0.5",
        "[personalization.bindings]\n'i 1'='unknown'",
    ] {
        std::fs::write(&path, bad).unwrap();
        w.app.read_personalization(false);
        assert_eq!(w.app.ui_config, config);
    }
    let primary = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    let before = w.app.state.sidebar.panels;
    w.app.modifiers = primary | ModifiersState::SHIFT;
    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::KeyI),
        &Key::Character("I".into()),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::KeyD),
        &Key::Character("d".into()),
        Some("d"),
        false,
    );
    assert_eq!(w.app.state.sidebar.panels, [!before[0], before[1]]);
    std::fs::write(&path, "").unwrap();
    w.app.read_personalization(false);
    assert_eq!(w.app.ui_config.font_family, None);
}

#[test]
fn copy_history_range() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::bridge::AnchoredScrollback;
    use winit::keyboard::KeyCode;
    let mut w = Workbench::new();
    let ws = workspace("History");
    let id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.anchored_scrollback_supported = true;
    let row = |abs_row: u64, text: &str, wraps| GridRow {
        images: vec![],
        links: vec![],
        abs_row,
        row_index: (abs_row % 2) as u16,
        wraps,
        wrap_column: None,
        cells: text
            .chars()
            .flat_map(|ch| {
                let wide = ch == '界';
                let cell = Cell {
                    text: ch.to_string(),
                    width: if wide { 2 } else { 1 },
                    ..Default::default()
                };
                std::iter::once(cell).chain(wide.then(|| Cell {
                    width: 0,
                    ..Default::default()
                }))
            })
            .collect(),
    };
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.viewport_rows = vec![row(10, "界 two", false), row(11, "end", false)];
    pane.set_rendered_size(10, 2);
    pane.scrollback_len = 4;
    pane.begin_copy_mode();
    let press =
        |w: &mut Workbench, code: KeyCode, key| w.app.key_pressed(code.into(), &key, None, false);
    let character = |w: &mut Workbench, c: &str| press(w, KeyCode::KeyX, Key::Character(c.into()));
    let respond = |w: &mut Workbench, rows| {
        let UiCommand::RequestScrollbackAt { ticket, .. } = w.command() else {
            panic!()
        };
        w.app.handle_daemon_event(UiEvent::ScrollbackAt {
            pane_id: id,
            ticket,
            result: Ok(AnchoredScrollback {
                history_generation: 0,
                total_scrollback: 5,
                offset_from_bottom: Some(1),
                page: None,
                rows,
            }),
        });
    };
    press(&mut w, KeyCode::PageUp, Key::Named(NamedKey::PageUp));
    w.app.state.panes.get_mut(&id).unwrap().viewport_rows[0] = row(12, "new", false);
    respond(
        &mut w,
        vec![
            row(8, "one", false),
            row(9, "a", true),
            row(10, "界 two", false),
        ],
    );
    let selected = |w: &Workbench| w.app.state.panes[&id].selected_text().unwrap();
    assert_eq!(selected(&w), "one\na界");
    w.app
        .state
        .panes
        .get_mut(&id)
        .unwrap()
        .set_rendered_size(3, 1);
    character(&mut w, "?");
    w.app.commit_text("a界".into());
    press(&mut w, KeyCode::Enter, Key::Named(NamedKey::Enter));
    respond(
        &mut w,
        vec![
            row(6, "a界", false),
            row(7, "", false),
            row(8, "one", false),
        ],
    );
    assert_eq!(selected(&w), "a界\n\none\na界");
    character(&mut w, "N");
    assert_eq!(selected(&w), "a界");
    character(&mut w, "b");
    assert_eq!(selected(&w), "one\na界");
    character(&mut w, "{");
    assert_eq!(selected(&w), "a界\n\none\na界");
    character(&mut w, "}");
    assert_eq!(selected(&w), "one\na界");
    w.app.modifiers = ModifiersState::CONTROL;
    character(&mut w, "a");
    assert_eq!(selected(&w), "a界\n\none\na界 two\nend");
    w.app.captured_clipboard = Some(String::new());
    character(&mut w, "c");
    assert_eq!(
        w.app.captured_clipboard.as_deref(),
        Some("a界\n\none\na界 two\nend")
    );
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.scrollback_len = 1;
    pane.begin_copy_mode();
    character(&mut w, "a");
    press(&mut w, KeyCode::Enter, Key::Named(NamedKey::Enter));
    respond(&mut w, vec![row(9, "older", false), row(12, "new", false)]);
    assert_eq!(w.app.captured_clipboard.as_deref(), Some("older\nnew\nend"));
    for cancel in [false, true] {
        let pane = w.app.state.panes.get_mut(&id).unwrap();
        pane.begin_copy_mode();
        character(&mut w, "a");
        character(&mut w, "c");
        if cancel {
            press(&mut w, KeyCode::Escape, Key::Named(NamedKey::Escape));
        } else {
            w.app.state.advance_terminal_navigation();
        }
        respond(
            &mut w,
            vec![row(9, "cancelled", false), row(12, "new", false)],
        );
        assert_eq!(w.app.captured_clipboard.as_deref(), Some("older\nnew\nend"));
    }
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.begin_copy_mode();
    character(&mut w, "a");
    respond(&mut w, vec![]);
    assert!(
        matches!(&w.app.state.toast.current,Some((message,true,_)) if message.contains("no longer available"))
    );
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.terminal_modes.alternate_screen = true;
    pane.viewport_rows = vec![row(30, "other", false)];
    pane.begin_copy_mode();
    character(&mut w, "a");
    assert_eq!(selected(&w), "other");
    assert!(w.idle());
}

#[test]
fn copy_mode_page_commands_keep_the_anchor_and_queue_copy_until_history_arrives() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::bridge::AnchoredScrollback;

    let mut w = Workbench::new();
    let ws = workspace("Page commands");
    let id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.anchored_scrollback_supported = true;
    w.app.captured_clipboard = Some("previous".into());
    let row = |abs_row: u64| GridRow {
        abs_row,
        row_index: (abs_row % 2) as u16,
        wraps: false,
        wrap_column: None,
        cells: vec![Cell {
            text: abs_row.to_string(),
            width: 1,
            ..Default::default()
        }],
        images: vec![],
        links: vec![],
    };
    let pane = w.app.state.panes.get_mut(&id).unwrap();
    pane.viewport_rows = vec![row(2), row(3)];
    pane.set_rendered_size(1, 2);
    pane.scrollback_len = 2;
    for action in [UiAction::ScrollPageDown, UiAction::ScrollToBottom] {
        let pane = w.app.state.panes.get_mut(&id).unwrap();
        pane.begin_copy_mode();
        assert_eq!(pane.selected_text().unwrap(), "2");
        w.app.handle_ui_action(action);
        let pane = &w.app.state.panes[&id];
        assert!(pane.in_copy_mode());
        assert_eq!(pane.selected_text().unwrap(), "2\n3");
    }
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    let UiCommand::RequestScrollbackAt { ticket, .. } = w.command() else {
        panic!("paging up must request older rows");
    };
    w.app.handle_ui_action(UiAction::CopySelection);
    assert_eq!(w.app.captured_clipboard.as_deref(), Some("previous"));
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id: id,
        ticket,
        result: Ok(AnchoredScrollback {
            history_generation: 0,
            total_scrollback: 2,
            offset_from_bottom: Some(0),
            page: None,
            rows: vec![row(0), row(1), row(2)],
        }),
    });
    assert_eq!(w.app.captured_clipboard.as_deref(), Some("1\n2"));
    assert!(w.idle());
}
