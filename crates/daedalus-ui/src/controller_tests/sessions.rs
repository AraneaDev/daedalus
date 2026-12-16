use super::*;
use daedalus_ui::{
    assignments::Assignment,
    bridge::{AssignmentLaunch, PaneSelection},
    layout::{
        Rect, WorkspaceControl,
        picker::{action_palette_layout, picker_item_rect},
    },
    project_setups::ProjectSetups,
};

fn click(app: &mut DaedalusApp, metrics: ViewportMetrics, rect: Rect) {
    app.handle_cursor_moved(rect.x + rect.width / 2., rect.y + rect.height / 2.);
    app.click_at(metrics);
}

fn metrics(width: u32, scale: u32) -> ViewportMetrics {
    ViewportMetrics {
        size: (width * scale, 550 * scale).into(),
        scale_factor: scale as f32,
        cell: (8. * scale as f32, 16. * scale as f32),
    }
}

fn runner() -> Assignment {
    Assignment {
        id: "saved-checks".into(),
        name: "Project checks".into(),
        role: PaneRole::Runner,
        argv: vec!["cargo".into(), "test".into()],
    }
}

#[test]
fn scrolling_terminal_tabs_leaves_the_active_terminal_until_a_tab_is_selected() {
    use winit::{dpi::PhysicalPosition, event::MouseScrollDelta};

    let mut ws = workspace("Overflowing terminal tabs");
    let workspace_id = ws.id;
    ws.panes.retain(|pane| pane.role != PaneRole::Service);
    let runner = &mut ws.panes[1];
    runner.status = PaneStatus::Exited { code: Some(2) };
    let failed = runner.id;
    let original = ws.panes[0].id;
    for _ in 0..15 {
        let mut pane = ws.panes[0].clone();
        pane.id = PaneId::new();
        ws.panes.push(pane);
    }
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, original);
    w.app.state.set_zoomed(true);
    let far_tab = w
        .app
        .state
        .terminal_tabs(w.app.state.active_workspace().unwrap())
        .last()
        .unwrap()
        .0;
    let viewport = metrics(1200, 1);
    let initial = w.app.layout_for(viewport);
    assert!(initial.named_tabs.iter().any(|tab| {
        tab.kind.session() == Some(failed) && initial.terminal_tab_is_fully_visible(tab)
    }));
    assert!(
        !initial
            .insight_rows
            .iter()
            .any(|(role, _)| *role == PaneRole::Runner)
    );
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1200.,
        550.,
        1.,
        &mut controls,
        None,
        Some(&initial),
    );
    for (label, target) in [
        ("Scroll terminal tabs left", None),
        (
            "Scroll terminal tabs right",
            Some(HitTarget::ScrollTerminalTabsRight),
        ),
    ] {
        let (node_id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap();
        assert_eq!(node.is_disabled(), target.is_none());
        assert_eq!(
            controls.action_with_layout(
                &w.app.state,
                &accesskit::ActionRequest {
                    action: accesskit::Action::Click,
                    target_tree: accesskit::TreeId::ROOT,
                    target_node: *node_id,
                    data: None,
                },
                || Some(initial.clone())
            ),
            target
        );
    }
    let active = initial
        .named_tabs
        .iter()
        .find(|tab| tab.kind.session() == Some(original))
        .unwrap();
    assert!(
        !initial
            .named_tabs
            .iter()
            .any(|tab| tab.kind.session() == Some(far_tab))
    );
    let navigation = w.app.state.terminal_navigation();
    w.app.record_painted_terminal_tabs(&initial);
    let right_arrow = initial.named_tabs.last().unwrap().rect;
    click(&mut w.app, viewport, right_arrow);
    assert!(
        w.app
            .state
            .terminal_tab_offset()
            .is_some_and(|offset| offset > 0.)
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    w.app.pointer.position = (
        active.rect.x + active.rect.width / 2.,
        active.rect.y + active.rect.height / 2.,
    );
    w.app.scroll_at(
        Some(viewport),
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(-4_000., 0.)),
    );

    let end = w.app.layout_for(viewport);
    assert!(
        !end.named_tabs
            .iter()
            .any(|tab| tab.kind.session() == Some(failed))
    );
    let initial_agent = initial.pane(PaneRole::Agent).unwrap();
    let scrolled_agent = end.pane(PaneRole::Agent).unwrap();
    assert_eq!(scrolled_agent.viewport, initial_agent.viewport);
    assert_eq!(
        (scrolled_agent.cols, scrolled_agent.rows),
        (initial_agent.cols, initial_agent.rows)
    );
    let next = end
        .named_tabs
        .iter()
        .find(|tab| tab.kind.session() == Some(far_tab))
        .expect("the last terminal should be visible");
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    assert_eq!(w.app.state.terminal_navigation(), navigation);
    assert!(w.commands.try_recv().is_err());
    click(&mut w.app, viewport, next.rect);
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    w.app.record_painted_terminal_tabs(&end);
    click(&mut w.app, viewport, next.rect);
    assert_eq!(w.app.state.focused_pane_id(), Some(far_tab));
    w.app.scroll_at(
        Some(viewport),
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(4_000., 0.)),
    );
    assert!(
        !w.app
            .layout_for(viewport)
            .named_tabs
            .iter()
            .any(|tab| tab.kind.session() == Some(far_tab))
    );
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    assert_eq!(w.app.state.focused_pane_id(), Some(failed));
    w.app.state.focus_role_shortcut(PaneRole::Agent);
    assert_eq!(w.app.state.focused_pane_id(), Some(far_tab));
    let selected = w.app.layout_for(viewport);
    let (pane, close) = selected.close_tab.unwrap();
    assert_eq!(pane, far_tab);
    w.app.record_painted_terminal_tabs(&selected);
    click(&mut w.app, viewport, close);
    assert_eq!(w.app.state.terminal_close_modal.target, Some(far_tab));
}

#[test]
fn split_session_tabs_follow_focus_and_switch_between_same_role_terminals() {
    let mut ws = workspace("Split sessions");
    let mut another_agent = ws.panes[0].clone();
    another_agent.id = PaneId::new();
    let target = another_agent.id;
    ws.panes.push(another_agent);
    let runner = ws
        .panes
        .iter()
        .find(|pane| pane.role == PaneRole::Runner)
        .unwrap()
        .id;
    let workspace = ws.id;
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace, PaneRole::Runner, runner);
    w.app.state.set_zoomed(false);
    for scale in [1, 2] {
        let metrics = metrics(1440, scale);
        let layout = w.app.layout_for(metrics);
        let tab = layout
            .named_tabs
            .iter()
            .find(|tab| tab.kind.session() == Some(target))
            .unwrap();
        let runner_header = layout.pane(PaneRole::Runner).unwrap().header;
        assert_eq!(tab.rect.y, runner_header.y);
        assert!(tab.rect.right() <= layout.terminal_tools[0].1.x);
        click(&mut w.app, metrics, tab.rect);
        assert_eq!(w.app.state.focused_pane_id(), Some(target));
        let active = w.app.layout_for(metrics);
        assert!(
            active
                .named_tabs
                .iter()
                .all(|tab| tab.rect.y == active.pane(PaneRole::Agent).unwrap().header.y)
        );
        assert_eq!(w.app.state.pane_id_for_role(PaneRole::Runner), Some(runner));
        w.app
            .state
            .select_session(workspace, PaneRole::Runner, runner);
    }
    w.app
        .state
        .select_session(workspace, PaneRole::Agent, target);
    let active = w.app.state.panes.get_mut(&target).unwrap();
    active.summary.agent_state = Some(daedalus_proto::AgentState::Thinking);
    active.requested_scroll_offset = 1;
    let narrow = w.app.layout_for(metrics(320, 1));
    let selected = narrow
        .named_tabs
        .iter()
        .find(|tab| tab.kind.session() == Some(target))
        .unwrap();
    assert!(selected.rect.width >= 36., "{:?}", selected.rect);
    assert!(
        narrow
            .terminal_tools
            .iter()
            .any(|(tool, _)| *tool == daedalus_ui::layout::TerminalTool::Actions)
    );
}

#[test]
fn saved_runner_picker_starts_only_the_reviewed_keyboard_choice() {
    use winit::keyboard::KeyCode;

    let press = |w: &mut Workbench, code, key| {
        w.app.key_pressed(code, &Key::Named(key), None, false);
    };
    let unit = Assignment {
        id: "unit".into(),
        name: "Unit tests".into(),
        ..runner()
    };
    let integration = Assignment {
        id: "integration".into(),
        name: "Integration tests".into(),
        argv: vec!["cargo".into(), "test".into(), "--test".into(), "api".into()],
        ..runner()
    };
    let mut ws = workspace("Saved runners");
    let id = ws.id;
    ws.setup = Some(vec![unit.clone(), integration.clone()]);
    let mut w = Workbench::new();
    w.app.project_setups.set_daemon_backed(true);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    assert_eq!(w.app.state.active_test_workspace(), Some(id));

    w.app.handle_ui_action(UiAction::RunTests);
    assert_eq!(w.app.state.palette_len(), 2);
    assert!(w.idle());
    let tree = crate::accessibility::workbench_tree(
        &w.app.state,
        320.,
        460.,
        1.,
        &mut w.app.terminal_controls,
    );
    let focused = tree
        .nodes
        .iter()
        .find(|(node, _)| *node == tree.focus)
        .unwrap();
    assert_eq!(focused.1.label(), Some("Unit tests"));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == accesskit::Role::Dialog
                && node.label() == Some("Saved runners"))
    );
    press(&mut w, KeyCode::Escape.into(), NamedKey::Escape);
    assert!(w.idle() && !w.app.state.action_palette.open);

    w.app.handle_ui_action(UiAction::RunTests);
    press(&mut w, KeyCode::ArrowDown.into(), NamedKey::ArrowDown);
    press(&mut w, KeyCode::Enter.into(), NamedKey::Enter);
    assert!(matches!(w.command(), UiCommand::LaunchAssignment {
        workspace_id, assignment, launch: AssignmentLaunch::ReviewedRunner, ..
    } if workspace_id == id && assignment == integration));

    w.app.handle_ui_action(UiAction::RunTests);
    press(&mut w, KeyCode::ArrowDown.into(), NamedKey::ArrowDown);
    let changed = Assignment {
        argv: vec!["cargo".into(), "test".into(), "--release".into()],
        ..integration
    };
    w.app
        .project_setups
        .workspace_changed(id, vec![unit.clone(), changed]);
    press(&mut w, KeyCode::Enter.into(), NamedKey::Enter);
    assert!(w.idle());

    w.app
        .project_setups
        .workspace_changed(id, vec![unit.clone()]);
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(!w.app.state.action_palette.open);
    assert!(matches!(w.command(), UiCommand::LaunchAssignment {
        workspace_id, assignment, launch: AssignmentLaunch::SavedRunner, ..
    } if workspace_id == id && assignment == unit));
}

#[test]
fn workbench_launch_opens_saved_sessions_and_stops_live_panes_without_saving() {
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let mut ws = workspace("Sessions project");
    ws.panes.truncate(1);
    let agent = ws.panes[0].id;
    let id = ws.id;
    let runner = runner();
    ws.setup = Some(vec![runner.clone()]);
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        actions: vec![daedalus_proto::CustomAction {
            id: "format".into(),
            label: "Format sources".into(),
            target: PaneRole::Agent,
            command: "format".into(),
            shortcut: None,
        }],
        ..Default::default()
    });
    w.app.project_setups.set_daemon_backed(true);
    w.app.project_setups.absorb(std::slice::from_ref(&ws));
    w.app.state.set_workspaces(vec![ws]);

    for (zoomed, dpi) in [(false, 1), (true, 2)] {
        w.app.state.set_zoomed(zoomed);
        w.app.state.sidebar.override_panel = Some(true);
        w.app.state.test_workspaces.insert(id);
        let metrics = metrics(320, dpi);
        let layout = w.app.layout_for(metrics);
        let launch = layout.launch_button.unwrap();
        let toolbar = layout.workspace_toolbar(metrics.scale_factor).unwrap();
        assert!(toolbar.rect(WorkspaceControl::Settings).bottom() <= launch.y);
        assert!(toolbar.rect(WorkspaceControl::TerminalLayout).bottom() <= launch.y);
        assert!(layout.layout_button.is_none());
        click(&mut w.app, metrics, launch);
        assert!(!w.app.state.settings.open);
        let rows: Vec<_> = w
            .app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .map(|action| action.label())
            .collect();
        assert_eq!(
            rows,
            [
                "Launch or stop sessions",
                "Run saved tests",
                "Project actions",
                "Workspace settings",
                "Worktrees",
                "Manage status",
                "Diagnostics",
                "Add terminal",
                "Close workspace",
            ]
        );
        let (menu, _) = action_palette_layout(
            metrics.size.width as f32,
            metrics.size.height as f32,
            metrics.scale_factor,
            rows.len(),
            0,
        );
        click(
            &mut w.app,
            metrics,
            picker_item_rect(menu, 0, metrics.scale_factor),
        );
        assert_eq!(w.app.state.palette_len(), 2);
        w.app.key_pressed(
            KeyCode::Escape.into(),
            &Key::Named(NamedKey::Escape),
            None,
            false,
        );
        assert_eq!(w.app.state.palette_len(), rows.len());
        assert_eq!(w.app.state.action_palette.selected_index, 0);
        click(
            &mut w.app,
            metrics,
            picker_item_rect(menu, 0, metrics.scale_factor),
        );
        let (modal, _) = action_palette_layout(
            metrics.size.width as f32,
            metrics.size.height as f32,
            metrics.scale_factor,
            w.app.state.palette_len(),
            0,
        );
        let index = usize::from(zoomed);
        click(
            &mut w.app,
            metrics,
            picker_item_rect(modal, index, metrics.scale_factor),
        );
        if zoomed {
            assert!(w.idle());
            let (_, [_, confirm]) = daedalus_ui::layout::overlays::confirmation_rects(
                metrics.size.width as f32,
                metrics.size.height as f32,
                metrics.scale_factor,
            );
            click(&mut w.app, metrics, confirm);
            assert!(
                matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: pane, .. } if pane == agent)
            );
        } else {
            assert!(matches!(
                w.command(),
                UiCommand::LaunchAssignment { workspace_id, assignment, launch: AssignmentLaunch::ReviewedRunner, .. }
                    if workspace_id == id && assignment == runner
            ));
        }
        assert!(w.idle());
    }
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: agent });
    w.app.handle_ui_action(UiAction::OpenSessions);
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::LaunchAssignment { workspace_id, assignment, .. }
            if workspace_id == id && assignment == runner
    ));
    assert!(w.idle());
}

#[test]
fn project_actions_escape_reopens_the_parent_only_when_opened_from_launch() {
    use winit::keyboard::{KeyCode, ModifiersState};

    let press = |w: &mut Workbench, code, key| {
        w.app.key_pressed(code, &Key::Named(key), None, false);
    };
    let mut ws = workspace("Project actions");
    let target = ws.id;
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        actions: vec![daedalus_proto::CustomAction {
            id: "format".into(),
            label: "Format sources".into(),
            target: PaneRole::Agent,
            command: "format".into(),
            shortcut: None,
        }],
        ..Default::default()
    });
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![ws]);
    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    press(&mut w, KeyCode::ArrowDown.into(), NamedKey::ArrowDown);
    press(&mut w, KeyCode::Enter.into(), NamedKey::Enter);
    assert_eq!(w.app.state.palette_len(), 1);
    press(&mut w, KeyCode::Escape.into(), NamedKey::Escape);
    assert!(w.app.state.action_palette.is_workspace_actions_picker());
    assert_eq!(w.app.state.action_palette.selected_index, 1);
    press(&mut w, KeyCode::Enter.into(), NamedKey::Enter);
    press(&mut w, KeyCode::Enter.into(), NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::RunWorkspaceAction { workspace_id, action_id }
        if workspace_id == target && action_id == "format")
    );

    let primary = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    w.app.modifiers = primary | ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("A".into()),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    assert!(w.app.state.action_palette.open);
    assert_eq!(w.app.state.palette_len(), 1);
    press(&mut w, KeyCode::Escape.into(), NamedKey::Escape);
    assert!(!w.app.state.action_palette.open && w.idle());
}

#[test]
fn project_action_confirmation_revalidates_the_displayed_manifest_action() {
    fn manifest(app: &mut DaedalusApp) -> &mut Vec<daedalus_proto::CustomAction> {
        &mut app
            .state
            .active_workspace_mut()
            .unwrap()
            .manifest
            .as_mut()
            .unwrap()
            .actions
    }

    let mut ws = workspace("Manifest refresh");
    let workspace_id = ws.id;
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        actions: ["format", "lint"]
            .into_iter()
            .map(|name| daedalus_proto::CustomAction {
                id: name.into(),
                label: name.into(),
                target: PaneRole::Agent,
                command: name.into(),
                shortcut: None,
            })
            .collect(),
        ..Default::default()
    });
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![ws]);

    w.app.handle_ui_action(UiAction::ToggleActionPalette);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    manifest(&mut w.app).swap(0, 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::RunWorkspaceAction { workspace_id: target, action_id }
        if target == workspace_id && action_id == "lint")
    );

    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    manifest(&mut w.app)[0].command = "updated-lint".into();
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle());
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("changed")
    );
}

#[test]
fn reopening_launch_reads_current_setup_and_rejects_stale_choices() {
    let mut w = Workbench::new();
    let ws = workspace("Changed setup");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.project_setups.set_daemon_backed(true);
    w.app.project_setups.workspace_changed(id, vec![runner()]);
    w.app.handle_ui_action(UiAction::OpenSessions);
    let mut updated = runner();
    updated.argv.push("--locked".into());
    w.app
        .project_setups
        .workspace_changed(id, vec![updated.clone()]);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle());
    assert!(w.app.state.toast.current.is_some());
    w.app.handle_ui_action(UiAction::OpenSessions);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment == updated)
    );
}

#[test]
fn retiring_a_workspace_closes_its_launch_dialogs_and_ignores_discovery() {
    for worktree in [true, false] {
        let mut w = Workbench::new();
        let original = workspace("Original workspace");
        let mut replacement = workspace("Remaining workspace");
        replacement.root_dir = "/remaining".into();
        w.app
            .state
            .set_workspaces(vec![original, replacement.clone()]);
        w.app.state.daemon_features.worktree_discovery = true;

        let session = if worktree {
            w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
            w.app
                .handle_ui_action(UiAction::WorktreeModalText("topic".into()));
            let UiCommand::DiscoverWorktrees { session, .. } = w.command() else {
                panic!("expected worktree discovery");
            };
            session
        } else {
            w.app.handle_ui_action(UiAction::ToggleAgentPicker);
            0
        };
        w.app
            .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![
                replacement.clone(),
            ]));
        assert_eq!(w.app.state.active_workspace_id, Some(replacement.id));
        assert!(!w.app.state.worktree_modal.open);
        assert!(!w.app.state.picker.open);
        w.app.handle_ui_action(if worktree {
            UiAction::WorktreeModalConfirm
        } else {
            UiAction::PickerConfirm
        });
        assert!(w.idle());

        if worktree {
            w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
            assert!(matches!(w.command(), UiCommand::DiscoverWorktrees { .. }));
            w.app.handle_daemon_event(UiEvent::WorktreesDiscovered {
                session,
                result: Err("stale discovery".into()),
            });
            assert!(w.app.state.worktree_modal.discovery_pending);
            assert!(w.app.state.worktree_modal.discovery_error.is_none());
        }
    }
}

#[test]
fn late_assignment_keeps_new_search_and_still_registers_the_session() {
    const CHILD: &str = "DAEDALUS_TEST_LATE_ASSIGNMENT";
    if std::env::var_os(CHILD).is_none() {
        let profile = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "controller_tests::sessions::late_assignment_keeps_new_search_and_still_registers_the_session",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("DAEDALUS_CONFIG", profile.path().join("config.toml"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    for navigate in [true, false] {
        let mut w = Workbench::new();
        let mut ws = workspace("Launch navigation");
        let initial = ws.panes[0].id;
        ws.panes.truncate(1);
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app.handle_ui_action(UiAction::OpenSessions);
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        let UiCommand::LaunchAssignment {
            assignment,
            navigation,
            ..
        } = w.command()
        else {
            panic!("expected assignment launch");
        };
        if navigate {
            w.app.state.toggle_search(initial);
        }
        let mut summary = w.app.state.panes[&initial].summary.clone();
        summary.id = PaneId::new();
        let pane = summary.id;
        w.app.handle_daemon_event(UiEvent::PaneSpawned {
            summary,
            select_tab: PaneSelection::Preserve,
        });
        w.app.handle_daemon_event(UiEvent::AssignmentStarted {
            workspace_id: id,
            pane_id: pane,
            assignment: assignment.clone(),
            navigation,
        });
        assert!(w.app.state.panes.contains_key(&pane));
        assert_eq!(w.app.state.session_names[&pane], assignment.name);
        assert_eq!(
            daedalus_ui::assignments::load_bindings(id).unwrap()[&pane],
            assignment.id
        );
        assert_eq!(
            w.app.state.search.as_ref().map(|search| search.pane_id),
            navigate.then_some(initial)
        );
        assert_eq!(
            w.app.state.focused_pane_id(),
            Some(if navigate { initial } else { pane })
        );
    }
}

#[test]
fn workspace_launch_opens_workspace_activity() {
    let mut w = Workbench::new();
    let ws = workspace("Workspace activity");
    w.app.state.set_workspaces(vec![ws]);
    w.app.handle_daemon_event(UiEvent::JournalCapability(true));
    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    let menu = &mut w.app.state.action_palette;
    menu.selected_index = menu
        .session_actions
        .as_ref()
        .unwrap()
        .iter()
        .position(|action| action.label() == "Activity")
        .expect("workspace actions should open the full Activity journal");
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        w.app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .is_some_and(|actions| {
                actions
                    .iter()
                    .any(|action| action.label() == "Check for new activity")
            })
    );
}

#[test]
fn workspace_rail_activity_and_sharing_have_distinct_targets() {
    let mut w = Workbench::new();
    let workspace = workspace("Workspace rail activity");
    let workspace_id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.sidebar.override_panel = Some(true);
    w.app.handle_daemon_event(UiEvent::JournalCapability(true));
    w.app.state.daemon_features.workbench = true;
    for scale in [1, 2] {
        let viewport = metrics(1000, scale);
        let layout = w.app.layout_for(viewport);
        let list = layout.sidebar_content.as_ref().unwrap();
        let (_, sharing) = layout.sidebar_sharing.unwrap();
        let (_, activity) = layout.sidebar_activity.unwrap();
        assert!(list.new_worktree.right() <= sharing.x);
        assert!(sharing.right() <= activity.x);
        assert!(activity.right() <= layout.sidebar.unwrap().right());
        assert_eq!(activity.height, sharing.height);
        assert_eq!(layout.sidebar_activity.unwrap().0, workspace_id);
    }
    let viewport = metrics(1000, 1);
    let (_, activity) = w.app.layout_for(viewport).sidebar_activity.unwrap();
    click(&mut w.app, viewport, activity);
    assert!(
        matches!(w.command(), UiCommand::ReadWorkspaceActivity { workspace_id: workspace, .. } if workspace == workspace_id)
    );
}

#[test]
fn workspace_activity_replays_events_between_overlapping_first_reads() {
    use daedalus_proto::{ActivityCursor, ActivityPage};

    let mut w = Workbench::new();
    let workspace = workspace("Overlapping activity baselines");
    let workspace_id = workspace.id;
    let epoch = daedalus_proto::WorkspaceId::new();
    let cursor = |seq| ActivityCursor { epoch, seq };
    w.app.focused = true;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.handle_daemon_event(UiEvent::JournalCapability(true));
    w.app.sync_history_visit();
    let UiCommand::ReadActivity { token, .. } = w
        .app
        .history
        .request(w.app.history.deadline().unwrap())
        .unwrap()
    else {
        panic!("expected recap baseline read");
    };
    w.app.handle_ui_action(UiAction::OpenWorkspaceActivity);
    let UiCommand::ReadWorkspaceActivity {
        cursor: None,
        ticket,
        ..
    } = w.command()
    else {
        panic!("expected first Activity read");
    };
    let baseline = |seq| ActivityPage {
        workspace_id,
        cursor: cursor(seq),
        gap: false,
        entries: vec![],
    };
    w.app.handle_daemon_event(UiEvent::ActivityRead {
        token,
        page: baseline(10),
    });
    w.app.handle_daemon_event(UiEvent::WorkspaceActivityRead {
        workspace_id,
        ticket,
        result: Ok(baseline(11)),
    });
    assert!(
        matches!(w.command(), UiCommand::ReadWorkspaceActivity { cursor: Some(after), .. } if after == cursor(10))
    );
}

#[test]
fn workspace_activity_uses_its_own_cursor_and_opens_the_exact_selected_recording() {
    use daedalus_proto::{
        ActivityCursor, ActivityEntry, ActivityKind, ActivityPage, GridRow, GridSnapshot,
        HistoryPageBounds,
    };
    use daedalus_ui::bridge::AnchoredScrollback;

    let mut w = Workbench::new();
    let workspace = workspace("Recorded activity");
    let workspace_id = workspace.id;
    let agent = workspace.panes[0].id;
    let runner = workspace.panes[2].id;
    let epoch = daedalus_proto::WorkspaceId::new();
    let cursor = |seq| ActivityCursor { epoch, seq };
    let row = |abs_row| GridRow {
        images: Vec::new(),
        abs_row,
        row_index: 0,
        cells: vec![],
        links: vec![],
        wraps: false,
        wrap_column: None,
    };
    w.app.focused = true;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.handle_daemon_event(UiEvent::JournalCapability(true));
    w.app
        .handle_daemon_event(UiEvent::AnchoredScrollbackCapability(true));
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        terminal_modes: Default::default(),
        pane_id: agent,
        seq: 5,
        cols: 80,
        rows: 24,
        cursor: Default::default(),
        rows_data: vec![row(9000)],
        history_generation: 2,
        scrollback_len: 1000,
        insight: None,
        activity: None,
    }));
    w.app.history.visit(Some(workspace_id));
    let UiCommand::ReadActivity { token, .. } = w
        .app
        .history
        .request(w.app.history.deadline().unwrap())
        .unwrap()
    else {
        panic!("expected recap baseline read");
    };
    w.app.handle_daemon_event(UiEvent::ActivityRead {
        token,
        page: ActivityPage {
            workspace_id,
            cursor: cursor(10),
            gap: false,
            entries: vec![ActivityEntry {
                seq: 10,
                at_ms: 0,
                kind: ActivityKind::Git,
            }],
        },
    });
    let recap = w
        .app
        .state
        .recap_rows(w.app.state.active_workspace().unwrap());
    w.commands.try_iter().for_each(drop);
    let open = |w: &mut Workbench, expected| {
        w.app.handle_ui_action(UiAction::OpenWorkspaceActivity);
        let UiCommand::ReadWorkspaceActivity {
            workspace_id: workspace,
            cursor: after,
            ticket,
        } = w.command()
        else {
            panic!("expected a workspace activity read");
        };
        assert_eq!(workspace, workspace_id);
        assert_eq!(after, Some(cursor(expected)));
        ticket
    };
    let recording = |seq, abs_row| ActivityEntry {
        seq,
        at_ms: 0,
        kind: ActivityKind::AgentOutput {
            pane_id: agent,
            abs_row,
            pane_seq: 4,
            history_generation: 2,
        },
    };
    let receive = |w: &mut Workbench, ticket, seq, entries| {
        w.app.handle_daemon_event(UiEvent::WorkspaceActivityRead {
            workspace_id,
            ticket,
            result: Ok(ActivityPage {
                workspace_id,
                cursor: cursor(seq),
                gap: false,
                entries,
            }),
        });
    };
    let entries = |w: &Workbench| {
        w.app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(|row| row.activity_cursor())
            .collect::<Vec<_>>()
    };
    let stale_read = open(&mut w, 10);
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);
    let current = open(&mut w, 10);
    receive(&mut w, stale_read, 11, vec![recording(11, 42)]);
    assert!(entries(&w).is_empty());
    receive(
        &mut w,
        current,
        12,
        vec![recording(11, 102), recording(12, 103)],
    );
    assert_eq!(entries(&w), [cursor(12), cursor(11)]);
    assert_eq!(
        w.app
            .state
            .recap_rows(w.app.state.active_workspace().unwrap()),
        recap
    );
    w.app
        .handle_ui_action(UiAction::ActionPaletteBoundary { end: false });
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let UiCommand::ReadWorkspaceActivity {
        ticket: refresh,
        cursor: Some(after),
        ..
    } = w.command()
    else {
        panic!("refresh should read from the activity cursor without closing the list");
    };
    assert_eq!(after, cursor(12));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        w.idle(),
        "duplicate activation should not restart a pending refresh"
    );
    w.app
        .handle_ui_action(UiAction::ActionPaletteBoundary { end: true });
    receive(&mut w, refresh, 13, vec![recording(13, 104)]);
    let palette = &w.app.state.action_palette;
    assert_eq!(
        palette.session_actions.as_ref().unwrap()[palette.selected_index].activity_cursor(),
        Some(cursor(11))
    );

    let open_recording = |w: &mut Workbench| {
        let palette = &mut w.app.state.action_palette;
        palette.selected_index = palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .position(|row| row.activity_cursor() == Some(cursor(11)))
            .unwrap();
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        assert!(!w.app.state.action_palette.open);
        assert_eq!(w.app.state.focused_pane_id(), Some(agent));
        w.commands
            .try_iter()
            .find_map(|command| match command {
                UiCommand::RequestScrollbackAt {
                    pane_id,
                    ticket,
                    abs_row: 102,
                    history_generation: 2,
                    count,
                } => {
                    assert_eq!(pane_id, agent);
                    assert_eq!(count, w.app.state.panes[&agent].history_page_rows());
                    Some(ticket)
                }
                _ => None,
            })
            .expect("selected recording should request its exact terminal row")
    };
    let reply = |ticket| UiEvent::ScrollbackAt {
        pane_id: agent,
        ticket,
        result: Ok(AnchoredScrollback {
            history_generation: 2,
            total_scrollback: 87,
            offset_from_bottom: Some(86),
            page: Some(HistoryPageBounds {
                offset_from_bottom: 87,
                oldest_offset: 87,
                older_offset: 87,
                newer_offset: 82,
            }),
            rows: vec![row(102)],
        }),
    };
    let old_anchor = open_recording(&mut w);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Runner, runner);
    w.app.handle_daemon_event(reply(old_anchor));
    assert!(w.app.state.panes[&agent].follows_live());
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    w.commands.try_iter().for_each(drop);

    let current = open(&mut w, 13);
    receive(&mut w, current, 13, vec![]);
    let anchor = open_recording(&mut w);
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    w.app.handle_daemon_event(reply(anchor));
    assert!(w.app.state.panes[&agent].follows_live());

    let current = open(&mut w, 13);
    receive(&mut w, current, 13, vec![]);
    let anchor = open_recording(&mut w);
    w.app.handle_daemon_event(reply(anchor));
    assert_eq!(w.app.state.panes[&agent].visible_rows()[0].abs_row, 102);
    assert_eq!(w.app.state.panes[&agent].scroll_offset, 87);

    let current = open(&mut w, 13);
    receive(&mut w, current, 13, vec![]);
    let anchor = open_recording(&mut w);
    assert!(w.app.is_workspace_activity_reply(agent, anchor));
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    assert!(!w.app.is_workspace_activity_reply(agent, anchor));
    assert!(w.idle(), "the oldest history page has no previous page");

    w.app.handle_ui_action(UiAction::ScrollToBottom);
    let current = open(&mut w, 13);
    receive(&mut w, current, 13, vec![]);
    let anchor = open_recording(&mut w);
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id: agent,
        ticket: anchor,
        result: Ok(AnchoredScrollback {
            history_generation: 2,
            total_scrollback: 1000,
            offset_from_bottom: Some(0),
            page: None,
            rows: vec![],
        }),
    });
    assert!(matches!(w.command(), UiCommand::RecoverSnapshot { pane_id } if pane_id == agent));
    w.app.handle_daemon_event(UiEvent::RecoveredSnapshot {
        pane_id: agent,
        snapshot: Some(GridSnapshot {
            terminal_modes: Default::default(),
            pane_id: agent,
            seq: 6,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: vec![row(102)],
            history_generation: 2,
            scrollback_len: 1000,
            insight: None,
            activity: None,
        }),
    });
    assert_eq!(w.app.state.panes[&agent].visible_rows()[0].abs_row, 102);
    assert!(w.idle());
}

#[test]
fn add_agent_can_open_an_unsaved_custom_launch() {
    let mut w = Workbench::new();
    let ws = workspace("Custom agent");
    w.app.state.set_workspaces(vec![ws]);
    w.app.handle_ui_action(UiAction::ToggleAgentPicker);
    let picker = &mut w.app.state.picker;
    picker.selected_index = (0..picker.choice_count())
        .find(|&index| picker.is_custom_choice(index))
        .unwrap();
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.dialog_title(), "Add agent");
    assert!(
        w.idle(),
        "opening the custom form must not launch or write setup"
    );
}

#[test]
fn custom_agent_keeps_arguments_and_reveals_invalid_environment_on_a_short_form() {
    use daedalus_ui::settings::Control;

    let mut w = Workbench::new();
    let ws = workspace("Custom options");
    let workspace_id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.handle_ui_action(UiAction::ToggleAgentPicker);
    let picker = &mut w.app.state.picker;
    picker.selected_index = (0..picker.choice_count())
        .find(|&index| picker.is_custom_choice(index))
        .unwrap();
    w.app.handle_ui_action(UiAction::PickerAdd);

    let settings = &mut w.app.state.settings;
    settings.set_value(Control::Executable, "local-agent");
    settings.set_value(
        Control::LaunchArguments,
        "--profile\nwith spaces\n\n--verbose",
    );
    settings.activate(Control::TerminalLaunchAdvanced);
    settings.set_value(Control::LaunchShell, "/bin/sh");
    settings.set_value(Control::LaunchEnvironment, "broken name");
    settings.activate(Control::TerminalLaunchAdvanced);
    let modal = settings.modal_rect(320., 262., 1.);
    let action = settings.activate(Control::LaunchCustomTerminal);
    assert_eq!(settings.focus, Control::LaunchEnvironment);
    assert_eq!(settings.invalid_field, Some(Control::LaunchEnvironment));
    assert!(
        settings
            .controls(modal)
            .any(|(control, rect)| control == Control::LaunchCustomTerminal
                && rect.y + rect.height <= modal.y + modal.height)
    );
    w.app.handle_settings_action(action);
    assert!(w.idle());

    let settings = &mut w.app.state.settings;
    settings.set_value(
        Control::LaunchEnvironment,
        "PROFILE=local review\nMODE=one=two",
    );
    let action = settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    let UiCommand::CustomTerminalLaunch {
        workspace_id: actual_workspace,
        old_pane_id,
        options,
        ticket,
        ..
    } = w.command()
    else {
        panic!("expected custom agent launch");
    };
    assert_eq!(actual_workspace, workspace_id);
    assert!(old_pane_id.is_none());
    assert_eq!(
        options.command.unwrap(),
        ["local-agent", "--profile", "with spaces", "", "--verbose"]
    );
    assert_eq!(options.shell.as_deref(), Some("/bin/sh"));
    assert_eq!(options.env["PROFILE"], "local review");
    assert_eq!(options.env["MODE"], "one=two");
    assert!(w.idle());
    assert!(w.app.state.settings.is_saving());

    w.app
        .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
            ticket,
            result: Err("Executable missing".into()),
        });
    let settings = &mut w.app.state.settings;
    assert!(settings.open);
    assert_eq!(
        settings.value(Control::LaunchArguments),
        Some("--profile\nwith spaces\n\n--verbose")
    );
    assert_eq!(settings.error.as_deref(), Some("Executable missing"));
    let action = settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    let UiCommand::CustomTerminalLaunch { ticket: retry, .. } = w.command() else {
        panic!("expected custom agent retry");
    };
    assert_ne!(ticket, retry);
    w.app
        .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
            ticket,
            result: Ok(()),
        });
    assert!(w.app.state.settings.is_saving());
    w.app
        .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
            ticket: retry,
            result: Ok(()),
        });
    assert!(!w.app.state.settings.open);
    assert!(w.idle());
}

#[test]
fn custom_replacement_can_retry_only_while_the_reviewed_agent_is_current() {
    use daedalus_ui::settings::Control;

    let mut w = Workbench::new();
    let mut ws = workspace("Custom replacement");
    let workspace_id = ws.id;
    let pane = ws.panes[0].id;
    let mut second = ws.panes[0].clone();
    second.id = PaneId::new();
    let other = second.id;
    ws.panes.push(second);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, pane);
    let navigation = w.app.state.terminal_navigation();
    w.app.open_agent_replacement(pane, navigation);
    let choices = w.app.state.action_palette.session_actions.as_ref().unwrap();
    w.app.state.action_palette.selected_index = choices
        .iter()
        .position(|choice| choice.label() == "Custom command")
        .unwrap();
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.settings.dialog_title(), "Replace agent");
    assert!(
        !w.app
            .state
            .settings
            .enabled(Control::TerminalLaunchAdvanced)
    );
    w.app
        .state
        .settings
        .set_value(Control::Executable, "local-agent");
    for _ in 0..2 {
        let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
        w.app.handle_settings_action(action);
        let UiCommand::CustomTerminalLaunch {
            old_pane_id,
            ticket,
            ..
        } = w.command()
        else {
            panic!("expected replacement of the reviewed agent");
        };
        assert_eq!(old_pane_id, Some(pane));
        w.app
            .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
                ticket,
                result: Err("Executable missing".into()),
            });
    }
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, other);
    let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    assert!(w.idle());
}

fn choose_terminal_preset(settings: &mut daedalus_ui::settings::SettingsDialog, label: &str) {
    let trigger = settings
        .control_order()
        .find(|&control| settings.label(control).starts_with("Preset   "))
        .expect("Add terminal offers a preset picker");
    settings.activate(trigger);
    let choice = settings
        .control_order()
        .find(|&control| settings.label(control) == label)
        .unwrap_or_else(|| panic!("missing terminal preset {label}"));
    settings.activate(choice);
}

#[test]
fn plain_saved_terminal_requests_the_matching_reviewed_launch() {
    use daedalus_ui::settings::Control;

    let mut w = Workbench::new();
    let ws = workspace("Terminal presets");
    let workspace_id = ws.id;
    let service = Assignment {
        id: "local-server".into(),
        name: "Local server".into(),
        role: PaneRole::Service,
        argv: vec!["local-server".into()],
    };
    let runner = runner();
    w.app.project_setups.set_daemon_backed(true);
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![service.clone(), runner.clone()]);
    w.app.state.set_workspaces(vec![ws]);

    for (saved, label, expected_launch) in [
        (
            service,
            "Local server · Saved",
            AssignmentLaunch::ReviewedAssignment,
        ),
        (
            runner,
            "Project checks · Saved",
            AssignmentLaunch::ReviewedRunner,
        ),
    ] {
        w.app.handle_ui_action(UiAction::OpenTerminalLaunch);
        let settings = &mut w.app.state.settings;
        choose_terminal_preset(settings, label);
        let action = settings.activate(Control::LaunchCustomTerminal);
        w.app.handle_settings_action(action);
        let UiCommand::LaunchAssignment {
            workspace_id: actual_workspace,
            assignment,
            launch,
            ticket: Some(ticket),
            ..
        } = w.command()
        else {
            panic!("a plain saved preset must launch with a form ticket");
        };
        assert_eq!(actual_workspace, workspace_id);
        assert_eq!(assignment, saved);
        assert_eq!(launch, expected_launch);
        assert!(w.app.state.settings.is_saving());
        assert!(w.idle(), "the form only launches the reviewed assignment");
        w.app
            .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
                ticket,
                result: Ok(()),
            });
        assert!(!w.app.state.settings.open);
    }
}

#[test]
fn saved_terminal_overrides_use_reviewed_argv_and_reject_a_changed_assignment() {
    use daedalus_ui::settings::Control;

    let mut w = Workbench::new();
    let ws = workspace("Terminal presets");
    let workspace_id = ws.id;
    let other = workspace("Other workspace");
    let other_id = other.id;
    let mut saved = runner();
    saved.argv = vec!["local-check".into(), "  with spaces  ".into(), "".into()];
    w.app.project_setups.set_daemon_backed(true);
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![saved.clone()]);
    w.app.state.set_workspaces(vec![ws, other]);

    let choose_saved_with_overrides = |w: &mut Workbench| {
        w.app.handle_ui_action(UiAction::OpenTerminalLaunch);
        let settings = &mut w.app.state.settings;
        choose_terminal_preset(settings, "Project checks · Saved");
        assert!(settings.label(Control::Role).contains("Runner"));
        assert!(!settings.enabled(Control::Role));
        assert!(!settings.enabled(Control::Executable));
        settings.activate(Control::TerminalLaunchAdvanced);
        settings.set_value(Control::LaunchShell, "/bin/sh");
        settings.set_value(Control::LaunchEnvironment, "MODE=local review");
    };

    choose_saved_with_overrides(&mut w);
    let mut changed = saved.clone();
    changed.argv[1] = "changed arguments".into();
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![changed]);
    let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    assert!(w.idle(), "a stale saved preset must never spawn");
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .is_some_and(|error| { error.contains("saved assignment changed") })
    );

    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![saved.clone()]);
    choose_saved_with_overrides(&mut w);
    let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
    w.app.state.select_workspace(other_id);
    w.app.handle_settings_action(action);
    assert!(
        w.idle(),
        "an old form must never spawn in another workspace"
    );

    w.app.state.select_workspace(workspace_id);
    choose_saved_with_overrides(&mut w);
    let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    let UiCommand::CustomTerminalLaunch {
        workspace_id: actual_workspace,
        role: PaneRole::Runner,
        old_pane_id: None,
        options,
        ..
    } = w.command()
    else {
        panic!("one-off overrides must use a direct Runner launch");
    };
    assert_eq!(actual_workspace, workspace_id);
    assert_eq!(options.command, Some(saved.argv.clone()));
    assert_eq!(options.shell.as_deref(), Some("/bin/sh"));
    assert_eq!(options.env["MODE"], "local review");
    assert_eq!(w.app.project_setups.load(workspace_id).unwrap(), [saved]);
    assert!(w.idle(), "one-off overrides must never save setup");
}

#[test]
fn workspace_launch_opens_add_terminal_for_the_focused_role() {
    use daedalus_ui::settings::Control;

    let mut w = Workbench::new();
    let mut ws = workspace("One-off terminal");
    let workspace_id = ws.id;
    let mut service = ws.panes[0].clone();
    service.id = PaneId::new();
    service.role = PaneRole::Service;
    let service_id = service.id;
    let mut runner = service.clone();
    runner.id = PaneId::new();
    runner.role = PaneRole::Runner;
    let runner_id = runner.id;
    ws.panes.push(service.clone());
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Service, service_id);
    w.app.open_workspace_actions();
    let choices = w.app.state.action_palette.session_actions.as_ref().unwrap();
    w.app.state.action_palette.selected_index = choices
        .iter()
        .position(|choice| choice.label() == "Add terminal")
        .expect("Workspace Launch offers one-off terminals");
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.settings.dialog_title(), "Add terminal");
    assert!(
        w.app
            .state
            .settings
            .label(Control::Role)
            .contains("Service")
    );
    assert!(w.idle(), "opening the form must not spawn or save anything");

    let settings = &mut w.app.state.settings;
    settings.activate(Control::Role);
    assert_eq!(
        settings.picker_option_selected(Control::ChooseRole(PaneRole::Service)),
        Some(true)
    );
    settings.activate(Control::ChooseRole(PaneRole::Runner));
    choose_terminal_preset(settings, "Custom command");
    settings.set_value(Control::Executable, "local-check");
    settings.set_value(Control::LaunchArguments, "--profile\nwith spaces");
    settings.activate(Control::TerminalLaunchAdvanced);
    settings.set_value(Control::LaunchShell, "/bin/sh");
    settings.set_value(Control::LaunchEnvironment, "MODE=review");
    let action = settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    let UiCommand::CustomTerminalLaunch {
        workspace_id: actual_workspace,
        role: PaneRole::Runner,
        old_pane_id: None,
        options,
        ticket,
        navigation,
        ..
    } = w.command()
    else {
        panic!("one-off command must start a Runner in the current workspace");
    };
    assert_eq!(actual_workspace, workspace_id);
    assert_eq!(
        options.command.unwrap(),
        ["local-check", "--profile", "with spaces"]
    );
    assert_eq!(options.shell.as_deref(), Some("/bin/sh"));
    assert_eq!(options.env["MODE"], "review");
    assert!(w.idle(), "the one-off terminal does not write setup");
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: runner,
        select_tab: PaneSelection::IfCurrent(navigation),
    });
    w.app
        .handle_daemon_event(UiEvent::CustomTerminalLaunchFinished {
            ticket,
            result: Ok(()),
        });
    assert_eq!(w.app.state.focused_pane_id(), Some(runner_id));

    w.app
        .state
        .select_session(workspace_id, PaneRole::Service, service_id);
    w.app.handle_ui_action(UiAction::OpenTerminalLaunch);
    let action = w.app.state.settings.activate(Control::LaunchCustomTerminal);
    w.app.handle_settings_action(action);
    let UiCommand::CustomTerminalLaunch {
        workspace_id: workspace,
        role: PaneRole::Service,
        old_pane_id: None,
        options,
        navigation,
        ..
    } = w.command()
    else {
        panic!("one-off default shell must start a Service");
    };
    assert_eq!(workspace, workspace_id);
    assert!(options.command.is_none());
    assert!(w.idle());

    w.app
        .state
        .select_session(workspace_id, PaneRole::Runner, runner_id);
    service.id = PaneId::new();
    let spawned_service = service.id;
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: service,
        select_tab: PaneSelection::IfCurrent(navigation),
    });
    assert!(w.app.state.panes.contains_key(&spawned_service));
    assert_eq!(w.app.state.focused_pane_id(), Some(runner_id));
    assert_eq!(
        w.app.state.pane_id_for_role(PaneRole::Service),
        Some(service_id)
    );
}

#[test]
fn launch_named_targets_rejects_a_changed_focused_terminal() {
    let mut w = Workbench::new();
    let mut ws = workspace("Named agents");
    let workspace_id = ws.id;
    let first = ws.panes[0].id;
    ws.panes[0].session_name = Some("Review agent".into());
    let mut other = ws.panes[0].clone();
    other.id = PaneId::new();
    other.session_name = Some("Second agent".into());
    let second = other.id;
    ws.panes.push(other);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, first);

    let review = |w: &mut Workbench, label: &str| {
        w.app.handle_ui_action(UiAction::ToggleAgentPicker);
        let picker = &mut w.app.state.picker;
        picker.selected_index = (0..picker.choice_count())
            .find(|&index| picker.option_label(index) == label)
            .unwrap();
        w.app.handle_ui_action(UiAction::PickerAdd);
        assert!(w.app.state.action_palette.is_replace_agent_picker());
    };
    review(&mut w, "Replace focused terminal · Review agent");
    let tree =
        crate::accessibility::workbench_tree(&w.app.state, 720., 480., 1., &mut Default::default());
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.description() == Some("Replacing stops Review agent’s process."))
    );
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, second);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle());
    review(&mut w, "Replace focused terminal · Second agent");
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(matches!(w.command(), UiCommand::ReplaceAgentPreset {
        workspace_id: workspace, old_pane_id: Some(old_pane), ..
    } if workspace == workspace_id && old_pane == second));
}

#[test]
fn agent_picker_adds_or_replaces_only_the_reviewed_saved_agent() {
    use accesskit::{Action, ActionRequest, TreeId};

    let mut w = Workbench::new();
    let ws = workspace("Saved Agent picker");
    let other = workspace("Other workspace");
    let other_id = other.id;
    let workspace_id = ws.id;
    let pane = ws.panes[0].id;
    let mut saved = Assignment {
        id: "agent-review".into(),
        name: "Code reviewer".into(),
        role: PaneRole::Agent,
        argv: vec!["local-agent".into(), "with spaces".into()],
    };
    w.app.project_setups.set_daemon_backed(true);
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![runner(), saved.clone()]);
    w.app.state.set_workspaces(vec![ws, other]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, pane);

    let select_saved = |workbench: &mut Workbench| {
        workbench.app.handle_ui_action(UiAction::ToggleAgentPicker);
        let picker = &mut workbench.app.state.picker;
        let names: Vec<_> = (0..picker.choice_count())
            .map(|index| (index, picker.option_label(index)))
            .collect();
        assert!(
            !names
                .iter()
                .any(|(_, label)| label.contains("Project checks"))
        );
        picker.selected_index = names
            .iter()
            .find(|(_, label)| label == "Code reviewer · Saved")
            .expect("Add agent displays the saved Agent assignment")
            .0;
    };
    select_saved(&mut w);
    saved.argv[1] = "changed arguments".into();
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![runner(), saved.clone()]);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(w.idle(), "the original picker choice no longer matches");

    select_saved(&mut w);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(matches!(w.command(), UiCommand::LaunchAssignment {
        workspace_id: workspace, assignment, launch: AssignmentLaunch::ReviewedAssignment, ..
    } if workspace == workspace_id && assignment == saved));
    select_saved(&mut w);
    w.app.handle_ui_action(UiAction::PickerConfirm);
    assert!(matches!(w.command(), UiCommand::ReplaceSavedAgent {
        workspace_id: workspace, old_pane_id: Some(old_pane), assignment, ..
    } if workspace == workspace_id && old_pane == pane && assignment == saved));
    select_saved(&mut w);
    w.app.state.picker.selected_index = 0;
    let compact = ViewportMetrics {
        size: (420, 168).into(),
        ..metrics(420, 1)
    };
    let mut controls = crate::accessibility::TerminalControls::default();
    let picker_tree =
        crate::accessibility::workbench_tree(&w.app.state, 420., 168., 1., &mut controls);
    let (row, node) = picker_tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Code reviewer · Saved"))
        .unwrap();
    assert!(
        node.bounds().is_none(),
        "a saved agent can start below the fold"
    );
    let request = |action| ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: *row,
        data: None,
    };
    assert_eq!(
        controls.choice_action(&mut w.app.state, &request(Action::Focus)),
        Some(UiAction::Ignore)
    );
    let picker_tree =
        crate::accessibility::workbench_tree(&w.app.state, 420., 168., 1., &mut controls);
    let bounds = picker_tree
        .nodes
        .iter()
        .find(|(id, _)| id == row)
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert_eq!(picker_tree.focus, *row);
    assert_eq!(
        controls.choice_action(&mut w.app.state, &request(Action::Click)),
        Some(UiAction::PickerAdd)
    );
    let target = Rect::new(
        bounds.x0 as f32,
        bounds.y0 as f32,
        bounds.width() as f32,
        bounds.height() as f32,
    );
    click(&mut w.app, compact, target);
    assert!(matches!(w.command(), UiCommand::LaunchAssignment {
        workspace_id: workspace, assignment, launch: AssignmentLaunch::ReviewedAssignment, ..
    } if workspace == workspace_id && assignment == saved));

    select_saved(&mut w);
    w.app.state.select_workspace(other_id);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(w.idle());
}

#[test]
fn terminal_actions_replace_the_selected_agent_with_a_pointer() {
    let mut w = Workbench::new();
    let mut ws = workspace("Replace agent");
    let workspace_id = ws.id;
    let mut agent = ws.panes[0].clone();
    agent.id = PaneId::new();
    let selected = agent.id;
    ws.panes.push(agent);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, selected);
    let viewport = metrics(1000, 1);
    w.app
        .activate_terminal_tool(daedalus_ui::layout::TerminalTool::Actions);
    let actions = w.app.state.action_palette.session_actions.as_ref().unwrap();
    assert!(
        actions
            .iter()
            .any(|action| action.label() == "Agent presets")
    );
    let replace = actions
        .iter()
        .position(|action| action.label() == "Replace agent")
        .expect("Terminal actions should offer Replace agent");
    let (menu, _) = action_palette_layout(1000., 550., 1., actions.len(), 0);
    click(&mut w.app, viewport, picker_item_rect(menu, replace, 1.));
    assert!(w.app.state.action_palette.is_replace_agent_picker());
    let picker = daedalus_ui::layout::picker::choice_picker_layout(
        1000.,
        550.,
        1.,
        w.app.state.palette_len(),
        w.app.state.action_palette.selected_index,
        false,
    );
    click(&mut w.app, viewport, picker.row(0));
    assert!(matches!(
        w.command(),
        UiCommand::ReplaceAgentPreset { workspace_id: workspace, old_pane_id: Some(pane), .. }
            if workspace == workspace_id && pane == selected
    ));

    w.app.handle_ui_action(UiAction::ToggleAgentPicker);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(matches!(w.command(), UiCommand::AddAgent { .. }));
}

#[test]
fn terminal_replacement_rechecks_the_exact_saved_agent_assignment() {
    let mut w = Workbench::new();
    let mut ws = workspace("Saved agent replacement");
    let workspace_id = ws.id;
    let pane = ws.panes[0].id;
    let mut second = ws.panes[0].clone();
    second.id = PaneId::new();
    let other = second.id;
    ws.panes.push(second);
    let saved = Assignment {
        id: "review".into(),
        name: "Code reviewer".into(),
        role: PaneRole::Agent,
        argv: vec!["review".into(), "--profile".into(), "safe defaults".into()],
    };
    w.app.project_setups.set_daemon_backed(true);
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![saved.clone(), runner()]);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, pane);

    let open = |w: &mut Workbench| {
        w.app
            .activate_terminal_tool(daedalus_ui::layout::TerminalTool::Actions);
        let actions = w.app.state.action_palette.session_actions.as_ref().unwrap();
        w.app.state.action_palette.selected_index = actions
            .iter()
            .position(|action| action.label() == "Replace agent")
            .unwrap();
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        let choices = w
            .app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .expect("replacement should offer saved Agent assignments");
        assert!(
            !choices
                .iter()
                .any(|action| action.label().contains("Project checks"))
        );
        w.app.state.action_palette.selected_index = choices
            .iter()
            .position(|choice| choice.label() == "Code reviewer · Saved")
            .expect("saved Agent assignment");
    };
    open(&mut w);
    let mut changed = saved;
    changed.argv[2] = "new defaults".into();
    w.app
        .project_setups
        .workspace_changed(workspace_id, vec![changed.clone(), runner()]);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        w.idle(),
        "the opened choice must not retarget changed arguments"
    );

    open(&mut w);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, other);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        w.idle(),
        "the opened choice must not retarget a newer terminal"
    );

    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, pane);
    open(&mut w);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::ReplaceSavedAgent { workspace_id: workspace, old_pane_id: Some(old), assignment, .. }
            if workspace == workspace_id && old == pane && assignment == changed
    ));
}

#[test]
fn late_agent_launch_keeps_a_newer_agent_tab_selected() {
    for (add, navigate) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut w = Workbench::new();
        let mut ws = workspace("Agent navigation");
        let original = ws.panes[0].clone();
        let mut newer = original.clone();
        newer.id = PaneId::new();
        ws.panes.push(newer.clone());
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .state
            .select_session(original.workspace_id, PaneRole::Agent, original.id);
        w.app.handle_ui_action(UiAction::ToggleAgentPicker);
        w.app.handle_ui_action(if add {
            UiAction::PickerAdd
        } else {
            UiAction::PickerConfirm
        });
        let navigation = match w.command() {
            UiCommand::AddAgent { navigation, .. } if add => navigation,
            UiCommand::ReplaceAgentPreset { navigation, .. } if !add => navigation,
            command => panic!("unexpected picker command: {command:?}"),
        };
        if navigate {
            w.app.state.focus_role_shortcut(PaneRole::Agent);
            assert_eq!(w.app.state.focused_pane_id(), Some(newer.id));
        }

        let mut summary = original.clone();
        summary.id = PaneId::new();
        let pane = summary.id;
        w.app.handle_daemon_event(UiEvent::PaneSpawned {
            summary,
            select_tab: PaneSelection::IfCurrent(navigation),
        });
        if !add {
            w.app.handle_daemon_event(UiEvent::PaneClosed {
                pane_id: original.id,
            });
        }
        assert!(w.app.state.panes.contains_key(&pane));
        assert_eq!(
            w.app.state.focused_pane_id(),
            Some(if navigate { newer.id } else { pane })
        );
    }
}

#[test]
fn saved_non_runner_sessions_request_the_exact_named_assignment() {
    for (role, daemon_backed, expected) in [
        (PaneRole::Agent, true, AssignmentLaunch::ReviewedAssignment),
        (
            PaneRole::Service,
            true,
            AssignmentLaunch::ReviewedAssignment,
        ),
        (PaneRole::Service, false, AssignmentLaunch::Direct),
    ] {
        let assignment = Assignment {
            id: "named-session".into(),
            name: "Named session".into(),
            role,
            argv: vec!["sh".into(), "-c".into(), "echo Named session".into()],
        };
        let mut ws = workspace("Saved session identity");
        let workspace_id = ws.id;
        ws.panes.clear();
        ws.setup = Some(vec![assignment.clone()]);
        let mut w = Workbench::new();
        w.app.project_setups = ProjectSetups::in_dir(w.root.path().join("settings"));
        w.app.project_setups.set_daemon_backed(daemon_backed);
        if daemon_backed {
            w.app.project_setups.absorb(std::slice::from_ref(&ws));
        } else {
            ws.setup = None;
            let (_, baseline) = w
                .app
                .project_setups
                .settings_draft(workspace_id, Vec::new())
                .unwrap();
            assert!(
                w.app
                    .project_setups
                    .save_settings(workspace_id, vec![assignment.clone()], &baseline)
                    .unwrap()
                    .is_none()
            );
        }
        w.app.state.set_workspaces(vec![ws]);

        w.app.handle_ui_action(UiAction::OpenSessions);
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        assert!(matches!(w.command(), UiCommand::LaunchAssignment {
            workspace_id: target, assignment: launched, launch, ..
        } if target == workspace_id && launched == assignment && launch == expected));
    }
}

#[test]
fn empty_setup_can_launch_a_shell_without_writing_settings() {
    let mut w = Workbench::new();
    let mut ws = workspace("No saved setup");
    ws.panes.clear();
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.config.default_agent = AgentPreset::Shell;
    w.app.project_setups = ProjectSetups::in_dir(w.root.path().join("settings"));
    w.app.handle_ui_action(UiAction::OpenSessions);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::LaunchAssignment { workspace_id, assignment, launch: AssignmentLaunch::Direct, .. }
            if workspace_id == id && assignment.role == PaneRole::Agent && assignment.argv.is_empty()
    ));
    assert!(!w.root.path().join("settings").exists());
}

fn manifest_sessions(setup: Option<Vec<Assignment>>) -> Workbench {
    let mut w = Workbench::new();
    let mut ws = workspace("Manifest sessions");
    ws.panes.clear();
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        agent_preset: Some("shell".into()),
        service_command: Some(vec!["server".into()]),
        ..Default::default()
    });
    ws.setup = setup;
    w.app.project_setups.set_daemon_backed(true);
    w.app.project_setups.absorb(std::slice::from_ref(&ws));
    w.app.state.set_workspaces(vec![ws]);
    w.app.handle_ui_action(UiAction::OpenSessions);
    w
}

#[test]
fn manifest_shell_and_service_are_both_launchable() {
    use daedalus_ui::state::SessionAction;
    let mut w = manifest_sessions(None);
    let actions = w
        .app
        .state
        .action_palette
        .session_actions
        .as_deref()
        .unwrap();
    let [
        SessionAction::Launch {
            assignment: shell, ..
        },
        SessionAction::Launch {
            assignment: service,
            ..
        },
    ] = actions
    else {
        panic!("expected Shell and Service launch choices, got {actions:?}");
    };
    assert!(shell.uses_default_shell());
    assert_eq!(service.role, PaneRole::Service);
    assert_eq!(service.argv, ["server"]);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment.uses_default_shell())
    );
}

#[test]
fn explicit_empty_setup_keeps_launch_shell_fallback() {
    let mut w = manifest_sessions(Some(Vec::new()));
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment.argv.is_empty())
    );
}

#[test]
fn saved_command_overrides_manifest_targets() {
    let saved = Assignment {
        id: "custom-service".into(),
        name: "Custom service".into(),
        role: PaneRole::Service,
        argv: vec!["other-server".into()],
    };
    let mut w = manifest_sessions(Some(vec![saved.clone()]));
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment == saved)
    );
}

#[test]
fn saved_manifest_shell_round_trips_through_launch() {
    let shell = Assignment {
        id: "manifest-agent".into(),
        name: "Agent".into(),
        role: PaneRole::Agent,
        argv: vec!["shell".into()],
    };
    let mut w = manifest_sessions(Some(vec![shell.clone()]));
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment == shell && assignment.uses_default_shell())
    );
}

#[test]
fn forwarding_a_reviewed_runner_failure_keeps_its_source_and_chosen_agent() {
    let mut w = Workbench::new();
    let mut project = workspace("Failed runners");
    let workspace_id = project.id;
    project.panes[2].has_failure_trace = true;
    let other_runner = project.panes[2].id;
    let mut reviewed = project.panes[2].clone();
    reviewed.id = PaneId::new();
    let runner = reviewed.id;
    let mut recipient = project.panes[0].clone();
    recipient.id = PaneId::new();
    let agent = recipient.id;
    project.panes.extend([reviewed, recipient]);
    w.app.state.set_workspaces(vec![project]);
    w.app.state.session_names.insert(agent, "Reviewer".into());
    w.app
        .state
        .select_session(workspace_id, PaneRole::Runner, other_runner);
    assert_eq!(
        w.app.state.pane_id_for_role(PaneRole::Runner),
        Some(other_runner)
    );

    w.app.state.settings.open_runner_failure(
        workspace_id,
        daedalus_proto::FailureTrace {
            pane_id: runner,
            exit_code: 9,
            command: None,
            cwd: None,
            output: "Failed checks".into(),
            captured_at_ms: 7,
            git_branch: None,
            git_diff_stat: None,
            runner_assignment: None,
        },
    );
    let action = w
        .app
        .state
        .settings
        .activate(daedalus_ui::settings::Control::RunnerRecipient);
    w.app.handle_settings_action(action);
    assert!(w.app.state.settings.open);
    let choices = w.app.state.failure_recipients().unwrap();
    assert_eq!(choices.runner, runner);
    let index = choices.agents.iter().position(|&id| id == agent).unwrap();
    w.app.state.select_failure_recipient(index);
    w.app.handle_ui_action(UiAction::FailureRecipientConfirm);
    assert!(w.app.state.settings.open);
    assert!(w.app.state.failure_recipients().is_none());
    assert!(w.idle(), "choosing a recipient must not forward the report");
    let tree = crate::accessibility::workbench_tree(
        &w.app.state,
        1100.,
        640.,
        1.,
        &mut crate::accessibility::TerminalControls::default(),
    );
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::ComboBox
            && node.label() == Some("Send to agent")
            && node.value() == Some("Reviewer")
    }));
    assert_eq!(w.app.state.runner_report_recipient(), Ok(Some(agent)));

    let status = w.app.state.panes[&agent].summary.status;
    w.app.state.panes.get_mut(&agent).unwrap().summary.status =
        PaneStatus::Exited { code: Some(0) };
    let action = w
        .app
        .state
        .settings
        .activate(daedalus_ui::settings::Control::ForwardOutput);
    w.app.handle_settings_action(action);
    assert!(w.app.state.settings.open);
    assert!(
        w.idle(),
        "an exited recipient must not be replaced or forwarded to"
    );
    assert!(w.app.state.settings.error.is_some());
    w.app.state.panes.get_mut(&agent).unwrap().summary.status = status;
    let connected = w.app.bridge.take();
    w.app.bridge = Some(Box::new(|_| false));
    let action = w
        .app
        .state
        .settings
        .activate(daedalus_ui::settings::Control::ForwardOutput);
    w.app.handle_settings_action(action);
    assert!(
        w.app.state.settings.open,
        "a rejected send must preserve the report"
    );
    assert_eq!(w.app.state.runner_report_recipient(), Ok(Some(agent)));
    assert_eq!(w.app.state.focused_pane_id(), Some(other_runner));
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Reconnect"))
    );
    w.app.bridge = connected;
    let action = w
        .app
        .state
        .settings
        .activate(daedalus_ui::settings::Control::ForwardOutput);
    w.app.handle_settings_action(action);
    assert!(!w.app.state.settings.open);
    assert!(
        matches!(w.command(), UiCommand::ForwardRunnerFailureToAgent {
        runner_pane_id, agent_pane_id,
    } if runner_pane_id == runner && agent_pane_id == agent)
    );
}

#[test]
fn runner_failure_and_local_consent_only_reruns_the_recorded_saved_assignment() {
    use daedalus_proto::{Assignment, FailureTrace};
    use daedalus_ui::{bridge::AssignmentLaunch, settings::Control};

    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let mut current = workspace("Runner provenance");
    let id = current.id;
    let runner = current.panes[2].id;
    let agent = current.panes[0].id;
    current.panes[2].has_failure_trace = true;
    current.panes[2].last_exit_code = Some(9);
    let known = Assignment {
        id: "release-gate".into(),
        name: "Release gate check".into(),
        role: PaneRole::Runner,
        argv: vec!["run-check".into(), "--release".into()],
    };
    let sibling = Assignment {
        id: "sibling-check".into(),
        argv: vec!["run-check".into(), "--fast".into()],
        ..known.clone()
    };
    current.setup = Some(vec![sibling, known.clone()]);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![current]));
    let trace = FailureTrace {
        pane_id: runner,
        command: Some("run-check --release".into()),
        exit_code: 9,
        cwd: None,
        output: "Expected marker absent".into(),
        captured_at_ms: 0,
        git_branch: Some("main".into()),
        git_diff_stat: None,
        runner_assignment: None,
    };
    w.app.state.open_runner_report(id, trace.clone());
    assert!(!w.app.state.settings.enabled(Control::RerunOutput));
    let mut reviewed = trace;
    reviewed.runner_assignment = Some(known.clone());
    w.app.state.open_runner_report(id, reviewed.clone());
    assert!(w.app.state.settings.enabled(Control::RerunOutput));
    assert_eq!(
        w.app.state.settings.heading(),
        "Release gate check · Exit 9"
    );
    let action = w.app.state.settings.activate(Control::RerunOutput);
    w.app.handle_settings_action(action);
    assert!(matches!(w.command(),
        UiCommand::LaunchAssignment { workspace_id, assignment, launch: AssignmentLaunch::ReviewedRunner, .. }
            if workspace_id == id && assignment == known
    ));

    w.app.state.open_runner_report(id, reviewed);
    assert_eq!(w.app.state.runner_report_recipient(), Ok(Some(agent)));
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: agent });
    let action = w.app.state.settings.activate(Control::ForwardOutput);
    w.app.handle_settings_action(action);
    assert!(w.app.state.settings.open);
    assert!(w.idle());
}

#[test]
fn runner_failure_output_does_not_interrupt_a_newer_terminal_navigation() {
    use daedalus_proto::FailureTrace;
    use daedalus_ui::state::SessionAction;

    enum Navigation {
        Current,
        Tab,
        Workspace,
    }
    for navigation in [Navigation::Tab, Navigation::Workspace, Navigation::Current] {
        let mut w = Workbench::new();
        let mut failed = workspace("Failed Runner");
        let original_workspace = failed.id;
        let mut other_agent = failed.panes[0].clone();
        other_agent.id = PaneId::new();
        let runner = &mut failed.panes[2];
        runner.status = PaneStatus::Exited { code: Some(9) };
        runner.has_failure_trace = true;
        let pane_id = runner.id;
        let agent_id = failed.panes[0].id;
        failed.panes.push(other_agent);
        let other = workspace("Different workspace");
        let other_id = other.id;
        w.app.state.set_workspaces(vec![failed, other]);

        w.app.handle_ui_action(UiAction::OpenSessions);
        let actions = w.app.state.action_palette.session_actions.as_ref().unwrap();
        let index = actions
            .iter()
            .position(
                |action| matches!(action, SessionAction::ViewFailure(pane, _) if *pane == pane_id),
            )
            .unwrap();
        w.app.state.action_palette.selected_index = index;
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        let UiCommand::InspectFailureTrace {
            pane_id: target,
            ticket,
        } = w.command()
        else {
            panic!("reviewing a failed Runner must read its trace");
        };
        assert_eq!(target, pane_id);

        let trace = FailureTrace {
            pane_id,
            exit_code: 9,
            command: None,
            cwd: None,
            output: "failed checks".into(),
            captured_at_ms: 7,
            git_branch: None,
            git_diff_stat: None,
            runner_assignment: None,
        };
        w.app.handle_daemon_event(UiEvent::RunnerFailureTrace {
            pane_id,
            ticket: uuid::Uuid::new_v4(),
            result: Box::new(Ok(Some(trace.clone()))),
        });
        assert!(!w.app.state.settings.open);
        let active = match navigation {
            Navigation::Workspace => {
                w.app.state.select_workspace(other_id);
                other_id
            }
            Navigation::Tab => {
                w.app.activate_session(HitTarget::SelectSession(agent_id));
                assert_eq!(w.app.state.focused_pane_id(), Some(agent_id));
                original_workspace
            }
            Navigation::Current => original_workspace,
        };
        w.app.handle_daemon_event(UiEvent::RunnerFailureTrace {
            pane_id,
            ticket,
            result: Box::new(Ok(Some(trace))),
        });
        assert_eq!(w.app.state.active_workspace_id, Some(active));
        assert_eq!(
            w.app.state.settings.open,
            matches!(navigation, Navigation::Current)
        );
        assert!(w.app.runner_failure_ticket.is_none());
    }
}
