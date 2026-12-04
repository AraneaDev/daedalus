use super::*;
use daedalus_proto::workbench::{
    ConflictChoice, MergeConflict, PaneWidgets, WorkbenchState, WorkspaceImportPreview,
};
use daedalus_proto::{ClientMessage, ResponsePayload};
use daedalus_ui::settings::{Control, SettingsAction};
use daedalus_ui::workspace_widgets::{self, WorkspaceWidgets};

fn workbench_snapshot(revision: u64) -> daedalus_proto::workbench::WorkbenchState {
    daedalus_proto::workbench::WorkbenchState {
        revision,
        document: daedalus_proto::workbench::WorkspaceDocument::new("Workbench".into()),
        repo_baseline: None,
    }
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

fn modern_client(ws: WorkspaceInfo) -> Workbench {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    w
}

fn daemon_workbench_reply(
    w: &mut Workbench,
    id: WorkspaceId,
    operation: WorkbenchOperation,
    result: Result<ResponsePayload, String>,
) {
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(result),
    });
}

fn daemon_widget_readings(w: &mut Workbench, id: WorkspaceId, response: ResponsePayload) {
    let revision = w.app.state.workbench.as_ref().unwrap().1.revision;
    let navigation = w.app.state.terminal_navigation();
    daemon_workbench_reply(
        w,
        id,
        WorkbenchOperation::WidgetRead {
            revision,
            navigation,
        },
        Ok(response),
    );
}

fn snapshot_with_runner_label(revision: u64, label: &str) -> WorkbenchState {
    let mut state = workbench_snapshot(revision);
    let mut pane_widgets = PaneWidgets::default();
    pane_widgets.runner.label = Some(label.into());
    state.document.pane_widgets = Some(pane_widgets);
    state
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
    assert!(!w.app.state.zoomed);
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
fn legacy_widget_settings_merge_other_clients_changes_and_reject_overlaps() {
    let ws = workspace("Two local clients");
    let id = ws.id;
    let mut first = Workbench::new();
    let mut second = Workbench::new();
    second.app.widget_directory = first.app.widget_directory.clone();
    let mut original = WorkspaceWidgets {
        service_enabled: Some(true),
        runner_enabled: Some(true),
        ..Default::default()
    };
    original.runner.label = Some("Original".into());
    workspace_widgets::save(&first.app.widget_directory, id, &original).unwrap();
    for client in [&mut first, &mut second] {
        client.app.state.set_workspaces(vec![ws.clone()]);
        client.app.open_workspace_settings();
        apply_control(client, Control::WidgetsPage);
        assert_eq!(client.app.state.settings.widgets, original);
    }
    first
        .app
        .state
        .settings
        .set_value(Control::ServiceLabel, "Saved service");
    second
        .app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Saved runner");
    apply_control(&mut first, Control::Save);
    apply_control(&mut second, Control::Save);
    let saved = workspace_widgets::load(&first.app.widget_directory, id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.service.label.as_deref(), Some("Saved service"));
    assert_eq!(saved.runner.label.as_deref(), Some("Saved runner"));

    first
        .app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Stale runner");
    apply_control(&mut first, Control::Save);
    assert!(
        first
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Runner widget settings changed")
    );
    assert_eq!(
        first.app.state.settings.value(Control::RunnerLabel),
        Some("Stale runner")
    );
    assert_eq!(
        workspace_widgets::load(&first.app.widget_directory, id).unwrap(),
        Some(saved)
    );
}

fn apply_control(w: &mut Workbench, control: Control) {
    let action = w.app.state.settings.activate(control);
    w.app.handle_settings_action(action);
}

fn timed_widget(name: &str) -> daedalus_proto::workbench::WidgetInstance {
    use daedalus_proto::workbench::{
        CommandOutput, NamedSource, RefreshPolicy, WidgetDefinition, WidgetInstance, WidgetSource,
        WorkspaceCommand,
    };
    WidgetInstance {
        id: "timer".into(),
        name: name.into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            sources: vec![NamedSource {
                id: "heartbeat".into(),
                source: WidgetSource::Command {
                    command: WorkspaceCommand {
                        argv: vec!["cargo".into(), "--argument with spaces".into()],
                        env: vec!["TEST_OPTIONS".into()],
                        timeout_seconds: Some(20),
                    },
                    refresh: RefreshPolicy {
                        interval_seconds: Some(30),
                        on_runner_completion: true,
                    },
                    output: CommandOutput::ExitStatus,
                },
            }],
            ..Default::default()
        }),
    }
}

#[test]
fn widget_source_preview_and_reorder_keeps_the_selected_input_and_element() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{WidgetElement, WidgetResult, WidgetSource},
    };
    let workspace = workspace("Source preview");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    apply_control(&mut w, Control::CustomElements);
    let tree =
        accessibility::workbench_tree(&w.app.state, 1440., 900., 1., &mut Default::default());
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == accesskit::Role::Label
                && node.value() == Some("No preview yet."))
    );
    apply_control(&mut w, Control::CustomEditorDefinition);
    apply_control(&mut w, Control::CustomCommandSource);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Build health");
    w.app
        .state
        .settings
        .set_value(Control::CustomExecutable, "fixture-check");
    w.app
        .state
        .settings
        .set_value(Control::CustomArguments, r#"["one argument"]"#);
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("typed preview request");
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("widget preview");
    };
    let WidgetSource::Command { command, .. } = &definition.sources[0].source else {
        panic!("command source");
    };
    assert_eq!(command.argv, ["fixture-check", "one argument"]);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            label: "Checks passing".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
            element_values: Default::default(),
            observed_keys: [("main".into(), vec!["exit_code".into(), "json.ready".into()])].into(),
        })),
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomObservedKey(1)),
        "Use for bar · main:json.ready"
    );
    apply_control(&mut w, Control::CustomObservedKey(1));
    assert_eq!(
        w.app.state.settings.value(Control::CustomSummary),
        Some("main:json.ready")
    );
    assert!(w.app.state.settings.custom.preview_stale);

    apply_control(&mut w, Control::CustomPublishedSource);
    w.app
        .state
        .settings
        .set_value(Control::CustomPublish, "ci.health");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("typed preview request");
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("widget preview");
    };
    assert_eq!(
        definition.sources[0].source,
        WidgetSource::Published {
            key: "ci.health".into()
        }
    );
    daemon_workbench_reply(&mut w, id, operation, Err("Preview failed".into()));
    assert_eq!(
        w.app.state.settings.value(Control::CustomPublish),
        Some("ci.health")
    );

    apply_control(&mut w, Control::CustomElements);
    apply_control(&mut w, Control::CustomElementAddLabel);
    apply_control(&mut w, Control::CustomElementAddStatus);
    apply_control(&mut w, Control::CustomElementEarlier);
    let widget = w
        .app
        .state
        .settings
        .custom
        .draft
        .as_ref()
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(
        widget.definition.unwrap().display.elements[0],
        WidgetElement::Status
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomElementPosition),
        "Status · 1 of 2"
    );
}

#[test]
fn late_widget_test_cannot_populate_the_next_draft() {
    use daedalus_proto::{StatusLevel, workbench::WidgetResult};

    let ws = workspace("Preview isolation");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    let start_test = |w: &mut Workbench, name| {
        apply_control(w, Control::CustomNew);
        w.app.state.settings.set_value(Control::CustomName, name);
        apply_control(w, Control::CustomPreview);
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("widget test request");
        };
        operation
    };
    let result = |label: &str| {
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: label.into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        }))
    };
    let first = start_test(&mut w, "First");
    apply_control(&mut w, Control::CustomBack);
    apply_control(&mut w, Control::CustomDiscardDraft);
    let second = start_test(&mut w, "Second");
    daemon_workbench_reply(&mut w, id, first.clone(), result("First result"));
    assert!(w.app.state.settings.custom.preview.is_none());
    daemon_workbench_reply(&mut w, id, first, Err("Old error".into()));
    assert!(w.app.state.settings.error.is_none());
    daemon_workbench_reply(&mut w, id, second, result("Second result"));
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Second result"
    );
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected repeat preview");
    };
    w.app
        .state
        .settings
        .set_value(Control::CustomExecutable, "cargo");
    daemon_workbench_reply(&mut w, id, operation, result("Old draft definition"));
    assert!(w.app.state.settings.custom.preview.is_none());
}

fn save_runner_label(w: &mut Workbench, label: &str) {
    apply_control(w, Control::WidgetsPage);
    w.app.state.settings.set_value(Control::RunnerLabel, label);
    apply_control(w, Control::Save);
}

fn next_pane_save(
    w: &Workbench,
) -> (
    WorkspaceId,
    WorkbenchOperation,
    u64,
    daedalus_proto::workbench::WorkspaceDocument,
) {
    match w.command() {
        UiCommand::Workbench {
            workspace_id,
            operation: operation @ WorkbenchOperation::PaneWidgets(_),
            request,
        } => {
            let ClientMessage::UpdateWorkbench {
                revision, document, ..
            } = *request
            else {
                panic!("expected a pane widget document update");
            };
            (workspace_id, operation, revision, document)
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn modern_pane_widget_changes_wait_for_the_daemon() {
    let ws = workspace("Modern widgets");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);

    save_runner_label(&mut w, "New runner");
    let (target, operation, revision, document) = next_pane_save(&w);
    assert_eq!((target, revision), (id, 1));
    assert!(w.app.state.settings.is_saving());
    assert!(!w.app.state.settings.widgets_saved);
    assert!(!w.app.widget_directory.exists());
    assert!(!w.app.state.workspace_widgets.contains_key(&id));

    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    assert!(!w.app.state.settings.widgets_saved);
    assert!(w.app.state.settings.is_saving());
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(w.app.state.settings.widgets_saved);
    assert!(!w.app.state.settings.is_saving());
    assert!(!w.app.widget_directory.exists());
    assert_eq!(
        w.app.state.workspace_widgets[&id].runner.label.as_deref(),
        Some("New runner")
    );
}

#[test]
fn decompose_widget_save_preserves_an_independent_service_change() {
    let ws = workspace("Two roles");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot_with_runner_label(
            1, "Before",
        ))),
    );
    apply_control(&mut w, Control::WidgetsPage);
    w.app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Draft runner");

    let mut watched = snapshot_with_runner_label(2, "Before");
    watched
        .document
        .pane_widgets
        .as_mut()
        .unwrap()
        .service
        .label = Some("Saved service".into());
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(watched)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::Save);
    let (_, _, revision, document) = next_pane_save(&w);
    assert_eq!(revision, 2);
    let widgets = document.pane_widgets.unwrap();
    assert_eq!(widgets.service.label.as_deref(), Some("Saved service"));
    assert_eq!(widgets.runner.label.as_deref(), Some("Draft runner"));
}

#[test]
fn stale_pane_save_preserves_the_draft_and_requires_review_before_retry() {
    let ws = workspace("Two clients");
    let id = ws.id;
    let mut first = modern_client(ws.clone());
    let mut second = modern_client(ws);
    for client in [&mut first, &mut second] {
        daemon_workbench_reply(
            client,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(snapshot_with_runner_label(
                1, "Original",
            ))),
        );
        client.commands.try_iter().for_each(drop);
    }
    save_runner_label(&mut first, "First");
    save_runner_label(&mut second, "Second");
    let (_, first_operation, revision, document) = next_pane_save(&first);
    assert_eq!(revision, 1);
    let (_, stale_operation, revision, _) = next_pane_save(&second);
    assert_eq!(revision, 1);

    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut first,
        id,
        first_operation,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    daemon_workbench_reply(
        &mut second,
        id,
        stale_operation,
        Ok(ResponsePayload::WorkbenchConflict(accepted)),
    );
    assert!(!second.app.state.settings.widgets_saved);
    assert!(!second.app.state.settings.is_saving());
    assert!(
        second
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("changed")
    );
    assert_eq!(
        second.app.state.workspace_widgets[&id]
            .runner
            .label
            .as_deref(),
        Some("First")
    );
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("Second")
    );
    assert!(!second.app.widget_directory.exists());

    // Ignore refresh requests emitted while reconciling the conflict.
    second.commands.try_iter().for_each(drop);
    apply_control(&mut second, Control::Save);
    assert!(second.idle());
    assert!(
        second
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Runner widget settings changed")
    );
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("Second")
    );

    apply_control(&mut second, Control::Cancel);
    second.app.open_workspace_settings();
    second.commands.try_iter().for_each(drop);
    apply_control(&mut second, Control::WidgetsPage);
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("First")
    );
    save_runner_label(&mut second, "Second");
    let (_, retry, revision, document) = next_pane_save(&second);
    assert_eq!(revision, 2);
    let accepted = WorkbenchState {
        revision: 3,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut second,
        id,
        retry,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    daemon_workbench_reply(
        &mut first,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(second.app.state.settings.widgets_saved);
    for client in [&first, &second] {
        assert_eq!(
            client.app.state.workspace_widgets[&id]
                .runner
                .label
                .as_deref(),
            Some("Second")
        );
        assert_eq!(
            client.app.state.settings.value(Control::RunnerLabel),
            Some("Second")
        );
    }
}

#[test]
fn failed_pane_widget_requests_and_disconnection_keep_the_draft() {
    let ws = workspace("Offline widgets");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    save_runner_label(&mut w, "Draft");
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("loading")
    );
    assert!(w.idle());

    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    save_runner_label(&mut w, "Draft");
    let (_, operation, _, _) = next_pane_save(&w);
    daemon_workbench_reply(&mut w, id, operation, Err("disk full".into()));
    assert_eq!(w.app.state.settings.error.as_deref(), Some("disk full"));
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Draft")
    );

    apply_control(&mut w, Control::Save);
    let (_, interrupted, _, document) = next_pane_save(&w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.settings.is_saving());
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Connection lost")
    );
    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        interrupted,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(!w.app.state.settings.widgets_saved);
    assert!(!w.app.state.workspace_widgets.contains_key(&id));

    apply_control(&mut w, Control::Save);
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Reconnect")
    );
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Draft")
    );
    assert!(!w.app.widget_directory.exists());
    assert!(w.idle());
}

#[test]
fn pane_widgets_migrate_once_and_an_import_can_restore_inherited_defaults() {
    let ws = workspace("Widget migration");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut legacy = WorkspaceWidgets::default();
    legacy.runner.label = Some("Legacy".into());
    workspace_widgets::save(&w.app.widget_directory, id, &legacy).unwrap();
    w.app.state.workspace_widgets.insert(id, legacy.clone());
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);

    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(0))),
    );
    let UiCommand::Workbench {
        operation: WorkbenchOperation::Migration,
        request,
        ..
    } = w.command()
    else {
        panic!("expected the legacy widget seed");
    };
    let ClientMessage::SeedLegacyWorkbench { document, .. } = *request else {
        panic!("expected a legacy workbench document");
    };
    assert_eq!(document.pane_widgets, Some(legacy.clone().into()));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(0))),
    );
    assert!(w.idle());

    let accepted = WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Migration,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    apply_control(&mut w, Control::WidgetsPage);
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Legacy")
    );
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Import,
        Ok(ResponsePayload::Workbench(workbench_snapshot(2))),
    );
    assert!(!w.app.state.workspace_widgets.contains_key(&id));
    assert_eq!(w.app.state.settings.value(Control::RunnerLabel), Some(""));
    assert_eq!(
        workspace_widgets::load(&w.app.widget_directory, id).unwrap(),
        Some(legacy)
    );
}

#[test]
fn same_folder_workspaces_keep_separate_confirmed_runners() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let a = workspace("First");
    let mut b = workspace("Second");
    b.root_dir.clone_from(&a.root_dir);
    let (a_id, b_id) = (a.id, b.id);
    w.app.state.set_workspaces(vec![a, b]);
    w.app.state.workbench_capable = true;
    for (id, name, executable, revision) in [
        (a_id, "First runner", "first", 1),
        (b_id, "Second runner", "second", 1),
        (a_id, "New first", "first-updated", 2),
    ] {
        w.app.state.select_workspace(id);
        let mut state = workbench_snapshot(revision);
        let mut runner = runner_entry(name);
        runner.argv = vec![executable.into()];
        state.document.assignments = vec![runner];
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
    }
    w.commands.try_iter().for_each(drop);
    for (id, executable) in [(b_id, "second"), (a_id, "first-updated")] {
        w.app.state.select_workspace(id);
        w.app.handle_ui_action(UiAction::RunTests);
        assert!(
            matches!(w.command(), UiCommand::LaunchAssignment { workspace_id, assignment, .. }
                if workspace_id == id && assignment.argv == [executable])
        );
    }
}

#[test]
fn unrelated_workbench_save_preserves_the_widget_draft() {
    let mut w = Workbench::new();
    let ws = workspace("Draft");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.workbench_capable = true;
    w.app.open_workspace_settings();
    w.app.workbench_response(
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    let settings = &mut w.app.state.settings;
    settings.activate(Control::CustomWidgetsPage);
    settings.activate(Control::CustomNew);
    settings.set_value(Control::CustomName, "Uncommitted widget");
    settings.set_value(Control::CustomExecutable, "true");
    w.commands.try_iter().for_each(drop);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (layout_save, _, layout_ack) = next_layout_save(&w, id);
    for (operation, snapshot) in [
        (layout_save, layout_ack),
        (WorkbenchOperation::Migration, workbench_snapshot(3)),
    ] {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::Workbench(snapshot)),
        );
        assert_eq!(
            w.app.state.settings.value(Control::CustomName),
            Some("Uncommitted widget")
        );
    }
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomSave);
    let UiCommand::Workbench {
        operation:
            operation @ WorkbenchOperation::WidgetMutation {
                save_draft: Some(_),
                ..
            },
        request,
        ..
    } = w.command()
    else {
        panic!("expected widget edit");
    };
    let ClientMessage::UpdateWorkbench {
        revision: 3,
        document,
        ..
    } = *request
    else {
        panic!("expected edit based on the latest unrelated save");
    };
    let accepted = WorkbenchState {
        revision: 4,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(w.app.state.settings.custom.draft.is_none());
}

#[test]
fn sharing_review_scope_keeps_source_destination_and_export_independent() {
    use daedalus_proto::workbench::{WorkspaceCreationPreview, WorkspaceImportSource};

    let ws = workspace("Sharing scope");
    let id = ws.id;
    let mut w = modern_client(ws);
    let current = workbench_snapshot(5);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(current.clone())),
    );
    w.commands.try_iter().for_each(drop);
    let navigation: Vec<_> = w.app.state.settings.control_order().collect();
    let workspace_scope = navigation
        .iter()
        .position(|control| *control == Control::WorkspaceScopeHeading);
    let sharing = navigation
        .iter()
        .position(|control| *control == Control::SharingPage);
    let client_scope = navigation
        .iter()
        .position(|control| *control == Control::ClientScopeHeading);
    assert!(
        matches!((workspace_scope, sharing, client_scope), (Some(workspace), Some(sharing), Some(client)) if workspace < sharing && sharing < client)
    );
    apply_control(&mut w, Control::WorkspacePage);
    let settings = &w.app.state.settings;
    let compact = settings.layout(settings.modal_rect(375., 620., 1.), 1.);
    let rect_for = |target| {
        compact
            .controls
            .iter()
            .find(|(control, _)| *control == target)
            .unwrap()
            .1
    };
    let status = rect_for(Control::StatusPage);
    let sharing = rect_for(Control::SharingPage);
    assert_eq!(status.y, sharing.y);
    assert!(status.right() < sharing.x);
    apply_control(&mut w, Control::SharingPage);
    assert!(w.app.state.settings.page_selected(Control::SharingPage));
    assert!(matches!(
        w.app.state.settings.activate(Control::SharingChooseImport),
        SettingsAction::PickSharingImport(workspace) if workspace == id
    ));

    let file_name = if cfg!(target_os = "windows") {
        "sharing-source.toml"
    } else {
        "sharing-source.toml "
    };
    let local = w.root.path().join(file_name);
    let text = "name = 'Incoming'";
    std::fs::write(&local, text).unwrap();
    w.app.state.settings.set_sharing_import_file(local);
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected preview request");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceImport {
        workspace_id, source: WorkspaceImportSource::Text(contents), linked: false,
    } if *workspace_id == id && contents == text)
    );
    let preview = WorkspaceImportPreview {
        workspace_id: id,
        revision: 5,
        current: current.document.clone(),
        incoming: current.document.clone(),
        proposed: current.document.clone(),
        conflicts: Vec::new(),
        linked: false,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(preview)),
    );
    let guidance = w.app.state.settings.guidance();
    assert_eq!(guidance[0], format!("From · {file_name}"));
    assert_eq!(guidance[1], "To · Sharing scope · /project");
    assert!(matches!(
        w.app.state.settings.activate(Control::SharingChooseExport),
        SettingsAction::PickSharingExport(workspace) if workspace == id
    ));
    assert!(w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(
        w.idle(),
        "opening the export picker does not apply the import"
    );

    let new_root = w.root.path().join("new-checkout");
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, new_root.to_str().unwrap());
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    apply_control(&mut w, Control::CustomRepo);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected repository creation preview request");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation {
        root_dir, source: WorkspaceImportSource::Repo, linked: true,
    } if root_dir == &new_root)
    );
    let preview = WorkspaceCreationPreview {
        root_dir: new_root.clone(),
        incoming: current.document,
        linked: true,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview)),
    );
    let guidance = w.app.state.settings.guidance();
    assert_eq!(guidance[0], "From · Repository configuration");
    assert!(guidance[1].contains("new-checkout"));
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, "/replacement");
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(w.idle(), "a changed destination must be reviewed again");
}

#[test]
fn sharing_conflicts_take_both_choices_and_export_paths_stay_with_the_request() {
    let ws = workspace("Share");
    let id = ws.id;
    let mut w = modern_client(ws);
    let state = workbench_snapshot(5);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state.clone())),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);

    // Empty source path errors before asking a daemon, and a repo preview can proceed.
    apply_control(&mut w, Control::CustomImport);
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("TOML")
    );
    assert!(w.idle());
    apply_control(&mut w, Control::CustomRepo);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected repo review");
    };
    assert!(matches!(
        *request,
        ClientMessage::PreviewWorkspaceImport { linked: true, .. }
    ));
    let mut incoming = state.document.clone();
    incoming.name = "Incoming".into();
    incoming.layout.split_view = !incoming.layout.split_view;
    incoming.assignments.push(runner_entry("Imported task"));
    let preview = WorkspaceImportPreview {
        workspace_id: id,
        revision: 5,
        current: state.document.clone(),
        incoming: incoming.clone(),
        proposed: incoming,
        conflicts: vec![
            MergeConflict {
                path: "name".into(),
                base: None,
                local: Some("Local".into()),
                incoming: Some("Incoming".into()),
            },
            MergeConflict {
                path: "layout".into(),
                base: None,
                local: Some("Split".into()),
                incoming: None,
            },
        ],
        linked: true,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(preview.clone())),
    );
    assert!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .unwrap()
            .details
            .iter()
            .any(|(label, _)| label == "Layout")
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomResolve)
            .contains("Local")
    );
    apply_control(&mut w, Control::CustomResolve);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected updated review");
    };
    assert!(
        matches!(*request, ClientMessage::ResolveWorkspaceImport { revision: 5, resolutions, .. }
        if resolutions.get("name") == Some(&ConflictChoice::Local))
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    let mut review = preview.clone();
    review.conflicts.remove(0);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(review.clone())),
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomResolveIncoming)
            .contains("Remove")
    );
    apply_control(&mut w, Control::CustomResolveIncoming);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected completed review");
    };
    assert!(
        matches!(*request, ClientMessage::ResolveWorkspaceImport { resolutions, .. }
        if resolutions.get("layout") == Some(&ConflictChoice::Incoming))
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(w.idle());
    review.conflicts.clear();
    review.proposed.assignments = (0..7)
        .map(|index| runner_entry(&format!("Assignment {index}")))
        .collect();
    review
        .proposed
        .widgets
        .push(timed_widget("Reviewed command"));
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(review)),
    );
    let settings = &w.app.state.settings;
    assert!(settings.control_order().any(|control| {
        matches!(control, Control::CustomDetail(_))
            && settings.label(control).contains("Reviewed command")
    }));
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(
        matches!(w.command(), UiCommand::Workbench { operation: WorkbenchOperation::Import, request, .. }
        if matches!(request.as_ref(), ClientMessage::ApplyWorkspaceImport { resolutions, .. }
            if resolutions.get("name") == Some(&ConflictChoice::Local)
                && resolutions.get("layout") == Some(&ConflictChoice::Incoming)))
    );
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Import,
        Ok(ResponsePayload::Workbench(state)),
    );
    assert!(w.app.state.settings.custom.import.is_none());
    w.commands.try_iter().for_each(drop);
    let mut exports = Vec::new();
    for file in ["first.toml", "second.toml"] {
        let path = w.root.path().join(file);
        w.app
            .state
            .settings
            .set_value(Control::CustomPath, path.to_str().unwrap());
        apply_control(&mut w, Control::CustomExport);
        let UiCommand::Workbench {
            operation, request, ..
        } = w.command()
        else {
            panic!("expected export")
        };
        assert!(
            matches!(*request, ClientMessage::ExportWorkspace { workspace_id } if workspace_id == id)
        );
        assert_eq!(operation, WorkbenchOperation::Export(path.clone()));
        exports.push((operation, path, file));
    }
    for (operation, path, file) in exports.into_iter().rev() {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::WorkbenchToml(file.into())),
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), file);
    }
}

#[test]
fn advanced_definition_validation_keeps_focus_and_preserves_edited_actions() {
    use daedalus_proto::workbench::{NamedAction, WidgetAction, WidgetDefinition};

    let ws = workspace("Advanced editor");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(3))),
    );
    w.commands.try_iter().for_each(drop);
    for control in [
        Control::CustomWidgetsPage,
        Control::CustomNew,
        Control::CustomAdvanced,
        Control::CustomOpenDefinition,
    ] {
        apply_control(&mut w, control);
    }
    assert_eq!(w.app.state.settings.focus, Control::CustomDefinition);
    assert!(
        w.app
            .state
            .settings
            .control_order()
            .any(|c| c == Control::CustomDefinition)
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomDefinition, "{ invalid");
    apply_control(&mut w, Control::CustomApplyDefinition);
    assert!(w.app.state.settings.error.is_some());
    assert!(w.app.state.settings.custom.advanced);
    assert!(w.idle());

    let definition = WidgetDefinition {
        actions: vec![NamedAction {
            id: "logs".into(),
            label: "Logs".into(),
            action: WidgetAction::Logs {
                role: PaneRole::Service,
            },
        }],
        ..Default::default()
    };
    w.app.state.settings.set_value(
        Control::CustomDefinition,
        &serde_json::to_string(&definition).unwrap(),
    );
    apply_control(&mut w, Control::CustomApplyDefinition);
    assert!(!w.app.state.settings.custom.advanced);
    assert_eq!(w.app.state.settings.focus, Control::CustomOpenDefinition);
    apply_control(&mut w, Control::CustomEditorDefinition);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Diagnostics");
    apply_control(&mut w, Control::CustomPreview);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(request.as_ref(), ClientMessage::PreviewWidget { definition: sent, .. } if sent == &definition)));
}

#[test]
fn widget_details_hold_action_output_until_explicit_refresh() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetInstance,
        WidgetResult, WidgetSnapshot,
    };

    let ws = workspace("Widget details");
    let id = ws.id;
    let agent = ws.panes[0].id;
    let mut w = modern_client(ws);
    let mut state = workbench_snapshot(1);
    state.document.widgets.push(WidgetInstance {
        id: "runner".into(),
        name: "Diagnostics".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            actions: vec![NamedAction {
                id: "terminal".into(),
                label: "Terminal".into(),
                action: WidgetAction::Terminal {
                    role: PaneRole::Agent,
                },
            }],
            ..Default::default()
        }),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
    let result = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: vec![(
            "Log".into(),
            (1..=10)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )],
    };
    let results = ResponsePayload::WidgetResults(vec![WidgetSnapshot {
        workbench_revision: None,
        id: "runner".into(),
        result: result.clone(),
    }]);
    daemon_widget_readings(&mut w, id, results.clone());
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    assert_eq!(w.app.state.settings.heading(), "Diagnostics");
    assert_eq!(
        w.app.state.settings.label(Control::CustomDetail(0)),
        "Log · line 1"
    );
    assert!(
        w.app
            .state
            .settings
            .control_order()
            .any(|c| c == Control::CustomDetail(9))
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomDetail(9)),
        "line 10"
    );

    apply_control(&mut w, Control::CustomViewAction(0));
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a widget action")
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { widget, action, .. }
        if widget == "runner" && action == "terminal")
    );
    let action_output = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Detailed output".into(),
        level: StatusLevel::Info,
        details: vec![],
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation.clone(),
        Ok(ResponsePayload::WidgetAction(WidgetActionResult::Output(
            action_output.clone(),
        ))),
    );
    daemon_widget_readings(&mut w, id, results.clone());
    assert_eq!(
        w.app.state.settings.inline_widget_output(),
        Some(&action_output)
    );
    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench {
        operation: refresh,
        request,
        ..
    } = w.command()
    else {
        panic!("expected a widget refresh");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::GetWidgetResults { refresh: Some(widget), .. }
        if widget == "runner")
    );
    daemon_workbench_reply(&mut w, id, refresh, Ok(results));
    assert_eq!(w.app.state.settings.custom.preview, Some(result));
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
            agent,
        ))),
    );
    assert!(!w.app.state.settings.open);
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
}

#[test]
fn widget_action_runner_opens_the_terminal_when_promoted() {
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetDisplay,
        WidgetElement, WidgetInstance, WorkspaceCommand,
    };

    for (primary, displayed) in [(true, false), (true, true), (false, true), (false, false)] {
        let ws = workspace("Widget runner action");
        let id = ws.id;
        let mut started = ws.panes[2].clone();
        started.id = PaneId::new();
        let started_id = started.id;
        let mut w = modern_client(ws);
        let mut snapshot = workbench_snapshot(4);
        snapshot.document.widgets.push(WidgetInstance {
            id: "checks".into(),
            name: "Checks".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                actions: vec![NamedAction {
                    id: "check".into(),
                    label: "Run checks".into(),
                    action: WidgetAction::Command {
                        command: WorkspaceCommand {
                            argv: vec!["check".into()],
                            env: vec![],
                            timeout_seconds: None,
                        },
                        run_in_runner: true,
                    },
                }],
                display: WidgetDisplay {
                    primary_action: primary.then(|| "check".into()),
                    elements: if displayed {
                        vec![WidgetElement::Button {
                            action: "check".into(),
                        }]
                    } else {
                        Vec::new()
                    },
                    ..WidgetDisplay::default()
                },
                ..WidgetDefinition::default()
            }),
        });
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(snapshot)),
        );
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);

        let (expected_cols, expected_rows) = w.app.launch_pane_size();
        apply_control(&mut w, Control::CustomViewAction(0));
        let UiCommand::Workbench {
            operation, request, ..
        } = w.command()
        else {
            panic!("expected a widget action");
        };
        if primary || displayed {
            assert!(matches!(request.as_ref(), ClientMessage::ActivateWidget {
                workspace_id, widget, revision: 4, action, cols, rows,
            } if *workspace_id == id && widget == "checks" && action.as_deref() == displayed.then_some("check")
                && (*cols, *rows) == (expected_cols, expected_rows)));
            daemon_workbench_reply(
                &mut w,
                id,
                operation,
                Ok(ResponsePayload::WidgetAction(
                    WidgetActionResult::RunnerStarted(started),
                )),
            );
            assert!(!w.app.state.settings.open);
            assert_eq!(w.app.state.focused_pane_id(), Some(started_id));
        } else {
            assert!(
                matches!(request.as_ref(), ClientMessage::InvokeWidgetAction {
                workspace_id, widget, action,
            } if *workspace_id == id && widget == "checks" && action == "check")
            );
            assert!(w.app.state.settings.open);
        }
    }
}

#[test]
fn delayed_widget_action_cannot_close_or_report_into_reopened_settings() {
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetInstance,
    };

    for reply_kind in ["pane", "error", "runner"] {
        let mut ws = workspace("Widget navigation");
        let id = ws.id;
        let agent = ws.panes[0].id;
        let runner = ws.panes[2].id;
        let mut started = ws.panes[2].clone();
        started.id = PaneId::new();
        let started_id = started.id;
        ws.panes[0].status = PaneStatus::Idle;
        let mut w = modern_client(ws);
        let mut state = workbench_snapshot(1);
        state.document.widgets.push(WidgetInstance {
            id: "terminal".into(),
            name: "Terminal".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                actions: vec![NamedAction {
                    id: "terminal".into(),
                    label: "Terminal".into(),
                    action: WidgetAction::Terminal {
                        role: PaneRole::Runner,
                    },
                }],
                ..Default::default()
            }),
        });
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);
        apply_control(&mut w, Control::CustomViewAction(0));
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("expected a widget action");
        };
        w.app.handle_settings_action(SettingsAction::Cancel);
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);
        let reply = match reply_kind {
            "pane" => Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
                runner,
            ))),
            "error" => Err("Older widget failure".into()),
            "runner" => Ok(ResponsePayload::WidgetAction(
                WidgetActionResult::RunnerStarted(started),
            )),
            _ => unreachable!(),
        };
        daemon_workbench_reply(&mut w, id, operation, reply);
        assert!(w.app.state.settings.open, "reply: {reply_kind}");
        assert!(w.app.state.settings.error.is_none(), "reply: {reply_kind}");
        assert_eq!(w.app.state.focused_pane_id(), Some(agent));
        if reply_kind == "runner" {
            assert!(w.app.state.panes.contains_key(&started_id));
            assert_eq!(w.app.state.pane_id_for_role(PaneRole::Runner), Some(runner));
            assert!(
                matches!(w.command(), UiCommand::RequestSnapshot { pane_id } if pane_id == started_id)
            );
        }
    }
}

#[test]
fn manual_widget_refresh_ignores_results_for_an_older_workbench_snapshot() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetInstance, WidgetResult, WidgetSnapshot,
    };

    let workspace = workspace("Manual refresh");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    let mut original = workbench_snapshot(1);
    original.document.widgets.push(WidgetInstance {
        id: "manual".into(),
        name: "Manual".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(original.clone())),
    );
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a widget refresh");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::GetWidgetResults { refresh: Some(widget), .. }
        if widget == "manual")
    );

    let mut edited = original;
    edited.revision = 2;
    edited.document.widgets[0].name = "Edited".into();
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(edited)),
    );
    let snapshot = |label: &str| WidgetSnapshot {
        workbench_revision: None,
        id: "manual".into(),
        result: WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: label.into(),
            level: StatusLevel::Ok,
            details: vec![],
        },
    };
    let current = snapshot("new-output");
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![current.clone()]),
    );
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResults(vec![snapshot("old-output")])),
    );

    assert_eq!(w.app.state.widget_results, vec![current.clone()]);
    assert_eq!(w.app.state.settings.custom.preview, Some(current.result));
}

#[test]
fn widget_poll_rejects_an_old_request_or_an_old_daemon_revision() {
    use daedalus_proto::workbench::{WidgetResult, WidgetSnapshot};

    let ws = workspace("Widget revision");
    let id = ws.id;
    let mut w = modern_client(ws);
    let reading = |label: &str, revision| WidgetSnapshot {
        id: "timer".into(),
        workbench_revision: revision,
        result: WidgetResult {
            observed_keys: Default::default(),
            label: label.into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: vec![],
            element_values: Default::default(),
        },
    };
    let mut initial = workbench_snapshot(1);
    let mut widget = timed_widget("Initial");
    widget.id = "timer".into();
    initial.document.widgets.push(widget);
    let next = |w: &mut Workbench, state| {
        daemon_workbench_reply(
            w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
        w.commands
            .try_iter()
            .find_map(|command| match command {
                UiCommand::Workbench {
                    operation: operation @ WorkbenchOperation::WidgetRead { .. },
                    ..
                } => Some(operation),
                _ => None,
            })
            .expect("expected a widget poll")
    };
    let first = next(&mut w, initial.clone());
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![reading("Old reading", Some(1))]),
    );
    assert_eq!(w.app.state.widget_results.len(), 1);
    w.app.open_widget_details(Some(0));

    initial.revision = 2;
    initial.document.widgets[0].name = "Edited".into();
    let current = next(&mut w, initial);
    assert!(w.app.state.widget_results.is_empty());
    assert!(w.app.state.settings.custom.preview.is_none());
    for (operation, revision) in [(first, None), (current.clone(), Some(1))] {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::WidgetResults(vec![reading(
                "Old reading",
                revision,
            )])),
        );
        assert!(w.app.state.widget_results.is_empty());
        assert!(w.app.state.settings.custom.preview.is_none());
    }
    let expected = reading("Current reading", Some(2));
    daemon_workbench_reply(
        &mut w,
        id,
        current,
        Ok(ResponsePayload::WidgetResults(vec![expected.clone()])),
    );
    assert_eq!(w.app.state.widget_results, vec![expected.clone()]);
    assert_eq!(w.app.state.settings.custom.preview, Some(expected.result));
}

#[test]
fn widget_report_refresh_keeps_the_reading_and_reports_failure_before_retry() {
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetInstance, WidgetResult, WidgetSnapshot,
    };

    let ws = workspace("Widget report refresh");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut state = workbench_snapshot(1);
    state.document.widgets.push(WidgetInstance {
        id: "checks".into(),
        name: "Checks".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    let snapshot = |label: &str| WidgetSnapshot {
        workbench_revision: None,
        id: "checks".into(),
        result: WidgetResult {
            label: label.into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: vec![],
            observed_keys: Default::default(),
            element_values: Default::default(),
        },
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![snapshot("Recorded result")]),
    );
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    let announces = |w: &Workbench, expected: &str| {
        let tree = accessibility::workbench_tree(
            &w.app.state,
            1100.,
            700.,
            1.,
            &mut accessibility::TerminalControls::default(),
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(expected))
        );
    };

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected refresh")
    };
    announces(&w, "Refreshing widget result…");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );
    apply_control(&mut w, Control::CustomRefresh);
    assert!(w.commands.try_recv().is_err());

    w.app.handle_settings_action(SettingsAction::Cancel);
    assert!(!w.app.state.settings.open);
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    announces(&w, "Refreshing widget result…");
    assert!(!w.app.state.settings.enabled(Control::CustomRefresh));
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );
    apply_control(&mut w, Control::CustomRefresh);
    assert!(w.commands.try_recv().is_err());

    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Err("Could not refresh the source.".into()),
    );
    announces(&w, "Could not refresh the source.");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected retry")
    };
    w.app.handle_settings_action(SettingsAction::Cancel);
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResults(vec![snapshot(
            "Updated result",
        )])),
    );
    announces(&w, "Widget result refreshed.");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Updated result"
    );

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected refresh")
    };
    apply_control(&mut w, Control::PreferencesPage);
    apply_control(&mut w, Control::CustomWidgetsPage);
    assert!(
        w.app
            .state
            .settings
            .widget_report_refresh_feedback()
            .is_none()
    );
    daemon_workbench_reply(&mut w, id, operation, Err("Retired request failed.".into()));
    assert!(
        w.app
            .state
            .settings
            .widget_report_refresh_feedback()
            .is_none()
    );
    assert!(w.app.state.settings.error.is_none());
}

#[test]
fn modern_folder_updates_reload_authoritative_setups_for_each_workspace() {
    let mut w = Workbench::new();
    let mut a = workspace("Portable");
    let mut b = workspace("Unconfigured");
    let mut c = workspace("Folder default");
    b.root_dir.clone_from(&a.root_dir);
    c.root_dir.clone_from(&a.root_dir);
    a.setup = Some(vec![runner_entry("Explicit")]);
    b.setup = None;
    c.setup = Some(vec![runner_entry("Old folder default")]);

    daemon_capabilities(&mut w, true);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        a.clone(),
        b.clone(),
        c.clone(),
    ]));
    w.commands.try_iter().for_each(drop);
    let new_default = vec![runner_entry("New folder default")];
    w.app.handle_daemon_event(UiEvent::ProjectSetupChanged {
        root_dir: a.root_dir.clone(),
        assignments: new_default.clone(),
    });
    assert!(matches!(
        w.command(),
        UiCommand::ReconcileWorkspaceMembership
    ));
    assert_eq!(
        w.app.project_setups.load(a.id).unwrap(),
        a.setup.clone().unwrap()
    );
    assert_eq!(
        w.app.project_setups.load(c.id).unwrap(),
        c.setup.clone().unwrap()
    );

    let (a_id, b_id, c_id) = (a.id, b.id, c.id);
    c.setup = Some(new_default.clone());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![a, b, c]));
    assert_eq!(
        w.app.project_setups.load(a_id).unwrap(),
        vec![runner_entry("Explicit")]
    );
    assert!(w.app.project_setups.load(b_id).unwrap().is_empty());
    assert_eq!(w.app.project_setups.load(c_id).unwrap(), new_default);
}

#[test]
fn late_import_creation_registers_without_closing_newer_settings() {
    use daedalus_proto::workbench::WorkspaceCreationPreview;

    let origin = workspace("Origin");
    let origin_id = origin.id;
    let other = workspace("Other");
    let other_id = other.id;
    let mut w = modern_client(origin.clone());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![origin, other]));
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);
    w.commands.try_iter().for_each(drop);
    w.app.state.settings.custom.creation = Some(WorkspaceCreationPreview {
        root_dir: w.root.path().join("imported"),
        incoming: workbench_snapshot(0).document,
        linked: false,
    });
    apply_control(&mut w, Control::CustomApplyImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected reviewed import creation");
    };
    assert!(matches!(
        *request,
        ClientMessage::ApplyWorkspaceCreation { .. }
    ));
    w.app.handle_settings_action(SettingsAction::Cancel);
    w.app.activate_workspace(other_id);
    w.app.open_workspace_settings();
    assert!(w.app.state.settings.open);

    let created = workspace("Imported");
    let created_id = created.id;
    daemon_workbench_reply(
        &mut w,
        origin_id,
        operation,
        Ok(ResponsePayload::WorkbenchCreated(created)),
    );
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == created_id)
    );
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert_eq!(w.app.state.settings.widget_workspace, Some(other_id));
    assert!(w.app.state.settings.open);
}

#[test]
fn workspace_creation_preview_stays_separate_from_existing_workspace_import() {
    use daedalus_proto::workbench::{WorkspaceCreationPreview, WorkspaceImportSource};

    let ws = workspace("Original workspace");
    let id = ws.id;
    let mut w = modern_client(ws);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);
    w.commands.try_iter().for_each(drop);

    let source = w.root.path().join("shared.toml");
    let root = w.root.path().join("selected");
    let content = "name = 'Shared workspace'";
    std::fs::write(&source, content).unwrap();
    w.app
        .state
        .settings
        .set_value(Control::CustomPath, source.to_str().unwrap());
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, root.to_str().unwrap());
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected new workspace review");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation {
            root_dir, source: WorkspaceImportSource::Text(text), linked: false,
        } if root_dir == &root && text == content)
    );

    let mut incoming = workbench_snapshot(0).document;
    incoming.name = "Shared workspace".into();
    incoming.widgets.push(timed_widget("Timer"));
    let preview = WorkspaceCreationPreview {
        root_dir: root,
        incoming,
        linked: false,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview.clone())),
    );
    assert!(w.app.state.settings.custom.import.is_none());
    let rows = &w
        .app
        .state
        .settings
        .custom
        .preview
        .as_ref()
        .unwrap()
        .details;
    assert!(
        rows.iter().any(|(label, value)| label.contains("Timer")
            && value.contains(r#""--argument with spaces""#))
    );
    assert!(rows.iter().any(|(_, value)| value.contains("TEST_OPTIONS")));
    assert!(
        rows.iter()
            .any(|(_, value)| value.contains("30s") && value.contains("runner completion"))
    );
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 650., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Label
            && node.label().is_some_and(|label| label.contains("Layout"))
            && !node.is_disabled()
    }));
    let replacement = w.root.path().join("different");
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, replacement.to_str().unwrap());
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(w.app.state.settings.custom.creation.is_none());
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected new destination review");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation { root_dir, .. } if root_dir == &replacement)
    );
    let preview = WorkspaceCreationPreview {
        root_dir: replacement,
        ..preview
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview.clone())),
    );
    apply_control(&mut w, Control::CustomApplyImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected reviewed creation");
    };
    assert!(matches!(
        operation,
        WorkbenchOperation::ImportCreation { .. }
    ));
    assert!(
        matches!(request.as_ref(), ClientMessage::ApplyWorkspaceCreation { preview: sent } if sent == &preview)
    );

    let mut created = workspace("Shared workspace");
    created.setup = Some(preview.incoming.assignments.clone());
    let created_id = created.id;
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkbenchCreated(created)),
    );
    assert_eq!(w.app.state.active_workspace_id, Some(created_id));
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == id)
    );
    assert_eq!(
        w.app.project_setups.load(created_id).unwrap(),
        preview.incoming.assignments
    );
    assert!(!w.app.state.settings.open);
}

#[test]
fn changing_the_edited_widget_does_not_rebase_its_draft() {
    use daedalus_proto::workbench::{WidgetDefinition, WidgetInstance};

    let ws = workspace("Existing edit");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut initial = workbench_snapshot(3);
    initial.document.widgets.push(WidgetInstance {
        id: "existing".into(),
        name: "Original widget".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    w.app.open_widget_details(Some(0));
    apply_control(&mut w, Control::CustomEdit);
    assert_eq!(
        w.app.state.settings.label(Control::CustomSave),
        "Save widget"
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Keep local draft");
    w.commands.try_iter().for_each(drop);

    let mut concurrent = initial;
    concurrent.revision = 4;
    concurrent.document.widgets.first_mut().unwrap().name = "Changed elsewhere".into();
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(concurrent)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomSave);
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    assert_eq!(
        w.app.state.settings.widget_recovery_hint(),
        Some("Widget changed. Loading replaces this draft.")
    );
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Keep local draft")
    );
    assert!(w.idle());
}

#[test]
fn duplicate_widget_test_keeps_the_in_flight_preview() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{NamedAction, WidgetAction, WidgetResult, WidgetStyle},
    };

    let ws = workspace("Preview admission");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    w.app.state.settings.set_value(Control::CustomName, "Draft");
    let draft = w.app.state.settings.custom.draft.as_mut().unwrap();
    draft.definition.display.style = WidgetStyle::Button;
    draft.definition.display.primary_action = Some("check".into());
    draft.definition.actions.push(NamedAction {
        id: "check".into(),
        label: "Run checks".into(),
        action: WidgetAction::Diff,
    });
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("preview");
    };

    apply_control(&mut w, Control::CustomPreview);
    assert!(w.idle(), "the same draft already has a preview in flight");
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Ready".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert_eq!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .map(|result| result.label.as_str()),
        Some("Ready")
    );
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 1000., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Button
            && node.label() == Some("Draft · Run checks · OK · Ready")
            && node.is_disabled()
            && !node.supports_action(accesskit::Action::Click)
    }));
}

#[test]
fn widget_preview_shows_the_tested_elements_before_saving() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{
            NamedAction, WidgetAction, WidgetDefinition, WidgetDisplay, WidgetElement, WidgetField,
            WidgetInstance, WidgetResult,
        },
    };

    let ws = workspace("Live widget preview");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut snapshot = workbench_snapshot(1);
    let metric = |field: &str, label: &str| WidgetField {
        source: "build".into(),
        field: field.into(),
        label: Some(label.into()),
    };
    snapshot.document.widgets.push(WidgetInstance {
        id: "release".into(),
        name: "Release checklist".into(),
        pinned: false,
        template: None,
        definition: Some(WidgetDefinition {
            display: WidgetDisplay {
                elements: vec![
                    WidgetElement::Status,
                    WidgetElement::Counter {
                        field: metric("passed", "Passed"),
                    },
                    WidgetElement::Progress {
                        field: metric("verified", "Verified"),
                        max: 10,
                    },
                    WidgetElement::Progress {
                        field: metric("pending", "Pending"),
                        max: 10,
                    },
                    WidgetElement::Button {
                        action: "diff".into(),
                    },
                ],
                ..Default::default()
            },
            actions: vec![NamedAction {
                id: "diff".into(),
                label: "View diff".into(),
                action: WidgetAction::Diff,
            }],
            ..Default::default()
        }),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomEdit);
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected a widget preview");
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            label: "In progress".into(),
            level: StatusLevel::Warn,
            observed_keys: Default::default(),
            element_values: [(
                "build".into(),
                [
                    ("passed".into(), "3".into()),
                    ("verified".into(), "7.5".into()),
                    ("pending".into(), "0x10".into()),
                ]
                .into(),
            )]
            .into(),
            details: vec![("Source".into(), "Release checks".into())],
        })),
    );
    let settings = &mut w.app.state.settings;
    let report = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .control_order()
            .filter(|control| matches!(control, Control::CustomDetail(_)))
            .map(|control| settings.label(control))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        report(settings),
        [
            "Status · In progress (Warning)",
            "Passed · 3",
            "Verified · 7.5 / 10",
            "Pending · Unavailable",
            "Source · Release checks",
        ]
    );
    let preview_rows = |width| {
        let layout = settings.layout(settings.modal_rect(width, 720., 1.), 1.);
        let preview = layout
            .live_widget_preview
            .expect("preview fits the settings dialog");
        for cell in preview.rows.iter().flat_map(|row| &row.cells) {
            assert!(cell.bounds.right() <= preview.bounds.right() + 0.1);
        }
        preview.rows.len()
    };
    assert!(preview_rows(390.) > preview_rows(1000.));
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 1000., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::ProgressIndicator
            && node.numeric_value() == Some(7.5)
            && node.max_numeric_value() == Some(10.)
    }));
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Label && node.value() == Some("Pending: Unavailable")
    }));
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Button
            && node.label() == Some("View diff")
            && node.is_disabled()
            && !node.supports_action(accesskit::Action::Click)
    }));
    let settings = &mut w.app.state.settings;
    settings.set_value(Control::CustomName, "Edited checklist");
    assert!(report(settings).is_empty());
}

#[test]
fn busy_widget_preview_rejection_settles_only_its_request() {
    use daedalus_proto::{StatusLevel, workbench::WidgetResult};

    let ws = workspace("Preview admission");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Original");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation: original,
        ..
    } = w.command()
    else {
        panic!("preview");
    };

    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Edited");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation: edited, ..
    } = w.command()
    else {
        panic!("edited preview");
    };
    assert_ne!(edited, original);

    daemon_workbench_reply(
        &mut w,
        id,
        edited,
        Err("A widget operation is already running.".into()),
    );
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("A widget operation is already running.")
    );
    daemon_workbench_reply(
        &mut w,
        id,
        original,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Original".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert!(w.app.state.settings.custom.preview.is_none());

    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("retry");
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Edited".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert_eq!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .map(|result| result.label.as_str()),
        Some("Edited")
    );
}

fn layout_client(split_view: bool) -> (WorkspaceId, Workbench, WorkbenchState) {
    let ws = workspace("Layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.app.state.settings.open = false;
    let mut initial = workbench_snapshot(1);
    initial.document.layout = daedalus_ui::layout::PaneSplits::default().portable(split_view);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    w.commands.try_iter().for_each(drop);
    (id, w, initial)
}

fn next_layout_save(w: &Workbench, id: WorkspaceId) -> (WorkbenchOperation, u64, WorkbenchState) {
    w.commands
        .try_iter()
        .find_map(|command| {
            let UiCommand::Workbench {
                operation, request, ..
            } = command
            else {
                return None;
            };
            let ClientMessage::UpdateWorkbench {
                workspace_id,
                revision,
                document,
                layout_only: true,
                edit: None,
            } = *request
            else {
                return None;
            };
            assert_eq!(workspace_id, id);
            Some((
                operation,
                revision,
                WorkbenchState {
                    revision: revision + 1,
                    document,
                    repo_baseline: None,
                },
            ))
        })
        .expect("expected layout save")
}

#[test]
fn first_split_waits_for_the_revision_zero_snapshot_and_survives_reconnect() {
    let ws = workspace("Fresh layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(!w.app.state.zoomed);
    assert!(w.commands.try_iter().any(|command| matches!(command,
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::GetWorkbench { workspace_id } if workspace_id == id)
    )));

    let mut initial = workbench_snapshot(0);
    initial.document.pane_widgets = snapshot_with_runner_label(0, "Project default")
        .document
        .pane_widgets;
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    let (operation, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 0);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.pane_widgets, initial.document.pane_widgets);
    assert_eq!(saved.document.assignments, initial.document.assignments);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(saved.clone())),
    );
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.state.zoomed = true;
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(saved)),
    );
    assert!(!w.app.state.zoomed);
    assert!(!w.app.layout_saves.contains_key(&id));
}

#[test]
fn first_layout_rebases_after_a_retried_legacy_widget_seed() {
    let ws = workspace("Legacy layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let mut legacy = WorkspaceWidgets::default();
    legacy.runner.label = Some("Legacy runner".into());
    workspace_widgets::save(&w.app.widget_directory, id, &legacy).unwrap();
    let initial = workbench_snapshot(0);
    let mut migrated = None;
    for attempt in 0..2 {
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(initial.clone())),
        );
        let UiCommand::Workbench {
            operation: WorkbenchOperation::Migration,
            request,
            ..
        } = w.command()
        else {
            panic!("expected a widget seed")
        };
        let ClientMessage::SeedLegacyWorkbench { document, .. } = *request else {
            panic!("expected a seed document");
        };
        assert!(!document.layout.split_view);
        assert_eq!(document.pane_widgets, Some(legacy.clone().into()));
        assert!(w.idle());
        if attempt == 0 {
            w.app.handle_ui_action(UiAction::ToggleZoom);
            assert!(w.idle());
            daemon_workbench_reply(
                &mut w,
                id,
                WorkbenchOperation::Migration,
                Err("Transient write failure".into()),
            );
        }
        migrated = Some(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
    }
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Migration,
        Ok(ResponsePayload::Workbench(migrated.unwrap())),
    );
    let (_, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.pane_widgets, Some(legacy.into()));
}

#[test]
fn a_split_toggle_while_switching_keeps_the_destination_dividers() {
    let first = workspace("First layout");
    let second = workspace("Second layout");
    let id = second.id;
    let mut w = modern_client(first.clone());
    w.commands.try_iter().for_each(drop);
    w.app.state.set_workspaces(vec![first.clone(), second]);
    let mut source = workbench_snapshot(1);
    source.document.layout.split_view = true;
    source.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        first.id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(source)),
    );
    assert!(!w.app.state.zoomed);

    w.app.activate_workspace(id);
    assert!(w.app.state.zoomed);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    w.commands.try_iter().for_each(drop);
    let mut destination = workbench_snapshot(3);
    destination
        .document
        .layout
        .splits
        .insert("column".into(), 450);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(destination)),
    );
    let (_, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.layout.splits["column"], 450);
}

#[test]
fn reversing_a_layout_before_acknowledgment_preserves_the_latest_choice() {
    let (id, mut w, original) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (first, revision, split) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert!(split.document.layout.split_view);

    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(w.app.state.zoomed);
    assert!(w.idle(), "only one layout save should be in flight");
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(split)));

    assert!(
        w.app.state.zoomed,
        "the first reply undid the latest choice"
    );
    let (second, revision, focused) = next_layout_save(&w, id);
    assert_eq!(revision, 2);
    assert_eq!(focused.document.layout, original.document.layout);
    daemon_workbench_reply(&mut w, id, second, Ok(ResponsePayload::Workbench(focused)));
    assert!(w.app.state.zoomed);
    assert!(w.commands.try_iter().all(|command| {
        !matches!(command, UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::UpdateWorkbench { .. }))
    }));
}

#[test]
fn layout_conflict_preserves_remote_change_to_acknowledged_divider() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, _, confirmed) = next_layout_save(&w, id);

    w.app.pointer.splits.move_divider(Divider::RightRow, 0.61);
    w.app.save_workbench_layout();
    assert!(w.idle());

    daemon_workbench_reply(
        &mut w,
        id,
        first,
        Ok(ResponsePayload::Workbench(confirmed.clone())),
    );
    let (second, revision, pending) = next_layout_save(&w, id);
    assert_eq!(revision, 2);
    assert_eq!(pending.document.layout.splits["right_row"], 610);

    let mut remote = confirmed;
    remote.revision = 3;
    remote.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        id,
        second,
        Ok(ResponsePayload::WorkbenchConflict(remote)),
    );
    let (_, revision, rebased) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert_eq!(rebased.document.layout.splits["column"], 680);
    assert_eq!(rebased.document.layout.splits["right_row"], 610);
}

#[test]
fn late_layout_ack_retires_intent_against_the_newer_watched_layout() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, _, confirmed) = next_layout_save(&w, id);
    w.app.pointer.splits.move_divider(Divider::RightRow, 0.61);
    w.app.save_workbench_layout();
    assert!(w.idle());

    let mut remote = confirmed.clone();
    remote.revision = 3;
    remote.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(remote)),
    );
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(confirmed)));

    let (_, revision, rebased) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert_eq!(rebased.document.layout.splits["column"], 680);
    assert_eq!(rebased.document.layout.splits["right_row"], 610);
    assert_eq!(w.app.pointer.splits.portable(true), rebased.document.layout);
}

#[test]
fn layout_conflict_rebases_the_latest_divider_without_overwriting_widget_changes() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, revision, first_ack) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert_eq!(first_ack.document.layout.splits["column"], 640);

    w.app.pointer.splits.move_divider(Divider::Column, 0.71);
    w.app.save_workbench_layout();
    assert!(w.idle());

    let mut other_client = snapshot_with_runner_label(3, "Updated runner");
    other_client
        .document
        .layout
        .splits
        .insert("future_split".into(), 475);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(other_client.clone())),
    );
    let outdated_conflict = snapshot_with_runner_label(2, "Earlier runner");
    daemon_workbench_reply(
        &mut w,
        id,
        first.clone(),
        Ok(ResponsePayload::WorkbenchConflict(outdated_conflict)),
    );

    let (second, revision, rebased) = next_layout_save(&w, id);
    assert_ne!(first, second);
    assert_eq!(revision, 3);
    assert_eq!(
        rebased.document.pane_widgets,
        other_client.document.pane_widgets
    );
    assert_eq!(rebased.document.layout.splits["column"], 710);
    assert_eq!(rebased.document.layout.splits["future_split"], 475);
    assert!(!w.app.state.zoomed);

    let mut stale_ack = first_ack;
    stale_ack.revision = 99;
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(stale_ack)));
    assert!(
        w.idle(),
        "the stale first token must not retire the second save"
    );
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.revision, 3);

    daemon_workbench_reply(&mut w, id, second, Ok(ResponsePayload::Workbench(rebased)));
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.revision, 4);
}

#[test]
fn reconnect_reuses_a_layout_mutation_id_only_for_the_same_reconciled_payload() {
    let (id, mut w, initial) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (first, original_revision, original) = next_layout_save(&w, id);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial)),
    );
    let (retry, revision, reconciled) = next_layout_save(&w, id);
    assert_eq!(retry, first);
    assert_eq!(revision, original_revision);
    assert_eq!(reconciled.document, original.document);
}

#[test]
fn reconnect_reloads_a_layout_base_and_workspace_removal_discards_the_pending_save() {
    let (id, mut w, initial) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (before_disconnect, _, old_ack) = next_layout_save(&w, id);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(w.app.state.zoomed);
    daemon_workbench_reply(
        &mut w,
        id,
        before_disconnect,
        Ok(ResponsePayload::Workbench(old_ack)),
    );
    assert!(w.app.state.zoomed);
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_workbench();
    assert!(w.commands.try_iter().any(|command| matches!(
        command, UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::WatchWorkbench { workspace_id } if workspace_id == id)
    )));
    let mut fresh = initial;
    fresh.revision = 6;
    fresh.document.layout.split_view = true;
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(fresh)),
    );
    assert!(w.app.state.zoomed);
    let (after_reconnect, revision, ack) = next_layout_save(&w, id);
    assert_eq!(revision, 6);
    assert!(!ack.document.layout.split_view);

    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(Vec::new()));
    w.commands.try_iter().for_each(drop);
    assert!(!w.app.layout_saves.contains_key(&id));
    daemon_workbench_reply(
        &mut w,
        id,
        after_reconnect,
        Ok(ResponsePayload::Workbench(ack)),
    );
    assert!(w.idle());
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
fn selected_workspace_reads_repository_status_and_cached_widget_results() {
    let ws = workspace("Shared indicators");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut snapshot = workbench_snapshot(3);
    snapshot.document.widgets.push(timed_widget("Health check"));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    assert!(w.commands.try_iter().any(|command| matches!(
        command,
        UiCommand::Workbench {
            workspace_id,
            request,
            ..
        } if workspace_id == id && *request == ClientMessage::GetWorkbench { workspace_id: id }
    )));
    w.app.poll_workbench();
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    w.commands.try_iter().for_each(drop);
    w.app.widget_refresh_at = None;
    w.app.poll_workbench();

    let requests: Vec<_> = w
        .commands
        .try_iter()
        .filter_map(|command| match command {
            UiCommand::Workbench {
                workspace_id,
                request,
                ..
            } if workspace_id == id => Some(*request),
            _ => None,
        })
        .collect();
    assert!(requests.contains(&ClientMessage::CheckWorkspaceRepo { workspace_id: id }));
    assert!(requests.contains(&ClientMessage::GetWidgetResults {
        workspace_id: id,
        refresh: None,
    }));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WorkspaceRepoStatus(Some(true))),
    );
    assert!(w.app.state.workbench_repo_update);
    assert!(
        w.app
            .state
            .toast
            .as_ref()
            .unwrap()
            .0
            .contains("Shared workspace setup available")
    );
}

#[test]
fn diagnostics_error_stays_in_the_originating_settings_visit() {
    for reopen in [false, true] {
        let ws = workspace("Diagnostics");
        let workspace_id = ws.id;
        let mut w = modern_client(ws);
        w.commands.try_iter().for_each(drop);
        apply_control(&mut w, Control::DiagnosticsPage);
        let UiCommand::InspectDiagnostics { ticket, .. } = w.command() else {
            panic!("expected diagnostics request");
        };
        if reopen {
            w.app.handle_settings_action(SettingsAction::Cancel);
            w.app.open_workspace_settings();
        } else {
            apply_control(&mut w, Control::AssignmentsPage);
        }
        assert!(w.app.state.settings.open);
        w.app.handle_daemon_event(UiEvent::Diagnostics {
            workspace_id,
            ticket,
            result: Box::new(Err("Late diagnostic error".into())),
        });
        assert!(w.app.state.settings.error.is_none());
    }
}

#[test]
fn settings_scope_and_diagnostics_reject_stale_reports_and_scroll_to_attributed_activity() {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::{
        ActionEvent, BoardSummary, EventCursor, EventPage, SessionInspection, WorkspaceInspection,
    };
    use daedalus_ui::bridge::DiagnosticReport;
    use std::time::Instant;
    use uuid::Uuid;

    let workspace = workspace("Diagnostics fixture");
    let id = workspace.id;
    let mut w = modern_client(workspace.clone());
    w.commands.try_iter().for_each(drop);
    w.app
        .handle_daemon_event(UiEvent::ActionFeedCapability(true));

    use daedalus_ui::theme::{ThemeName, ThemePreference};
    let controls: Vec<_> = w.app.state.settings.control_order().collect();
    for (heading, label) in [
        (Control::WorkspaceScopeHeading, "This workspace"),
        (Control::ClientScopeHeading, "This client"),
    ] {
        assert!(controls.contains(&heading));
        assert_eq!(w.app.state.settings.label(heading), label);
    }
    apply_control(&mut w, Control::PreferencesPage);
    apply_control(&mut w, Control::PreferenceTheme);
    apply_control(
        &mut w,
        Control::ChoosePreferenceTheme(ThemePreference::Preset(ThemeName::DaedalusLight)),
    );
    assert_eq!(w.app.ui_config.theme, ThemeName::DaedalusLight);
    assert!(w.commands.try_recv().is_err());

    let baseline = workbench_snapshot(4);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(baseline)),
    );
    apply_control(&mut w, Control::WorkspacePage);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::WorkspaceSplit);
    apply_control(&mut w, Control::Save);
    let UiCommand::Workbench {
        operation,
        workspace_id,
        request,
    } = w.command()
    else {
        panic!("expected shared settings write");
    };
    let ClientMessage::UpdateWorkbench {
        revision, document, ..
    } = *request
    else {
        panic!("expected typed workbench revision");
    };
    assert_eq!((workspace_id, revision), (id, 4));
    assert!(document.layout.split_view);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 5,
            document,
            repo_baseline: None,
        })),
    );

    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    let UiCommand::InspectDiagnostics {
        workspace_id,
        ticket,
    } = w.command()
    else {
        panic!("expected workspace and session inspection");
    };
    assert_eq!(workspace_id, id);
    assert!(
        w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );
    let lines_before = w.app.state.settings.diagnostics.lines.clone();
    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket: Uuid::new_v4(),
        result: Box::new(Err("stale diagnostic failure".into())),
    });
    assert_eq!(w.app.state.settings.diagnostics.lines, lines_before);
    assert!(w.app.state.settings.error.is_none());

    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Could not load diagnostics.".into())),
    });
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("Could not load diagnostics.")
    );
    assert!(
        !w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );

    apply_control(&mut w, Control::DiagnosticRefresh);
    let UiCommand::InspectDiagnostics {
        workspace_id,
        ticket,
    } = w.command()
    else {
        panic!("expected a new diagnostics request");
    };
    assert_eq!(workspace_id, id);
    assert!(w.app.state.settings.error.is_none());
    assert!(
        w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );

    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(DiagnosticReport {
            daemon: "fixture daemon".into(),
            terminal: "fixture PTY".into(),
            isolation: "fixture isolation".into(),
            workspace: Some(Box::new(WorkspaceInspection {
                workspace,
                workbench_revision: 12,
                board: BoardSummary {
                    participants: 2,
                    proposals: 1,
                    tasks: 3,
                    orchestrator: Some("lead".into()),
                    approval_mode: daedalus_proto::agent_bus::ApprovalMode::RequireApproval,
                },
            })),
            session: Some(SessionInspection {
                session_id: Uuid::new_v4(),
                origin: ActionOrigin::HumanAuthenticated,
                persistence_health: None,
            }),
        })),
    });
    let settings = &w.app.state.settings;
    assert!(settings.error.is_none());
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Workbench revision · 12")
    );
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line.ends_with("Authenticated human"))
    );
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "No workbench activity has been recorded.")
    );
    let headings = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .control_order()
            .filter(|control| matches!(control, Control::DiagnosticHeading(_)))
            .map(|control| settings.label(control))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        headings(settings),
        ["Daemon session", "Recent workspace activity", "Workspace"]
    );
    let copied = settings.diagnostic_report_text();
    assert!(copied.starts_with("Daemon session\n"));
    assert!(copied.contains("\n\nWorkspace\n"));
    assert!(copied.contains("Last successful refresh · "));
    assert!(!copied.contains("Last successful refresh · Unavailable"));
    assert!(copied.contains("\n\nRecent workspace activity\n"));

    let UiCommand::ReadActionEvents { token, after: None } =
        w.app.action_feed.request(Instant::now()).unwrap()
    else {
        panic!("expected initial activity cursor");
    };
    let cursor = EventCursor {
        epoch: Uuid::new_v4(),
        sequence: 1,
    };
    w.app.handle_daemon_event(UiEvent::ActionFeedPage {
        token,
        result: Ok(EventPage {
            cursor,
            gap: false,
            events: vec![ActionEvent {
                cursor,
                workspace_id: Some(id),
                action: "status.publish".into(),
                origin: ActionOrigin::AutomationAuthenticated,
            }],
        }),
    });
    let settings = &mut w.app.state.settings;
    let activity = settings
        .control_order()
        .find(|&control| {
            matches!(control, Control::DiagnosticLine(_))
                && settings.label(control) == "status.publish · Authenticated automation"
        })
        .expect("attributed activity is in the continuous report");
    let (width, height, dpi) = (900., 420., 1.);
    let modal = settings.modal_rect(width, height, dpi);
    let initial = settings.layout(modal, dpi);
    assert!(initial.scrollbar.is_some());
    assert!(
        !initial
            .controls
            .iter()
            .any(|&(control, _)| control == activity)
    );

    assert!(settings.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
    let end = settings.layout(modal, dpi);
    let mut reached_activity = end.controls.iter().any(|&(control, _)| control == activity);
    for _ in 0..settings.control_order().count() {
        if reached_activity {
            break;
        }
        settings.scroll_at(1, width, height, dpi);
        reached_activity = settings
            .layout(modal, dpi)
            .controls
            .iter()
            .any(|&(control, _)| control == activity);
    }
    assert!(reached_activity);
    assert!(
        end.controls
            .iter()
            .any(|&(control, _)| control == Control::Cancel)
    );

    settings.scroll_at(1, width, height, dpi);
    assert!(settings.layout(modal, dpi).scrollbar.unwrap().1.y < end.scrollbar.unwrap().1.y);
    assert!(settings.scroll_output_key(&Key::Named(NamedKey::Home), width, height, dpi));
    let top = settings.layout(modal, dpi);
    assert_eq!(top.scrollbar, initial.scrollbar);
    assert!(
        top.controls
            .iter()
            .any(|&(control, _)| control == Control::DiagnosticRefresh)
    );

    apply_control(&mut w, Control::DiagnosticRefresh);
    let UiCommand::InspectDiagnostics { ticket, .. } = w.command() else {
        panic!("expected an explicit diagnostics retry");
    };
    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Inspection unavailable".into())),
    });
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("Inspection unavailable")
    );
}

fn status_client(workspace: WorkspaceInfo) -> Workbench {
    let mut w = modern_client(workspace);
    w.app.state.connection = ConnectionState::Connected;
    w
}

fn status_request(w: &mut Workbench) -> (WorkbenchOperation, ClientMessage) {
    let UiCommand::Workbench {
        operation: operation @ WorkbenchOperation::StatusEdit(_),
        request,
        ..
    } = w.command()
    else {
        panic!("expected a workspace status update");
    };
    (operation, *request)
}

#[test]
fn workspace_status_distinguishes_agents_with_the_same_name_and_short_id() {
    let mut listing = workspace("Status Agent IDs");
    let first = &mut listing.panes[0];
    first.id = PaneId("12345678-1000-4000-8000-000000000001".parse().unwrap());
    first.session_name = Some("Review Agent".into());
    let mut second = first.clone();
    second.id = PaneId("12345678-2000-4000-8000-000000000001".parse().unwrap());
    listing.panes.push(second);
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::StatusAgentPane);
    let settings = &w.app.state.settings;
    let labels: Vec<_> = settings
        .control_order()
        .filter(|control| matches!(control, Control::ChooseStatusAgent(_)))
        .map(|control| settings.label(control))
        .collect();
    assert_eq!(
        labels,
        ["Review Agent · 123456781", "Review Agent · 123456782"]
    );
}

#[test]
fn workspace_status_blocks_duplicate_writes_without_locking_navigation() {
    let workspace = workspace("Status feedback");
    let id = workspace.id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "Ready");
    apply_control(&mut w, Control::PublishStatus);
    let (publish, _) = status_request(&mut w);

    assert_eq!(w.app.state.settings.focus, Control::StatusSource);
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Updating workspace status…", false))
    );
    assert!(w.app.state.settings.enabled(Control::StatusLabel));
    assert!(!w.app.state.settings.enabled(Control::ClearStatus));
    apply_control(&mut w, Control::PublishStatus);
    assert!(w.idle());
    apply_control(&mut w, Control::StatusBack);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Waiting for the previous status update…", false))
    );
    assert!(!w.app.state.settings.enabled(Control::PublishStatus));
    daemon_workbench_reply(&mut w, id, publish.clone(), Err("Old reply".into()));
    assert_eq!(w.app.state.settings.status_feedback(), None);
    assert!(w.app.state.settings.enabled(Control::PublishStatus));

    apply_control(&mut w, Control::ClearStatus);
    let (clear, _) = status_request(&mut w);
    daemon_workbench_reply(&mut w, id, publish, Ok(ResponsePayload::Ok));
    assert!(w.app.state.settings.status_update_pending());
    daemon_workbench_reply(&mut w, id, clear, Err("Daemon rejected the source".into()));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Daemon rejected the source", true))
    );
    assert!(w.app.state.toast.is_none());
}

#[test]
fn workspace_status_disconnect_releases_pending_write_with_an_inline_result() {
    let workspace = workspace("Status disconnect");
    let id = workspace.id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::ClearStatus);
    let (operation, _) = status_request(&mut w);
    apply_control(&mut w, Control::Cancel);
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    assert!(!w.app.state.settings.enabled(Control::ClearStatus));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(w.app.state.settings.status_feedback(), None);
    apply_control(&mut w, Control::ClearStatus);
    let (operation, _) = status_request(&mut w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.settings.status_update_pending());
    let (message, failed) = w.app.state.settings.status_feedback().unwrap();
    assert!(failed && message.contains("before retrying"));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert!(w.app.state.settings.status_feedback().unwrap().1);
}

#[test]
fn workspace_status_validates_fields_and_preserves_the_selected_agent() {
    use daedalus_proto::{AgentState, StatusLevel};

    let workspace = workspace("Status fixture");
    let id = workspace.id;
    let agent = workspace.panes[0].id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(
        matches!(w.command(), UiCommand::InspectDiagnostics { workspace_id, .. } if workspace_id == id)
    );
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(w.app.state.settings.focus, Control::StatusSource);

    w.app.state.settings.set_value(Control::StatusSource, " ");
    apply_control(&mut w, Control::ClearStatus);
    assert_eq!(
        w.app.state.settings.invalid_field,
        Some(Control::StatusSource)
    );
    assert!(w.idle());

    w.app
        .state
        .settings
        .set_value(Control::StatusSource, "  release.fixture  ");
    apply_control(&mut w, Control::PublishStatus);
    assert_eq!(
        w.app.state.settings.invalid_field,
        Some(Control::StatusLabel)
    );
    assert!(w.idle());

    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "  Verification  ");
    w.app
        .state
        .settings
        .set_value(Control::StatusDetail, "  Platform checks  ");
    for (level, label) in [
        (StatusLevel::Error, "Error"),
        (StatusLevel::Ok, "OK"),
        (StatusLevel::Info, "Info"),
        (StatusLevel::Warn, "Warning"),
    ] {
        apply_control(&mut w, Control::StatusLevelChoice);
        apply_control(&mut w, Control::ChooseStatusLevel(level));
        assert_eq!(
            w.app.state.settings.label(Control::StatusLevelChoice),
            format!("Level · {label}")
        );
        assert!(w.idle());
    }
    apply_control(&mut w, Control::PublishStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::PublishExternalStatus {
                workspace_id: Some(target), source, label, detail: Some(detail), level: StatusLevel::Warn, ..
            } if target == id && source == "release.fixture" && label == "Verification" && detail == "Platform checks"
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Status published.", false))
    );
    apply_control(&mut w, Control::ClearStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::ClearExternalStatus { workspace_id: Some(target), source, .. }
                if target == id && source == "release.fixture"
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    for state in [
        AgentState::Thinking,
        AgentState::WaitingForApproval,
        AgentState::Error,
        AgentState::Idle,
    ] {
        apply_control(&mut w, Control::AgentStateChoice);
        apply_control(&mut w, Control::ChooseAgentState(state));
        assert_eq!(w.app.state.settings.diagnostics.agent, Some((agent, state)));
        assert!(w.idle());
    }
    apply_control(&mut w, Control::SetAgentStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::SetAgentState { workspace_id: Some(target), pane_id: Some(pane),
                state: AgentState::Idle, .. } if target == id && pane == agent
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Agent state updated.", false))
    );
    apply_control(&mut w, Control::StatusBack);
    assert!(
        matches!(w.command(), UiCommand::InspectDiagnostics { workspace_id, .. } if workspace_id == id)
    );
    assert_eq!(w.app.state.settings.focus, Control::StatusPage);
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(w.app.state.settings.focus, Control::StatusSource);
    assert_eq!(
        w.app.state.settings.value(Control::StatusLabel),
        Some("  Verification  ")
    );
}

#[test]
fn retired_status_draft_does_not_transfer_to_the_replacement_agent() {
    use daedalus_proto::AgentState;

    let mut workspace = workspace("Status retargeting");
    let original = workspace.panes[0].id;
    let mut new_agent = workspace.panes[0].clone();
    new_agent.id = PaneId::new();
    let replacement = new_agent.id;
    workspace.panes.insert(0, new_agent);
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::AgentStateChoice);
    apply_control(&mut w, Control::ChooseAgentState(AgentState::Thinking));
    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "Keep this draft");
    let stale_submit = w.app.state.settings.activate(Control::SetAgentStatus);
    assert!(matches!(stale_submit, SettingsAction::Workbench { .. }));
    apply_control(&mut w, Control::AgentStateChoice);
    let stale_choice = Control::ChooseAgentState(AgentState::Thinking);
    w.app.state.settings.set_focus(stale_choice);

    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: original });
    assert_eq!(w.app.state.settings.focus, Control::AgentStateChoice);
    assert!(!w.app.state.settings.enabled(stale_choice));
    apply_control(&mut w, stale_choice);
    assert!(!w.app.state.settings.enabled(Control::SetAgentStatus));
    apply_control(&mut w, Control::SetAgentStatus);
    w.app.handle_settings_action(stale_submit);
    assert!(w.idle());
    assert_eq!(
        w.app.state.settings.value(Control::StatusLabel),
        Some("Keep this draft")
    );
    apply_control(&mut w, Control::AgentStateChoice);
    apply_control(&mut w, Control::ChooseAgentState(AgentState::Error));
    apply_control(&mut w, Control::SetAgentStatus);
    assert!(matches!(
        w.command(),
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), state: AgentState::Error, .. } if id == replacement)
    ));
}

#[test]
fn status_editor_selects_a_live_agent_without_switching_terminals() {
    let mut listing = workspace("Status agents");
    let focused = listing.panes[0].id;
    let mut other = listing.panes[0].clone();
    other.id = PaneId::new();
    other.session_name = Some("Review agent".into());
    other.agent_state = Some(daedalus_proto::AgentState::Thinking);
    let agent = other.id;
    listing.panes.insert(0, other);
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);

    let old = w.app.state.settings.activate(Control::SetAgentStatus);
    apply_control(&mut w, Control::StatusAgentPane);
    let picker = &w.app.state.settings;
    let choose = picker
        .control_order()
        .find(|control| {
            matches!(control, Control::ChooseStatusAgent(_))
                && picker.label(*control).contains("Review agent")
        })
        .unwrap();
    apply_control(&mut w, choose);
    assert_eq!(
        w.app
            .state
            .settings
            .picker_expanded(Control::StatusAgentPane),
        Some(false)
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::StatusAgentPane)
            .contains("Review agent")
    );
    assert_eq!(
        w.app.state.settings.diagnostics.agent,
        Some((agent, daedalus_proto::AgentState::Thinking))
    );
    w.app.handle_settings_action(old);
    assert!(w.idle());
    apply_control(&mut w, Control::SetAgentStatus);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), .. } if id == agent)));
    assert_eq!(w.app.state.pane_id_for_role(PaneRole::Agent), Some(focused));
}

#[test]
fn marked_presets_launch_only_after_the_matching_save_succeeds() {
    let ws = workspace("Batch presets");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let send_save = |w: &mut Workbench| {
        apply_control(w, Control::Launch);
        let UiCommand::SaveWorkspaceSettings {
            workspace_id,
            assignments,
            request_id,
            ..
        } = w.command()
        else {
            panic!("expected settings to save before launching");
        };
        assert_eq!(workspace_id, id);
        assert!(w.idle());
        (request_id, assignments)
    };
    for (preset, marked) in [
        (Control::Claude, true),
        (Control::Agy, true),
        (Control::Codex, false),
    ] {
        apply_control(&mut w, preset);
        if marked {
            if preset == Control::Claude {
                assert_eq!(
                    w.app.state.settings.label(Control::Launch),
                    "Save & launch claude"
                );
            }
            let mark = w
                .app
                .state
                .settings
                .control_order()
                .find(|&control| w.app.state.settings.label(control) == "Launch after saving")
                .expect("expected the draft checkbox");
            apply_control(&mut w, mark);
        }
    }

    assert_eq!(
        w.app.state.settings.label(Control::Launch),
        "Save & launch 2 presets"
    );
    assert_eq!(
        w.app.state.settings.assignment_launch_summary().as_deref(),
        Some("claude · claude  |  agy · agy")
    );
    let (rejected, _) = send_save(&mut w);
    w.app
        .workspace_settings_saved(id, rejected, Err("Settings conflicted".into()));
    assert!(w.app.state.settings.open);
    assert!(w.idle());

    let (confirmed, entries) = send_save(&mut w);
    w.app.workspace_settings_saved(id, rejected, Ok(()));
    assert!(w.idle());
    w.app.workspace_settings_saved(id, confirmed, Ok(()));
    assert!(w.app.state.settings.open);
    let UiCommand::LaunchSettingsPresets(initial) = w.command() else {
        panic!("expected the marked presets to launch");
    };
    assert_eq!(initial.workspace_id, id);
    assert!(initial.retry.is_none());
    assert_eq!(
        initial
            .assignments
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["claude", "agy"],
    );
    let failed = initial.assignments[1].clone();
    assert!(w.idle());
    w.app.workspace_presets_launched(
        id,
        initial.request_id,
        Ok(vec![(failed.clone(), "Executable missing".into())]),
    );
    assert_eq!(w.app.state.settings.focus, Control::RetryPresetLaunch);
    apply_control(&mut w, Control::SelectAssignment(1));
    assert_eq!(
        w.app
            .state
            .settings
            .checkbox_checked(Control::LaunchAfterSaving),
        Some(false)
    );
    apply_control(&mut w, Control::RetryPresetLaunch);
    let UiCommand::LaunchSettingsPresets(retry) = w.command() else {
        panic!("expected a retry without another save");
    };
    assert_eq!(retry.workspace_id, id);
    assert_eq!(retry.assignments, [failed]);
    assert_eq!(retry.retry.unwrap().assignments, Some(entries));
    assert_ne!(retry.request_id, initial.request_id);
    w.app
        .workspace_presets_launched(id, initial.request_id, Ok(Vec::new()));
    assert!(w.app.state.settings.open);
    w.app.handle_daemon_event(UiEvent::SettingsPresetsLaunched {
        workspace_id: id,
        request_id: retry.request_id,
        result: Ok(Vec::new()),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.focus, Control::SelectAssignment(1));
    w.app.settings_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.settings.open);
    assert!(w.idle());
}

#[test]
fn stale_painted_assignment_picker_option_does_not_activate_the_field_beneath_it() {
    use daedalus_ui::settings::PresetExecutable;
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    for (picker, option, below) in [
        (
            Control::Role,
            Control::ChooseRole(daedalus_proto::PaneRole::Agent),
            Control::Executable,
        ),
        (
            Control::ExecutablePreset,
            Control::ChooseExecutablePreset(PresetExecutable::Custom),
            Control::Argument(0),
        ),
    ] {
        let mut w = modern_client(workspace("Launch presets"));
        apply_control(&mut w, Control::Claude);
        apply_control(&mut w, picker);
        let settings = &w.app.state.settings;
        let layout = settings.layout(settings.modal_rect(1200., 900., 1.), 1.);
        let rect = layout
            .controls
            .iter()
            .find(|(control, _)| *control == option)
            .unwrap()
            .1;
        w.app.pointer.position = (rect.x + 5., rect.y + 5.);
        w.app.record_painted_settings_controls(metrics);
        apply_control(&mut w, picker);

        w.app.click_at(metrics);
        assert_eq!(w.app.state.settings.focus, picker);
        w.app.record_painted_settings_controls(metrics);
        w.app.click_at(metrics);
        assert_eq!(w.app.state.settings.focus, below);
    }
}

#[test]
fn keyboard_scrolling_cannot_retarget_a_queued_remove_argument_click() {
    let mut w = modern_client(workspace("Launch presets"));
    apply_control(&mut w, Control::Claude);
    for (index, value) in [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
    ]
    .into_iter()
    .enumerate()
    {
        apply_control(&mut w, Control::AddArgument);
        w.app
            .state
            .settings
            .set_value(Control::Argument(index), value);
    }
    w.app.state.settings.set_focus(Control::Argument(0));
    let metrics = ViewportMetrics {
        size: (1200, 700).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let settings = &w.app.state.settings;
    let modal = settings.modal_rect(1200., 700., 1.);
    let painted = settings.layout(modal, 1.);
    let first = painted
        .controls
        .iter()
        .find(|(control, _)| *control == Control::DropArgument(0))
        .unwrap()
        .1;
    assert_eq!(first.height, 29. * painted.unit);
    let argument = painted
        .controls
        .iter()
        .find(|(control, _)| *control == Control::Argument(0))
        .unwrap()
        .1;
    assert!(first.y >= argument.y && first.bottom() <= argument.bottom());
    assert!(argument.right() < first.x);
    let (x, y) = (first.x + 5., first.y + 5.);
    w.app.pointer.position = (x, y);
    w.app.record_painted_settings_controls(metrics);
    let retargeted = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .layout(modal, 1.)
            .controls
            .iter()
            .any(|(control, rect)| {
                matches!(control, Control::DropArgument(index) if *index > 0) && rect.contains(x, y)
            })
    };
    for _ in 0..16 {
        w.app.settings_key(&Key::Named(NamedKey::Tab));
        if retargeted(&w.app.state.settings) {
            break;
        }
    }
    assert!(retargeted(&w.app.state.settings));

    w.app.click_at(metrics);
    for (index, expected) in [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            w.app.state.settings.value(Control::Argument(index)),
            Some(expected)
        );
    }
}

#[test]
fn stale_painted_status_list_does_not_clear_a_replacement_row() {
    use daedalus_proto::{ExternalStatus, ServerEvent, StatusLevel};
    let listing = workspace("Published status sources");
    let workspace_id = listing.id;
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    let update = |source: &str, label: &str| {
        UiEvent::ServerEvent(ServerEvent::ExternalStatusUpdated {
            workspace_id,
            status: ExternalStatus {
                source: source.into(),
                label: label.into(),
                level: StatusLevel::Ok,
                detail: None,
                updated_at_ms: 0,
            },
        })
    };
    w.app.handle_daemon_event(update("first", "First check"));
    w.app.handle_daemon_event(update("second", "Second check"));
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let settings = &w.app.state.settings;
    let layout = settings.layout(settings.modal_rect(1200., 900., 1.), 1.);
    let rect = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::ClearListedStatus(0))
        .unwrap()
        .1;
    w.app.pointer.position = (rect.x + 5., rect.y + 5.);
    w.app.record_painted_settings_controls(metrics);
    let old = w.app.state.settings.activate(Control::ClearListedStatus(0));
    w.app.handle_daemon_event(update("first", ""));
    w.app.handle_settings_action(old);
    w.app.click_at(metrics);
    assert!(w.idle());
    w.app.record_painted_settings_controls(metrics);
    w.app.click_at(metrics);
    let (operation, request) = status_request(&mut w);
    assert!(
        matches!(request, ClientMessage::ClearExternalStatus { workspace_id: Some(id), source, .. }
            if id == workspace_id && source == "second")
    );
    daemon_workbench_reply(&mut w, workspace_id, operation, Ok(ResponsePayload::Ok));

    apply_control(&mut w, Control::ClearAllStatusSources);
    let UiCommand::ClearAllPublishedStatuses {
        workspace_id: id,
        token,
    } = w.command()
    else {
        panic!("expected the bulk status clear");
    };
    assert_eq!(id, workspace_id);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::StatusEdit(token),
        Ok(ResponsePayload::Ok),
    );
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Status cleared.", false))
    );
}

#[test]
fn visible_diagnostics_discards_the_retired_report_and_refreshes_on_reconnect() {
    use daedalus_proto::{actions::ActionOrigin, actions_v2::SessionInspection};
    use daedalus_ui::bridge::DiagnosticReport;

    let workspace = workspace("Diagnostic connection");
    let workspace_id = workspace.id;
    let mut w = modern_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    let UiCommand::InspectDiagnostics { ticket: old, .. } = w.command() else {
        panic!("expected a diagnostic inspection");
    };
    let session_id = uuid::Uuid::new_v4();
    let event = |ticket, daemon: &str| UiEvent::Diagnostics {
        workspace_id,
        ticket,
        result: Box::new(Ok(DiagnosticReport {
            daemon: daemon.to_owned(),
            terminal: "fixture".into(),
            isolation: "local".into(),
            workspace: None,
            session: Some(SessionInspection {
                session_id,
                origin: ActionOrigin::HumanAuthenticated,
                persistence_health: None,
            }),
        })),
    };
    let lines = |w: &Workbench| w.app.state.settings.diagnostics.lines.join("\n");
    w.app.handle_daemon_event(event(old, "retired daemon"));
    assert!(lines(&w).contains("retired daemon"));
    let focus = w.app.state.settings.focus;
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!lines(&w).contains("retired daemon"));
    w.app.handle_daemon_event(UiEvent::Connected);
    let UiCommand::InspectDiagnostics {
        workspace_id: current,
        ticket,
    } = w.command()
    else {
        panic!("visible Diagnostics should refresh after readiness");
    };
    assert_eq!(current, workspace_id);
    assert_ne!(ticket, old);
    assert_eq!(w.app.state.settings.focus, focus);
    assert!(w.app.state.settings.open && w.app.state.settings.is_diagnostics_page());
    w.app.handle_daemon_event(event(old, "retired daemon"));
    assert!(!lines(&w).contains("retired daemon"));
    w.app.handle_daemon_event(event(ticket, "current daemon"));
    assert!(lines(&w).contains("current daemon"));
    assert!(lines(&w).contains(&session_id.to_string()));
}

fn template_fixture(id: &str) -> daedalus_proto::workbench::WidgetTemplate {
    daedalus_proto::workbench::WidgetTemplate {
        id: id.into(),
        name: id.into(),
        definition: Default::default(),
    }
}

fn open_template_import(w: &mut Workbench) {
    apply_control(w, Control::CustomWidgetsPage);
    apply_control(w, Control::CustomSharing);
    let path = w.root.path().join("import.toml");
    std::fs::write(&path, "template file").unwrap();
    w.app
        .state
        .settings
        .set_value(Control::CustomPath, &path.to_string_lossy());
}

#[test]
fn template_decode_cannot_write_into_a_reopened_settings_visit() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Template visit");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![template_fixture("built-in")],
        })),
    );
    open_template_import(&mut w);
    apply_control(&mut w, Control::CustomImportTemplate);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected template decode");
    };
    assert!(matches!(
        *request,
        ClientMessage::DecodeWidgetTemplate { .. }
    ));
    apply_control(&mut w, Control::Cancel);
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::WidgetsPage);
    w.app
        .state
        .settings
        .set_value(Control::RunnerLabel, "New Settings visit");
    assert!(w.app.state.settings.open);
    daemon_workbench_reply(
        &mut w,
        id,
        operation.clone(),
        Ok(ResponsePayload::WidgetTemplate(template_fixture(
            "old import",
        ))),
    );
    assert!(w.idle(), "a dismissed import queued a library write");
    assert!(w.app.state.settings.error.is_none());
    daemon_workbench_reply(&mut w, id, operation, Err("old decode failed".into()));
    assert!(w.app.state.settings.error.is_none());
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("New Settings visit")
    );
}

#[test]
fn template_import_requires_a_loaded_library_even_at_revision_zero() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Template library loading");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    open_template_import(&mut w);
    assert!(!w.app.state.settings.enabled(Control::CustomImportTemplate));
    apply_control(&mut w, Control::CustomImportTemplate);
    assert!(w.idle());

    let built_in = template_fixture("built-in");
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![built_in.clone()],
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomImportTemplate));
    apply_control(&mut w, Control::CustomImportTemplate);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected template decode");
    };
    assert!(!w.app.state.settings.enabled(Control::CustomImportTemplate));
    let imported = template_fixture("imported");
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetTemplate(imported.clone())),
    );
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected template import commit");
    };
    let ClientMessage::UpdateWidgetTemplates {
        revision,
        templates,
    } = *request
    else {
        panic!("expected library update");
    };
    assert_eq!(revision, 0);
    assert_eq!(templates, vec![built_in, imported]);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates,
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomImportTemplate));
}

#[test]
fn saving_a_template_preserves_the_loaded_revision_zero_library() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Save a template");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let mut snapshot = workbench_snapshot(1);
    snapshot.document.widgets.push(timed_widget("Timer"));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    assert!(matches!(
        w.command(),
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::GetWidgetResults { .. })
    ));
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomEdit);
    assert!(w.app.state.settings.custom.draft.is_some());
    assert!(!w.app.state.settings.enabled(Control::CustomSaveTemplate));
    apply_control(&mut w, Control::CustomSaveTemplate);
    assert!(w.idle());

    let built_in = template_fixture("built-in");
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![built_in.clone()],
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomSaveTemplate));
    apply_control(&mut w, Control::CustomSaveTemplate);
    let UiCommand::Workbench { request, .. } = w.command() else {
        panic!("expected a template library update");
    };
    let ClientMessage::UpdateWidgetTemplates {
        revision,
        templates,
    } = *request
    else {
        panic!("expected a template library update");
    };
    assert_eq!(revision, 0);
    assert_eq!(templates.len(), 2);
    assert_eq!(templates[0], built_in);
    assert_eq!(templates[1].name, "Timer");
}

#[test]
fn settings_precision_wheel_moves_the_same_number_of_rows_at_each_scale() {
    use daedalus_ui::settings::DiagnosticSection;
    use winit::{dpi::PhysicalPosition, event::MouseScrollDelta};

    for scale in [1, 2] {
        let mut w = modern_client(workspace("Scrollable settings"));
        let scale_factor = scale as f32;
        let size = (900 * scale, 420 * scale);
        let metrics = ViewportMetrics {
            size: size.into(),
            scale_factor,
            cell: (8. * scale_factor, 16. * scale_factor),
        };
        let settings = &mut w.app.state.settings;
        settings.activate(Control::DiagnosticsPage);
        settings.set_diagnostics([(
            DiagnosticSection::Workspace,
            (0..100).map(|row| format!("Reading {row}")).collect(),
        )]);
        let scroll = |app: &DaedalusApp| {
            let settings = &app.state.settings;
            let modal = settings.modal_rect(size.0 as f32, size.1 as f32, scale_factor);
            settings.layout(modal, scale_factor).scrollbar.unwrap().1.y
        };
        let first = scroll(&w.app);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
        let next = scroll(&w.app);
        assert!(next > first);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., 1.));
        assert_eq!(scroll(&w.app), first);
        for expected in [first, next] {
            w.app.scroll_at(
                Some(metrics),
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., -15. * f64::from(scale))),
            );
            assert_eq!(scroll(&w.app), expected, "scale {scale}");
        }
    }
}

#[test]
fn settings_scrollbar_drags_to_the_end_and_clicks_back_to_the_start() {
    use daedalus_ui::settings::DiagnosticSection;

    let metrics = ViewportMetrics {
        size: (900, 420).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    for runner in [false, true] {
        let workspace = workspace("Scrollable settings");
        let workspace_id = workspace.id;
        let mut w = modern_client(workspace);
        let lines: Vec<_> = (0..100).map(|row| format!("Reading {row}")).collect();
        let settings = &mut w.app.state.settings;
        if runner {
            settings.open_runner_failure(
                workspace_id,
                daedalus_proto::FailureTrace {
                    pane_id: PaneId::new(),
                    command: None,
                    exit_code: 9,
                    cwd: None,
                    output: lines.join("\n"),
                    captured_at_ms: 0,
                    git_branch: None,
                    git_diff_stat: None,
                    runner_assignment: None,
                },
            );
        } else {
            settings.activate(Control::DiagnosticsPage);
            settings.set_diagnostics([(DiagnosticSection::Workspace, lines)]);
        }
        let scroll = |app: &DaedalusApp| {
            let settings = &app.state.settings;
            settings
                .layout(settings.modal_rect(900., 420., 1.), 1.)
                .scrollbar
                .unwrap()
        };
        let (track, thumb) = scroll(&w.app);
        let x = track.x + track.width / 2.;
        w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
        w.app.click_at(metrics);
        assert_eq!(scroll(&w.app).1, thumb);

        w.app
            .move_pointer(x - 100., track.bottom() + 10., Some(metrics));
        assert!((scroll(&w.app).1.bottom() - track.bottom()).abs() < 0.01);
        w.app.handle_left_mouse_up();
        w.app.move_pointer(x, track.y + 1., Some(metrics));
        assert!((scroll(&w.app).1.bottom() - track.bottom()).abs() < 0.01);

        w.app.click_at(metrics);
        assert_eq!(scroll(&w.app).1, thumb);
        w.app.state.settings.scroll_at(-3, 900., 420., 1.);
        let after_wheel = scroll(&w.app).1;
        assert_ne!(after_wheel, thumb);
        w.app.move_pointer(x, track.bottom(), Some(metrics));
        assert_eq!(scroll(&w.app).1, after_wheel);
        w.app.handle_left_mouse_up();
    }
}
