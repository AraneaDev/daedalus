use super::*;

#[test]
fn setup_review_wheel_does_not_retarget_a_click_in_the_painted_form() {
    use daedalus_ui::setup_review::Control;
    let mut w = Workbench::new();
    w.app.state.setup_review.begin(
        "Demo".into(),
        "/repo".into(),
        SetupInspection {
            host: "dev".into(),
            platform: "linux".into(),
            install_commands: None,
            guides: None,
            commands: vec![],
            available: vec!["codex".into()],
            dependency_install: None,
        },
    );
    let metrics = ViewportMetrics {
        size: (320, 420).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let modal = metrics.setup_review_modal();
    let bounds = |w: &Workbench, control| {
        w.app
            .state
            .setup_review
            .layout(modal, 1.)
            .controls
            .into_iter()
            .find_map(|(candidate, rect)| (candidate == control).then_some(rect))
            .unwrap()
    };
    w.app.state.setup_review.activate(Control::Details);
    w.app.state.setup_review.set_focus(Control::Open);
    let initial = w.app.state.setup_review.layout(modal, 1.);
    w.app
        .state
        .setup_review
        .reveal_control(&initial, Control::Command(1));
    let service = bounds(&w, Control::Command(1));
    let tests = bounds(&w, Control::Command(2));
    w.app.pointer.position = (
        service.x + service.width / 2.,
        service.y + service.height / 2.,
    );
    w.app.record_painted_setup_controls(metrics);
    w.app.scroll_at(
        Some(metrics),
        winit::event::MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
            0.0,
            f64::from(service.y - tests.y),
        )),
    );
    let (x, y) = w.app.pointer.position;
    assert!(bounds(&w, Control::Command(2)).contains(x, y));
    w.app.click_at(metrics);
    assert_eq!(w.app.state.setup_review.focus, Control::Open);
    w.app.record_painted_setup_controls(metrics);
    w.app.click_at(metrics);
    assert_eq!(w.app.state.setup_review.focus, Control::Command(2));
}

#[test]
fn widget_editor_builds_previews_and_saves_a_daemon_definition() {
    use daedalus_proto::workbench::{
        CommandOutput, WidgetAction, WidgetResult, WidgetSource, WorkbenchState, WorkspaceDocument,
    };
    use daedalus_proto::{ClientMessage, ResponsePayload, StatusLevel};
    use daedalus_ui::settings::Control;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    let mut workbench = Workbench::new();
    let workspace = workspace("Widget editor");
    let id = workspace.id;
    let agent = workspace.panes[0].id;
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.state.daemon_features.workbench = true;
    workbench.app.open_workspace_settings();
    let state = WorkbenchState {
        revision: 2,
        document: WorkspaceDocument::new("Widget editor".into()),
        repo_baseline: None,
    };
    workbench.app.workbench_response(
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
    while workbench.commands.try_recv().is_ok() {}
    let settings = &mut workbench.app.state.settings;
    settings.activate(Control::CustomWidgetsPage);
    settings.activate(Control::CustomNew);
    settings.set_value(Control::CustomName, "API health");
    settings.set_value(Control::CustomExecutable, "printf");
    settings.set_value(Control::CustomArguments, r#"["ready"]"#);
    settings.set_value(Control::CustomInterval, "5");
    settings.activate(Control::CustomOutput);
    assert_eq!(settings.picker_expanded(Control::CustomOutput), Some(true));
    assert_eq!(
        settings.label(Control::CustomOutput),
        "Output · Exit status"
    );
    let menu = settings.layout(settings.modal_rect(1224., 852., 1.5), 1.5);
    let output = menu
        .controls
        .iter()
        .find(|(control, _)| *control == Control::CustomOutput)
        .unwrap()
        .1;
    let choices: Vec<_> = menu
        .controls
        .iter()
        .filter(|(control, _)| matches!(control, Control::ChooseWidgetOutput(_)))
        .collect();
    assert_eq!(
        settings
            .control_order()
            .filter(|control| matches!(control, Control::ChooseWidgetOutput(_)))
            .count(),
        4
    );
    assert!(!choices.is_empty());
    for (_, rect) in choices {
        assert_eq!(rect.x, output.x);
        assert_eq!(rect.width, output.width);
    }
    let key = |settings: &mut daedalus_ui::settings::SettingsDialog, key| {
        settings.key(&Key::Named(key), ModifiersState::empty())
    };
    key(settings, NamedKey::Escape);
    assert_eq!(settings.picker_expanded(Control::CustomOutput), Some(false));
    assert_eq!(
        settings.label(Control::CustomOutput),
        "Output · Exit status"
    );
    key(settings, NamedKey::Enter);
    key(settings, NamedKey::ArrowDown);
    assert_eq!(settings.label(settings.focus), "Exit status");
    key(settings, NamedKey::ArrowDown);
    assert_eq!(settings.label(settings.focus), "Text");
    key(settings, NamedKey::Enter);
    assert_eq!(settings.picker_expanded(Control::CustomOutput), Some(false));
    assert_eq!(settings.focus, Control::CustomOutput);
    settings.set_value(Control::CustomSummary, "main:text");
    let url = "https://example.invalid/health";
    settings.set_value(Control::CustomUrl, url);
    settings.activate(Control::CustomPrimaryAction);
    assert_eq!(
        settings.picker_expanded(Control::CustomPrimaryAction),
        Some(true)
    );
    let open = settings
        .control_order()
        .find(|&choice| settings.label(choice) == "Open link")
        .expect("Open link action choice");
    settings.activate(open);
    assert_eq!(settings.focus, Control::CustomPrimaryAction);
    settings.activate(Control::CustomStyle);
    assert_eq!(settings.label(Control::CustomStyle), "Style · Button ↻");
    assert_eq!(
        settings.label(Control::CustomPrimaryAction),
        "On click · Open link"
    );
    let preview = settings.activate(Control::CustomPreview);
    workbench.app.handle_settings_action(preview);
    let UiCommand::Workbench {
        request, operation, ..
    } = workbench.command()
    else {
        panic!("expected a daemon preview")
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("expected a widget definition")
    };
    assert!(
        matches!(&definition.sources[0].source, WidgetSource::Command { command, refresh, output }
            if command.argv == ["printf", "ready"]
                && refresh.interval_seconds == Some(5)
                && *output == CommandOutput::Text { contains: None })
    );
    assert_eq!(
        definition.actions[0].action,
        WidgetAction::OpenUrl { url: url.into() }
    );
    assert_eq!(definition.primary_action(), definition.actions.first());
    assert_eq!(
        definition.display.style,
        daedalus_proto::workbench::WidgetStyle::Button
    );
    let duplicate = workbench
        .app
        .state
        .settings
        .activate(Control::CustomPreview);
    workbench.app.handle_settings_action(duplicate);
    assert!(workbench.commands.try_recv().is_err());
    let result = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: vec![],
    };
    workbench.app.workbench_response(
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(result.clone())),
    );
    assert_eq!(workbench.app.state.settings.custom.preview, Some(result));
    let save = workbench.app.state.settings.activate(Control::CustomSave);
    workbench.app.handle_settings_action(save);
    let UiCommand::Workbench {
        request, operation, ..
    } = workbench.command()
    else {
        panic!("expected a daemon save")
    };
    let ClientMessage::UpdateWorkbench {
        revision: 2,
        document,
        ..
    } = *request
    else {
        panic!("expected a saved workspace")
    };
    assert_eq!(document.widgets.len(), 1);
    assert_eq!(document.widgets[0].name, "API health");
    assert_eq!(
        document.widgets[0].definition.as_ref().unwrap().actions,
        definition.actions
    );
    workbench.app.workbench_response(
        id,
        operation,
        Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 3,
            document,
            repo_baseline: None,
        })),
    );
    assert!(workbench.app.state.settings.custom.draft.is_none());
    assert_eq!(
        workbench.app.state.pane_id_for_role(PaneRole::Agent),
        Some(agent)
    );
}

#[test]
fn widget_lifecycle_creates_a_slot_and_removal_keeps_its_terminal() {
    use daedalus_ui::settings::Control;

    let mut workbench = Workbench::new();
    let mut workspace = workspace("Widget lifecycle");
    let service = workspace.panes.remove(1);
    let id = workspace.id;
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.open_workspace_settings();
    let settings = &mut workbench.app.state.settings;
    settings.activate(Control::WidgetsPage);
    let add = settings
        .control_order()
        .find(|&control| settings.label(control) == "+ Add service widget")
        .expect("missing service widget offers creation");
    settings.activate(add);
    settings.set_value(Control::ServiceLabel, "Health API");
    let action = settings.activate(Control::Save);
    workbench.app.handle_settings_action(action);
    assert_eq!(
        workbench
            .app
            .state
            .widget_label(PaneRole::Service)
            .as_deref(),
        Some("Health API · No terminal")
    );

    workbench.app.state.register_pane(service.clone(), false);
    let settings = &mut workbench.app.state.settings;
    let remove = settings
        .control_order()
        .find(|&control| settings.label(control) == "Remove service widget")
        .expect("configured widget offers removal");
    settings.activate(remove);
    let action = settings.activate(Control::Save);
    workbench.app.handle_settings_action(action);
    assert!(
        workbench
            .app
            .state
            .widget_label(PaneRole::Service)
            .is_none()
    );
    assert_eq!(
        workbench.app.state.pane_id_for_role(PaneRole::Service),
        Some(service.id)
    );

    workbench.app.state.workspace_widgets =
        daedalus_ui::workspace_widgets::load_all(&workbench.app.widget_directory);
    assert!(
        workbench
            .app
            .state
            .widget_label(PaneRole::Service)
            .is_none()
    );
    assert!(
        workbench.app.state.workspace_widgets[&id]
            .service
            .label
            .is_none()
    );
    assert!(workbench.idle());
}

#[test]
fn widget_page_updates_the_current_workspace_and_saves_per_profile() {
    use daedalus_ui::settings::Control;

    let mut workbench = Workbench::new();
    let workspace = workspace("Widgets");
    let id = workspace.id;
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.open_workspace_settings();

    let settings = &mut workbench.app.state.settings;
    settings.activate(Control::WidgetsPage);
    settings.set_value(Control::ServiceLabel, "  API on WSL  ");
    settings.activate(Control::ServicePreset);
    settings.activate(Control::ChoosePaneWidgetPreset(
        PaneRole::Service,
        daedalus_ui::settings::PaneWidgetPreset::Service,
    ));
    settings.activate(Control::RunnerWarnings);
    settings.activate(Control::ChooseRunnerWarnings(Some(false)));
    let action = settings.activate(Control::Save);
    workbench.app.handle_settings_action(action);

    assert!(workbench.app.state.settings.open);
    assert!(workbench.app.state.settings.widgets_saved());
    assert_eq!(workbench.app.state.settings.label(Control::Cancel), "Done");
    assert!(
        workbench
            .app
            .state
            .widget_label(PaneRole::Service)
            .unwrap()
            .starts_with("API on WSL · ")
    );
    let persisted = daedalus_ui::workspace_widgets::load_all(&workbench.app.widget_directory);
    assert_eq!(persisted[&id], workbench.app.state.workspace_widgets[&id]);
    assert_eq!(persisted[&id].service.preset.as_deref(), Some("service"));
    assert_eq!(persisted[&id].runner.show_warnings, Some(false));
    assert!(workbench.idle());
}

#[test]
fn failed_widget_save_keeps_the_previous_configuration_and_the_draft() {
    use daedalus_ui::settings::Control;
    use daedalus_ui::workspace_widgets::WorkspaceWidgets;

    let mut workbench = Workbench::new();
    let workspace = workspace("Widgets");
    let id = workspace.id;
    workbench.app.state.set_workspaces(vec![workspace]);
    let mut previous = WorkspaceWidgets::default();
    previous.runner.label = Some("Original".into());
    workbench
        .app
        .state
        .workspace_widgets
        .insert(id, previous.clone());
    std::fs::write(&workbench.app.widget_directory, "not a directory").unwrap();
    workbench.app.open_workspace_settings();
    let settings = &mut workbench.app.state.settings;
    settings.activate(Control::WidgetsPage);
    settings.set_value(Control::RunnerLabel, "Edited");
    let action = settings.activate(Control::Save);
    workbench.app.handle_settings_action(action);

    let settings = &workbench.app.state.settings;
    assert!(settings.open && settings.error.is_some());
    assert_eq!(settings.value(Control::RunnerLabel), Some("Edited"));
    assert_eq!(workbench.app.state.workspace_widgets[&id], previous);
}

#[test]
fn workbench_reply_applies_only_to_the_view_that_sent_the_request() {
    let mut w = Workbench::new();
    let workspace = workspace("Replies");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.select_workspace(id);
    assert!(
        w.app
            .workbench_reply_applies(id, &WorkbenchOperation::Read, false)
    );
    let token = uuid::Uuid::new_v4();
    for settings in [false, true] {
        for operation in [
            WorkbenchOperation::WidgetPreview(token),
            WorkbenchOperation::ImportPreview(token),
        ] {
            assert!(!w.app.workbench_reply_applies(id, &operation, settings));
        }
    }
    let navigation = w.app.state.terminal_navigation();
    let button = |navigation| WorkbenchOperation::WidgetButton {
        widget: "build".into(),
        revision: 1,
        navigation,
        element: None,
    };
    assert!(
        w.app
            .workbench_reply_applies(id, &button(navigation), false)
    );
    assert!(
        !w.app
            .workbench_reply_applies(id, &button(navigation + 1), false)
    );
    assert!(
        !w.app
            .workbench_reply_applies(WorkspaceId::new(), &button(navigation), false)
    );
}
