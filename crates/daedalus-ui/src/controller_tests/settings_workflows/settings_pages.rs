use super::*;

#[test]
fn rail_sharing_opens_the_existing_settings_for_the_visible_workspace() {
    use accesskit::{Action, ActionRequest, Role, TreeId};

    let mut w = Workbench::new();
    let first = workspace("Frontend");
    let second = workspace("Backend");
    let (first_id, second_id) = (first.id, second.id);
    w.app.state.set_workspaces(vec![first, second]);
    w.app.state.select_workspace(first_id);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let viewport = ViewportMetrics {
        size: (1120, 720).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let mut controls = accessibility::TerminalControls::default();
    let sharing_request = |app: &DaedalusApp, controls: &mut accessibility::TerminalControls| {
        let layout = app.layout_for(viewport);
        let tree = accessibility::workbench_tree_with_layout(
            &app.state,
            1120.,
            720.,
            1.,
            controls,
            None,
            Some(&layout),
        );
        let (target_node, sharing) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Sharing"))
            .expect("workspace rail Sharing button");
        let bounds = sharing.bounds().unwrap();
        let list = layout.sidebar_content.as_ref().unwrap();
        assert!(bounds.x0 >= f64::from(list.new_worktree.right()));
        assert!(bounds.x1 <= f64::from(layout.sidebar.unwrap().right()));
        let hit = daedalus_ui::layout::hit_test(
            &layout,
            app.state.workspaces.len(),
            1.,
            8.,
            16.,
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        assert_eq!(
            hit,
            daedalus_ui::layout::HitTarget::SidebarSharing(app.state.active_workspace_id.unwrap())
        );
        ActionRequest {
            action: Action::Click,
            target_node: *target_node,
            target_tree: TreeId::ROOT,
            data: None,
        }
    };
    let first_request = sharing_request(&w.app, &mut controls);
    let stale = accessibility::action(&w.app.state, &first_request, &controls).unwrap();
    w.app.state.select_workspace(second_id);
    w.app.handle_ui_action(stale);
    assert!(!w.app.state.settings.open);
    let second_request = sharing_request(&w.app, &mut controls);
    assert!(accessibility::action(&w.app.state, &first_request, &controls).is_none());
    let current = accessibility::action(&w.app.state, &second_request, &controls).unwrap();
    w.app.handle_ui_action(current);
    assert_eq!(w.app.state.settings.widget_workspace, Some(second_id));
    assert_eq!(w.app.state.settings.heading(), "Workspace sharing");
    assert_eq!(w.app.state.settings.focus, Control::CustomPath);
}

#[test]
fn workspace_settings_save_name_and_exact_split_without_touching_other_settings() {
    let workspace = workspace("Orbit");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    let base = workbench_snapshot(4);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(base)),
    );
    apply_control(&mut w, Control::WorkspacePage);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::Save);
    assert!(w.commands.try_recv().is_err());
    let dialog = &mut w.app.state.settings;
    assert_eq!(dialog.value(Control::WorkspaceName), Some("Workbench"));
    assert_eq!(dialog.value(Control::WorkspaceSplitWidth), Some("55"));
    dialog.set_value(Control::WorkspaceName, " Orbit release ");
    dialog.set_value(Control::WorkspaceSplitWidth, "61.4");
    apply_control(&mut w, Control::WorkspaceSplit);

    let mut latest = snapshot_with_runner_label(5, "Keep this widget");
    latest
        .document
        .layout
        .splits
        .extend([("right_row".into(), 477), ("future_split".into(), 502)]);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(latest.clone())),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::Save);
    let UiCommand::Workbench {
        workspace_id,
        operation,
        request,
    } = w.command()
    else {
        panic!("expected a workspace settings write");
    };
    let ClientMessage::UpdateWorkbench {
        revision,
        document,
        layout_only: false,
        edit: None,
        ..
    } = *request
    else {
        panic!("expected an atomic name and layout update");
    };
    assert_eq!((workspace_id, revision), (id, 5));
    let mut expected = latest.document;
    expected.name = "Orbit release".into();
    expected.layout.split_view = true;
    expected.layout.splits.insert("column".into(), 614);
    assert_eq!(document, expected);
    assert!(w.app.state.settings.is_saving());
    assert_eq!(w.app.state.active_workspace().unwrap().name, "Workbench");

    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 6,
            document,
            repo_baseline: None,
        })),
    );
    assert_eq!(
        w.app.state.active_workspace().unwrap().name,
        "Orbit release"
    );
    assert!(!w.app.state.zoomed());
    assert_eq!(
        w.app.state.settings.value(Control::WorkspaceName),
        Some("Orbit release")
    );
    assert!(!w.app.state.settings.is_saving());
}

#[test]
fn workspace_settings_keep_the_draft_on_conflict_and_load_current_explicitly() {
    let workspace = workspace("Orbit");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    let baseline = workbench_snapshot(4);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(baseline)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::WorkspacePage);
    w.app
        .state
        .settings
        .set_value(Control::WorkspaceSplitWidth, "61.45");
    apply_control(&mut w, Control::Save);
    assert_eq!(
        w.app.state.settings.invalid_field,
        Some(Control::WorkspaceSplitWidth)
    );
    assert!(w.commands.try_recv().is_err());
    w.app
        .state
        .settings
        .set_value(Control::WorkspaceSplitWidth, "61.4");
    apply_control(&mut w, Control::Save);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected a workspace settings write");
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::WorkspaceSettings(u64::MAX),
        Ok(ResponsePayload::Workbench(workbench_snapshot(99))),
    );
    assert!(w.app.state.settings.is_saving());
    let mut current = workbench_snapshot(5);
    current.document.layout.splits.insert("column".into(), 730);
    let before_conflict = w.app.state.settings.revision();
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkbenchConflict(current)),
    );
    assert_eq!(
        w.app.state.settings.value(Control::WorkspaceSplitWidth),
        Some("61.4")
    );
    assert!(w.app.state.settings.error.is_some());
    assert!(!w.app.state.settings.enabled(Control::Save));
    let before_reload = w.app.state.settings.revision();
    assert_ne!(before_conflict, before_reload);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::Save);
    assert!(w.commands.try_recv().is_err());
    apply_control(&mut w, Control::WorkspaceLoadCurrent);
    assert_eq!(
        w.app.state.settings.value(Control::WorkspaceSplitWidth),
        Some("73")
    );
    assert!(w.app.state.settings.error.is_none());
    assert_ne!(before_reload, w.app.state.settings.revision());
}

#[test]
fn cargo_shortcuts_can_be_hidden_independently_and_restored_for_one_workspace() {
    use daedalus_ui::assignments::CargoPreset;

    let mut w = Workbench::new();
    let mut first = workspace("First Cargo project");
    first.project.tools.push("Cargo".into());
    let mut second = workspace("Other Cargo project");
    second.project.tools.push("Cargo".into());
    let id = first.id;
    let other = second.id;
    w.app.state.set_workspaces(vec![first, second]);
    w.app.state.select_workspace(id);
    assert!(w.app.state.cargo_preset_visible(CargoPreset::Test));
    assert!(w.app.state.cargo_preset_visible(CargoPreset::Check));

    w.app.open_workspace_settings();
    apply_control(&mut w, Control::WidgetsPage);
    assert_eq!(
        w.app.state.settings.label(Control::CargoTestShortcut),
        "Show Cargo Test"
    );
    assert_eq!(
        w.app
            .state
            .settings
            .checkbox_checked(Control::CargoTestShortcut),
        Some(true)
    );
    apply_control(&mut w, Control::CargoTestShortcut);
    apply_control(&mut w, Control::Save);
    assert!(!w.app.state.cargo_preset_visible(CargoPreset::Test));
    assert!(w.app.state.cargo_preset_visible(CargoPreset::Check));
    assert!(
        workspace_widgets::load(&w.app.widget_directory, id)
            .unwrap()
            .unwrap()
            .hide_cargo_test
    );
    w.app
        .handle_ui_action(UiAction::RunCargo(CargoPreset::Test));
    assert!(w.idle());

    apply_control(&mut w, Control::CargoCheckShortcut);
    apply_control(&mut w, Control::Save);
    let viewport = ViewportMetrics {
        size: (320, 550).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    assert!(w.app.layout_for(viewport).cargo_bar.is_none());

    w.app.state.select_workspace(other);
    assert_eq!(w.app.layout_for(viewport).cargo_buttons(1.).count(), 2);
    w.app.state.select_workspace(id);
    w.app.open_workspace_settings();
    apply_control(&mut w, Control::WidgetsPage);
    assert_eq!(
        w.app.state.settings.label(Control::CargoTestShortcut),
        "Show Cargo Test"
    );
    assert_eq!(
        w.app
            .state
            .settings
            .checkbox_checked(Control::CargoTestShortcut),
        Some(false)
    );
    apply_control(&mut w, Control::CargoTestShortcut);
    apply_control(&mut w, Control::Save);
    let layout = w.app.layout_for(viewport);
    let buttons = layout.cargo_buttons(1.).collect::<Vec<_>>();
    assert!(matches!(buttons.as_slice(), [(CargoPreset::Test, _)]));
}

#[test]
fn local_preferences_work_without_a_workspace_and_restore_on_restart() {
    use daedalus_ui::theme::{ThemeName, ThemePreference};

    let mut w = Workbench::new();
    w.app.open_workspace_settings();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(Vec::new()));
    let settings = &w.app.state.settings;
    assert!(settings.open);
    assert_eq!(settings.heading(), "Preferences");
    assert!(
        !settings
            .control_order()
            .any(|control| control == Control::WorkspacePage)
    );
    apply_control(&mut w, Control::PreferenceTheme);
    apply_control(
        &mut w,
        Control::ChoosePreferenceTheme(ThemePreference::System),
    );
    w.app.follow_system_theme(Some(winit::window::Theme::Light));
    assert_eq!(w.app.ui_config.theme, ThemeName::DaedalusLight);
    apply_control(&mut w, Control::PreferenceAgent);
    apply_control(&mut w, Control::ChoosePreferenceAgent(AgentPreset::Claude));
    w.app
        .state
        .settings
        .set_value(Control::PreferenceFont, "16.5");
    apply_control(&mut w, Control::ApplyPreferenceFont);
    assert_eq!(w.app.config.default_agent, AgentPreset::Claude);
    assert_eq!(
        *w.app.bridge_default_agent.lock().unwrap(),
        AgentPreset::Claude
    );
    assert_eq!(w.app.ui_config.font_size, 16.5);

    let profile = w.root.path().join("config.toml");
    let mut config = w.app.config.clone();
    config.default_agent = AgentPreset::Codex;
    let restored = DaedalusApp::new(config.clone(), UiConfig::default(), None, &profile, None);
    assert_eq!(restored.theme_preference, ThemePreference::System);
    assert_eq!(restored.config.default_agent, AgentPreset::Claude);
    assert_eq!(restored.ui_config.font_size, 16.5);
    let mut locked = DaedalusApp::new(
        config,
        UiConfig::default(),
        None,
        &profile,
        Some(AgentPreset::Shell),
    );
    assert_eq!(locked.config.default_agent, AgentPreset::Shell);
    assert_eq!(locked.ui_config.default_agent, AgentPreset::Claude);
    locked.set_default_agent_preference(AgentPreset::Agy);
    assert_eq!(locked.config.default_agent, AgentPreset::Shell);
    assert_eq!(
        *locked.bridge_default_agent.lock().unwrap(),
        AgentPreset::Shell
    );
}

#[test]
fn cargo_workspaces_with_workbench_support_share_shortcut_preferences() {
    use daedalus_ui::assignments::CargoPreset;

    let mut w = Workbench::new();
    let mut project = workspace("Cargo project with widgets");
    project.project.tools.push("cargo".into());
    let id = project.id;
    w.app.state.set_workspaces(vec![project]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));

    w.app.open_workspace_settings();
    apply_control(&mut w, Control::WidgetsPage);
    let settings = &w.app.state.settings;
    assert!(
        settings
            .control_order()
            .any(|c| c == Control::CustomWidgetsPage)
    );
    assert!(
        settings
            .control_order()
            .any(|c| c == Control::CargoTestShortcut)
    );
    assert!(
        CargoPreset::ALL
            .into_iter()
            .all(|preset| w.app.state.cargo_preset_visible(preset))
    );
    let viewport = ViewportMetrics {
        size: (650, 550).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    assert_eq!(w.app.layout_for(viewport).cargo_buttons(1.).count(), 2);

    let mut snapshot = workbench_snapshot(4);
    snapshot.document.pane_widgets = Some(PaneWidgets {
        hide_cargo_test: true,
        ..Default::default()
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    let layout = w.app.layout_for(viewport);
    let buttons: Vec<_> = layout.cargo_buttons(1.).collect();
    assert!(matches!(buttons.as_slice(), [(CargoPreset::Check, _)]));
    w.commands.try_iter().for_each(drop);
    w.app
        .handle_ui_action(UiAction::RunCargo(CargoPreset::Test));
    assert!(w.idle());
    w.app
        .handle_ui_action(UiAction::RunCargo(CargoPreset::Check));
    let UiCommand::LaunchAssignment {
        workspace_id,
        assignment,
        navigation,
        ..
    } = w.command()
    else {
        panic!("expected a Cargo runner launch");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(assignment.argv, ["cargo", "check"]);
    let mut runner = workspace("Runner").panes.remove(0);
    runner.workspace_id = id;
    runner.role = PaneRole::Runner;
    let pane = runner.id;
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: runner,
        select_tab: PaneSelection::Preserve,
    });
    w.app.handle_daemon_event(UiEvent::AssignmentStarted {
        workspace_id: id,
        pane_id: pane,
        assignment,
        navigation,
    });
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
}

#[test]
fn notification_choices_survive_restart_and_keep_toml_default_until_overridden() {
    use daedalus_ui::settings::AlertControl::*;
    let mut w = Workbench::new();
    w.app.open_workspace_settings();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(Vec::new()));
    for control in [Delay, Placement, Terminal] {
        apply_control(&mut w, Control::AlertPreference(control));
    }
    let profile = w.root.path().join("config.toml");
    let restored = DaedalusApp::new(
        w.app.config.clone(),
        UiConfig::parse("desktop_notifications = true").unwrap(),
        None,
        &profile,
        None,
    );
    assert!(restored.ui_config.desktop_enabled());
    assert_eq!(restored.ui_config.alerts.delay_seconds, 5);
    assert!(restored.ui_config.alerts.top);
    assert!(restored.ui_config.alerts.terminal);
    apply_control(&mut w, Control::AlertPreference(Desktop));
    let restored = DaedalusApp::new(
        w.app.config.clone(),
        UiConfig::default(),
        None,
        &profile,
        None,
    );
    assert!(restored.ui_config.desktop_enabled());
}
