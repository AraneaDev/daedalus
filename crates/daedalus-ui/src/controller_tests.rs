use super::*;
use daedalus_proto::{PaneStatus, PaneSummary, SetupInspection, WorkspaceInfo};
use daedalus_ui::bridge::{PaneSelection, WorkbenchOperation};
use daedalus_ui::setup_review::SetupAction;
use daedalus_ui::workspace_form::WorkspaceFormAction;
use std::sync::mpsc::{Receiver, channel};
use tempfile::TempDir;
use winit::{
    event::MouseScrollDelta,
    keyboard::{Key, NamedKey},
};

struct Workbench {
    app: DaedalusApp,
    commands: Receiver<UiCommand>,
    root: TempDir,
}

mod agent_board;
mod coverage_paths;
mod membership;
mod sessions;
mod settings_workflows;
mod widget_library;
mod widget_viewport;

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
    workbench.app.state.workbench_capable = true;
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
    assert!(workbench.app.state.settings.widgets_saved);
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

impl Workbench {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: root.path().join("socket"),
            auth_token: None,
            initial_dir: root.path().to_owned(),
            default_agent: AgentPreset::Codex,
            auto_spawn_daemon: false,
        };
        let mut app = DaedalusApp::new(
            config,
            UiConfig::default(),
            None,
            &root.path().join("config.toml"),
            None,
        );
        let (tx, commands) = channel();
        app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
        app.handle_daemon_event(UiEvent::Connected);
        Self {
            app,
            commands,
            root,
        }
    }

    /// Nothing was sent apart from recent-project refreshes.
    fn idle(&self) -> bool {
        self.commands
            .try_iter()
            .all(|command| matches!(command, UiCommand::RefreshRecentProjects { .. }))
    }

    /// The next command, past the recent-project refresh every opened form asks for.
    fn command(&self) -> UiCommand {
        loop {
            match self
                .commands
                .try_recv()
                .expect("expected controller command")
            {
                UiCommand::RefreshRecentProjects { .. } => continue,
                command => return command,
            }
        }
    }

    fn begin_review(&mut self) {
        self.app
            .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
        assert!(self.app.state.workspace_form.open);
        let folder = self.root.path().to_owned();
        self.app.handle_workspace_form(WorkspaceFormAction::Save {
            name: "Workbench".into(),
            folder: folder.clone(),
        });
        let UiCommand::InspectSetup {
            session,
            root_dir,
            executables,
        } = self.command()
        else {
            panic!("expected inspection")
        };
        assert_eq!(root_dir, folder);
        assert!(executables.is_empty());
        self.app.handle_daemon_event(UiEvent::SetupInspected {
            session: session.wrapping_sub(1),
            result: Err("stale".into()),
        });
        assert!(!self.app.state.setup_review.open);
        self.app.handle_daemon_event(UiEvent::SetupInspected {
            session,
            result: Ok(inspection()),
        });
        assert_eq!(self.app.state.setup_review.host(), "daemon-host");
        assert!(self.app.state.setup_review.open);
    }
}

fn inspection() -> SetupInspection {
    SetupInspection {
        commands: vec![(PaneRole::Runner, vec!["cargo".into(), "test".into()])],
        available: vec!["cargo".into()],
        dependency_install: None,
        host: "daemon-host".into(),
        platform: "linux".into(),
    }
}

fn workspace(name: &str) -> WorkspaceInfo {
    let id = WorkspaceId::new();
    let panes = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
        .into_iter()
        .map(|role| PaneSummary {
            id: PaneId::new(),
            workspace_id: id,
            role,
            status: PaneStatus::Busy,
            cols: 80,
            rows: 24,
            cwd: None,
            last_exit_code: None,
            has_failure_trace: false,
            tab_activity: None,
            launch_preset: None,
            default_shell_fallback: None,
            session_name: None,
            agent_state: None,
        })
        .collect();
    WorkspaceInfo {
        id,
        name: name.into(),
        panes,
        root_dir: "/project".into(),
        slot_index: 0,
        project: Default::default(),
        setup: None,
        default_panes_pending: None,
        injected_env: Default::default(),
        port_offset: 0,
        compose_project_name: None,
        compose_teardown_available: None,
        git_branch: None,
        git_status: None,
        bound_ports: vec![],
        containers: vec![],
        external_statuses: vec![],
        manifest: None,
    }
}

#[test]
fn installer_resume_and_finish_preserve_the_current_workspace_and_settings() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    w.begin_review();
    w.app
        .handle_setup_action(SetupAction::Install(vec!["installer".into()]));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected setup creation");
    };
    let install_workspace = workspace("Installer workspace");
    let workspace_id = install_workspace.id;
    let pane_id = install_workspace.panes[2].id;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: install_workspace.clone(),
    });
    assert!(matches!(w.command(), UiCommand::InstallSetupTool { .. }));
    w.app.handle_daemon_event(UiEvent::SetupInstallerStarted {
        workspace_id,
        pane_id,
    });
    assert!(w.app.setup_installer_is_running());

    let other = workspace("Other");
    let other_id = other.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![
            install_workspace.clone(),
            other.clone(),
        ]));
    w.app.activate_workspace(other_id);
    w.app.open_workspace_settings();
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![install_workspace, other]));
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.app.setup_installer_is_running());
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert!(w.app.state.settings.open);

    w.commands.try_iter().for_each(drop);
    w.app
        .handle_daemon_event(UiEvent::SetupInstallerFinished(pane_id, Some(7)));
    let UiCommand::InspectSetup { session, .. } = w.command() else {
        panic!("expected a background setup check");
    };
    w.app
        .handle_settings_action(daedalus_ui::settings::SettingsAction::Cancel);
    w.app.activate_workspace(workspace_id);
    assert_eq!(w.app.state.active_workspace_id, Some(workspace_id));
    assert!(
        !w.app.state.setup_review.open,
        "a pending background check must leave the terminal usable"
    );
    let focused_pane = w.app.state.focused_pane_id().unwrap();
    w.app.commit_text("stay in the terminal".into());
    assert!(
        matches!(w.command(), UiCommand::SendTerminalText { pane_id, text }
            if pane_id == focused_pane && text == "stay in the terminal")
    );

    w.app.open_workspace_settings();
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert_eq!(w.app.state.active_workspace_id, Some(workspace_id));
    assert!(w.app.state.settings.open);
    assert!(!w.app.state.setup_review.open);
    assert!(w.app.state.setup_review.feedback.contains("exited 7"));
    w.app
        .handle_settings_action(daedalus_ui::settings::SettingsAction::Cancel);
    w.app.activate_workspace(workspace_id);
    assert!(w.app.state.setup_review.open);
    assert!(w.app.state.setup_review.feedback.contains("exited 7"));
}

#[test]
fn setup_open_outcomes_use_reviewed_launch_ids() {
    use daedalus_ui::setup_review::Control;

    for (select_processes, expected) in [
        (true, vec!["setup-agent", "setup-service"]),
        (false, vec![]),
    ] {
        let mut w = Workbench::new();
        daemon_capabilities(&mut w, true);
        w.begin_review();
        let review = &mut w.app.state.setup_review;
        review.set_value(1, "serve --dev");
        review.set_value(2, "unavailable-command");
        let mut host = inspection();
        host.available.extend(["codex".into(), "serve".into()]);
        review.refresh(host);
        review.activate(Control::Launch(2));
        assert_eq!(review.activate(Control::Open), SetupAction::None);
        assert!(review.feedback.contains("unavailable-command"));
        review.activate(Control::Launch(2));
        if select_processes {
            review.activate(Control::Launch(1));
        } else {
            review.activate(Control::Launch(0));
        }
        let action = review.activate(Control::Open);
        assert_eq!(action, SetupAction::Open);
        w.app.handle_setup_action(action);
        let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
            panic!("expected workspace creation");
        };
        let ws = workspace("Workbench");
        let id = ws.id;
        w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
            session,
            workspace: ws,
        });
        let UiCommand::ApplySetup {
            workspace_id,
            assignments,
            launch,
            ..
        } = w.command()
        else {
            panic!("expected reviewed setup to be applied");
        };
        assert_eq!(workspace_id, id);
        assert_eq!(assignments.len(), 3);
        assert_eq!(launch, expected);
    }
}

#[test]
fn first_workspace_installs_a_tool_then_applies_review_to_same_workspace() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    w.begin_review();
    let install = vec!["installer".to_string(), "tool".to_string()];
    w.app
        .handle_setup_action(SetupAction::Install(install.clone()));
    let UiCommand::CreateManualWorkspace {
        session,
        name,
        root_dir,
    } = w.command()
    else {
        panic!("expected workspace creation")
    };
    assert_eq!(name, "Workbench");
    assert_eq!(root_dir, w.root.path());
    w.app
        .handle_setup_action(SetupAction::Install(install.clone()));
    assert!(w.idle());
    let mut ws = workspace("Workbench");
    ws.setup = Some(vec![stored_setup().remove(0)]);
    let expected_baseline = ws.setup.clone();
    let id = ws.id;
    let pane = ws.panes[2].id;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    assert!(
        matches!(w.command(), UiCommand::InstallSetupTool { workspace_id, argv }
            if workspace_id == id && argv == install)
    );
    w.app.handle_daemon_event(UiEvent::SetupInstallerStarted {
        workspace_id: id,
        pane_id: pane,
    });
    assert!(w.app.setup_installer_is_running());
    assert!(!w.app.state.setup_review.open);
    assert_eq!(w.app.state.session_names[&pane], "Setup installer");
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert!(!w.app.state.workspace_form.open);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    let mut updated = ws;
    updated.setup = Some(stored_setup());
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![updated]));
    assert!(w.app.setup_installer_is_running());
    w.app
        .handle_daemon_event(UiEvent::SetupInstallerFinished(pane, Some(7)));
    assert!(w.app.state.setup_review.open);
    let UiCommand::InspectSetup {
        session,
        executables,
        ..
    } = w.command()
    else {
        panic!("expected tool refresh")
    };
    assert!(executables.contains(&"cargo".into()));
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert!(w.app.state.setup_review.feedback.contains("exited 7"));
    w.app.handle_setup_action(SetupAction::Open);
    assert!(
        matches!(w.command(), UiCommand::ApplySetup { workspace_id, assignments, expected, .. }
            if workspace_id == id
                && expected.assignments == expected_baseline
                && assignments.iter().any(|a| a.id == "setup-runner" && a.argv == ["cargo", "test"]))
    );
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id: id,
        error: Some("start failed".into()),
    });
    assert_eq!(w.app.state.setup_review.feedback, "start failed");
    w.app.handle_setup_action(SetupAction::Open);
    assert!(
        matches!(w.command(), UiCommand::ApplySetup { workspace_id, .. } if workspace_id == id)
    );
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id: id,
        error: None,
    });
    assert!(!w.app.state.setup_review.open);
    assert_eq!(w.app.state.active_workspace_id, Some(id));
}

#[test]
fn guided_setup_on_an_old_daemon_remembers_an_explicitly_empty_local_setup() {
    const CHILD: &str = "DAEDALUS_TEST_GUIDED_LOCAL_SETUP";
    if !run_in_isolated_profile(
        "controller_tests::guided_setup_on_an_old_daemon_remembers_an_explicitly_empty_local_setup",
        CHILD,
    ) {
        return;
    }
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, false);
    w.begin_review();
    w.app
        .handle_setup_action(SetupAction::Install(vec!["installer".into()]));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation");
    };
    let ws = workspace("Workbench");
    let id = ws.id;
    daedalus_ui::assignments::save(id, &[]).unwrap();
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws,
    });
    assert!(matches!(w.command(), UiCommand::InstallSetupTool { .. }));
    w.app.handle_daemon_event(UiEvent::SetupInstallerFailed {
        workspace_id: id,
        message: "simulated installer failure".into(),
    });
    w.app.handle_setup_action(SetupAction::Open);
    let UiCommand::ApplySetup { expected, .. } = w.command() else {
        panic!("expected to apply the workspace setup");
    };
    assert_eq!(expected.assignments, Some(Vec::new()));
}

#[test]
fn review_revisit_preserves_tool_commands_and_disconnect_clears_pending_creation() {
    let mut w = Workbench::new();
    w.begin_review();
    w.app.handle_setup_action(SetupAction::Back);
    assert!(w.app.state.workspace_form.open);
    w.app.handle_workspace_form(WorkspaceFormAction::Save {
        name: "Renamed".into(),
        folder: w.root.path().to_owned(),
    });
    let UiCommand::InspectSetup {
        session,
        executables,
        ..
    } = w.command()
    else {
        panic!("expected folder inspection")
    };
    assert!(executables.contains(&"cargo".into()));
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert_eq!(w.app.state.setup_review.name, "Renamed");
    w.app.handle_setup_action(SetupAction::Open);
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected creation")
    };
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceFailed {
        session,
        message: "occupied".into(),
    });
    assert_eq!(w.app.state.setup_review.feedback, "occupied");
    w.app.handle_setup_action(SetupAction::Open);
    assert!(matches!(
        w.command(),
        UiCommand::CreateManualWorkspace { .. }
    ));
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.setup_review.open);
    assert_eq!(w.app.state.connection, ConnectionState::Reconnecting);
    w.app.bridge = None;
    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.handle_workspace_form(WorkspaceFormAction::Save {
        name: "offline".into(),
        folder: w.root.path().into(),
    });
    assert!(
        w.app
            .state
            .workspace_form
            .error
            .as_deref()
            .unwrap()
            .contains("Reconnect")
    );
    w.app.workspace_form_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.workspace_form.open);
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    assert!(!w.app.state.workspace_form.open);
}

#[test]
fn find_submits_the_current_query_after_initial_hydration() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connecting;
    let ws = workspace("Search during startup");
    let pane_id = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane_id));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("during startup".into()));
    w.app
        .handle_ui_action(UiAction::SearchSetQuery("current query".into()));
    w.app.handle_ui_action(UiAction::SearchNext);
    assert!(w.app.state.search.as_ref().unwrap().error.is_some());
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(matches!(
        w.command(),
        UiCommand::SearchPane { pane_id: target, query, .. }
            if target == pane_id && query == "current query"
    ));
    assert!(w.app.state.search.as_ref().unwrap().error.is_none());
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.idle());
}

#[test]
fn find_retries_the_retained_query_when_the_bridge_reconnects() {
    let mut w = Workbench::new();
    let ws = workspace("Search");
    let pane_id = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("retained".into()));
    let UiCommand::SearchPane {
        generation: interrupted,
        ..
    } = w.command()
    else {
        panic!("expected the original search");
    };

    w.app.handle_daemon_event(UiEvent::Disconnected);
    let bridge = w.app.bridge.take();
    w.app.handle_ui_action(UiAction::SearchNext);
    assert!(w.app.state.search.as_ref().unwrap().error.is_some());
    assert!(w.idle());

    w.app.bridge = bridge;
    w.app
        .handle_daemon_event(UiEvent::Snapshot(daedalus_proto::GridSnapshot {
            pane_id,
            seq: 1,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: Vec::new(),
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
        }));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Connected);
    let UiCommand::SearchPane {
        pane_id: target,
        query,
        generation,
        ..
    } = w.command()
    else {
        panic!("expected the retained query after reconnect");
    };
    assert_eq!(target, pane_id);
    assert_eq!(query, "retained");
    assert_ne!(interrupted, generation);
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        matches: Vec::new(),
        total_scrollback: 0,
    });
    assert_eq!(
        w.app
            .state
            .search
            .as_ref()
            .unwrap()
            .result_label()
            .as_deref(),
        Some("No matches")
    );
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.idle());
}

#[test]
fn search_rejects_stale_results_and_routes_input_and_scrollback_to_the_selected_session() {
    use daedalus_proto::{GridRow, GridSnapshot, SearchMatch};
    let mut w = Workbench::new();
    let ws = workspace("Search");
    let pane = ws.panes[1].id;
    w.app.handle_daemon_event(UiEvent::WorkspaceCreated(ws));
    w.app.activate_session(HitTarget::SelectSession(pane));
    assert_eq!(w.app.state.focused_role, PaneRole::Service);
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: pane,
        seq: 1,
        cols: 80,
        rows: 24,
        cursor: Default::default(),
        rows_data: (0..24)
            .map(|n| GridRow {
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
                row_index: n,
                abs_row: 100 + u64::from(n),
                cells: vec![],
            })
            .collect(),
        scrollback_len: 100,
        history_generation: 0,
    }));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app.handle_ui_action(UiAction::SearchText("test!".into()));
    let UiCommand::SearchPane {
        pane_id,
        generation: old,
        query,
        ..
    } = w.command()
    else {
        panic!("expected search")
    };
    assert_eq!((pane_id, query.as_str()), (pane, "test!"));
    w.app.handle_ui_action(UiAction::SearchBackspace);
    assert!(matches!(w.command(), UiCommand::SearchPane { query, .. } if query == "test"));
    w.app.handle_ui_action(UiAction::SearchToggleCase);
    let UiCommand::SearchPane {
        generation: before_submit,
        case_sensitive,
        ..
    } = w.command()
    else {
        panic!("expected search")
    };
    assert!(case_sensitive);
    w.app.handle_ui_action(UiAction::SearchSubmit);
    let UiCommand::SearchPane {
        generation,
        query,
        case_sensitive,
        ..
    } = w.command()
    else {
        panic!("expected an explicit search request");
    };
    assert_eq!(query, "test");
    assert!(case_sensitive);
    assert_ne!(before_submit, generation);
    let results = |generation| UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: [101, 5]
            .into_iter()
            .map(|abs_row| SearchMatch {
                continuations: Vec::new(),
                abs_row,
                start_col: 0,
                end_col: 4,
            })
            .collect(),
    };
    w.app.handle_daemon_event(results(old));
    w.app.handle_daemon_event(results(before_submit));
    assert!(w.app.state.search.as_ref().unwrap().matches.is_empty());
    w.app.handle_daemon_event(results(generation));
    assert_eq!(w.app.state.search.as_ref().unwrap().current_index, 0);
    w.app.handle_ui_action(UiAction::SearchNext);
    let UiCommand::RequestScrollback {
        pane_id,
        generation,
        offset_from_bottom,
        count,
        ..
    } = w.command()
    else {
        panic!("expected history request")
    };
    assert_eq!(pane_id, pane);
    assert!(offset_from_bottom > 0);
    assert_eq!(count, 24);
    w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        page: None,
        rows: vec![],
    });
    w.app.handle_ui_action(UiAction::SearchPrev);
    assert_eq!(w.app.state.search.as_ref().unwrap().current_index, 0);
    w.app.handle_ui_action(UiAction::SearchCancel);
    assert!(w.app.state.search.is_none());
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    assert!(w.app.state.panes[&pane].requested_scroll_offset > 0);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    assert_eq!(w.app.state.panes[&pane].requested_scroll_offset, 0);
    w.app
        .handle_ui_action(UiAction::SendBytes(b"pwd\r".to_vec()));
    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Confirm,
    ));
    let mut pending = w
        .commands
        .try_iter()
        .filter(|c| !matches!(c, UiCommand::RequestScrollback { .. }));
    assert!(
        matches!(pending.next(), Some(UiCommand::SendInput { pane_id, data}) if pane_id == pane && data == b"pwd\r")
    );
    assert!(
        matches!(pending.next(), Some(UiCommand::ClosePaneFromDialog { pane_id: id, .. }) if id == pane)
    );
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: pane });
    assert!(!w.app.state.panes.contains_key(&pane));
}

#[test]
fn command_palette_context_and_shortcuts_prioritize_the_current_view_and_confirm_closing() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    assert_eq!(
        w.app.state.action_palette.commands.first().unwrap().label(),
        "New workspace"
    );
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);

    let mut current = workspace("Command contexts");
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![current.clone()]));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    assert_eq!(
        w.app.state.action_palette.commands.first().unwrap().label(),
        "Search terminal"
    );
    let search = w.app.state.action_palette.commands[0];
    assert_eq!(search.group(), daedalus_ui::state::CommandGroup::Terminal);
    assert_eq!(search.shortcut(false, false), Some("Ctrl+Shift+F"));
    assert_eq!(search.shortcut(true, false), Some("Cmd+F"));
    w.app.handle_ui_action(UiAction::CommandPaletteSetQuery(
        "find terminal text".into(),
    ));
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.search.is_some());
    w.app.handle_ui_action(UiAction::ToggleSearch);

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.terminal_close_modal.target.is_some());
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Cancel,
    ));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    let layout =
        daedalus_ui::layout::overlays::action_palette_choices_layout(800., 600., 1., &w.app.state);
    let Some((heading, daedalus_ui::layout::overlays::PickerRow::Group(group))) =
        layout.visible_rows().next()
    else {
        panic!("expected terminal group before the close command");
    };
    assert_eq!(group.label(), "Terminal");
    let metrics = ViewportMetrics {
        size: (800, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let click = |app: &mut DaedalusApp, area: daedalus_ui::layout::Rect| {
        app.handle_cursor_moved(area.x + area.width / 2., area.y + area.height / 2.);
        app.click_at(metrics);
    };
    click(&mut w.app, heading);
    assert!(w.app.state.action_palette.open);
    assert!(w.app.state.terminal_close_modal.target.is_none());
    click(
        &mut w.app,
        layout.choice_rect(0).expect("close command visible"),
    );
    assert!(w.app.state.terminal_close_modal.target.is_some());
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Cancel,
    ));
    assert!(
        !w.commands
            .try_iter()
            .any(|message| matches!(message, UiCommand::ClosePaneFromDialog { .. }))
    );

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("agent board".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    let commands = &w.app.state.action_palette.commands;
    assert_eq!(commands[0].label(), "Terminals");
    assert_eq!(commands[0].shortcut(false, true), Some("Ctrl+Shift+G"));
    let settings = commands
        .iter()
        .find(|command| command.label() == "Workspace settings")
        .unwrap();
    assert_eq!(settings.shortcut(false, true), None);
    assert!(
        !w.app
            .state
            .action_palette
            .commands
            .iter()
            .any(|command| command.label() == "Close terminal")
    );
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    assert!(!w.app.state.action_palette.query_focused);
    current.panes.clear();
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![current]));
    assert!(w.app.state.action_palette.open);
    assert!(w.app.state.action_palette.query_focused);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(w.app.state.terminal_close_modal.target.is_none());
}

#[test]
fn command_palette_query_focus_keeps_selected_commands_and_ime_routing() {
    use daedalus_ui::layout::overlays::action_palette_choices_layout;
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCreated(workspace("Command query")));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app.commit_text("検索".into());
    assert_eq!(w.app.state.action_palette.query, "検索");
    assert!(w.app.state.action_palette.query_focused);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(w.idle());

    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    assert!(!w.app.state.action_palette.query_focused);
    let selected = w.app.state.action_palette.selected_index;
    let viewport = ViewportMetrics {
        size: (320, 460).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let query = action_palette_choices_layout(320., 460., 1., &w.app.state).query();
    w.app
        .handle_cursor_moved(query.x + 5., query.y + query.height * 0.5);
    w.app.click_at(viewport);
    assert!(w.app.state.action_palette.query_focused);
    assert_eq!(w.app.state.action_palette.selected_index, selected);

    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::Tab),
        &Key::Named(NamedKey::Tab),
        None,
        false,
    );
    assert!(!w.app.state.action_palette.query_focused);
    assert_eq!(w.app.state.action_palette.selected_index, selected);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("Search terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.search.is_some());
}

#[test]
fn terminal_close_confirms_the_original_pane_and_defaults_to_cancel() {
    use winit::keyboard::{KeyCode, PhysicalKey};
    let press = |app: &mut DaedalusApp, code, key, repeat| {
        app.key_pressed(PhysicalKey::Code(code), &Key::Named(key), None, repeat);
    };
    let mut w = Workbench::new();
    let ws = workspace("Terminal close");
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.state.connection = ConnectionState::Connected;
    w.app.handle_ui_action(UiAction::CloseTerminal);
    assert!(w.idle(), "opening confirmation must not stop the terminal");
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(
        w.idle(),
        "Enter on initial Cancel must not stop the terminal"
    );

    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab, false);
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: id, .. } if id == agent)
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, true);
    assert!(w.idle(), "held Enter must not reach the surviving terminal");
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: agent });
    assert!(w.app.state.terminal_close_modal.target.is_none());

    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: runner });
    press(&mut w.app, KeyCode::Escape, NamedKey::Escape, false);
    assert!(
        !w.commands
            .try_iter()
            .any(|message| matches!(message, UiCommand::ClosePaneFromDialog { .. }))
    );
}

#[test]
fn terminal_close_keeps_its_original_target_until_the_daemon_replies() {
    use daedalus_ui::input::TerminalCloseAction;

    let mut w = Workbench::new();
    let ws = workspace("Terminal close retry");
    let pane = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.open_terminal_close(pane);
    let session = w.app.state.terminal_close_modal.session();
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Confirm));
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: target, session: sent }
        if target == pane && sent == session)
    );
    assert_eq!(w.app.state.terminal_close_modal.target, Some(pane));
    assert_eq!(
        w.app.state.terminal_close_modal.submission_status(),
        Some(("Closing terminal…", false))
    );
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Activate));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::TerminalCloseFailed {
        pane_id: pane,
        session,
        message: "Could not stop terminal.".into(),
    });
    assert_eq!(w.app.state.terminal_close_modal.target, Some(pane));
    assert_eq!(
        w.app.state.terminal_close_modal.submission_status(),
        Some(("Could not stop terminal.", true))
    );
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Activate));
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: target, session: sent }
        if target == pane && sent == session)
    );
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: pane });
    assert!(w.app.state.terminal_close_modal.target.is_none());
    w.app.open_terminal_close(runner);
    w.app.handle_daemon_event(UiEvent::TerminalCloseFailed {
        pane_id: pane,
        session,
        message: "Stale failure.".into(),
    });
    assert_eq!(w.app.state.terminal_close_modal.target, Some(runner));
    assert!(
        w.app
            .state
            .terminal_close_modal
            .submission_status()
            .is_none()
    );
}

#[test]
fn local_approval_enter_uses_focused_choice_and_new_prompts_start_on_decline() {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::{ActionRequest, client_local::Prompt};
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let prompt = |approval_id| {
        UiEvent::LocalPrompt(Some(Box::new(Prompt {
            approval_id,
            requester: ActionOrigin::DaemonRpc,
            request: ActionRequest::ClipboardReadText {},
            expires_in_ms: 1000,
        })))
    };
    let press = |app: &mut DaedalusApp, code: KeyCode, key| {
        app.key_pressed(code.into(), &Key::Named(key), None, false);
    };
    let first = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(first));
    let tree = accessibility::workbench_tree(&w.app.state, 720., 480., 1., &mut Default::default());
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("Read clipboard text")
            && node
                .description()
                .is_some_and(|text| text.contains("Requester details unavailable"))
    }));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Share clipboard once"))
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: false } if approval_id == first)
    );

    let second = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(second));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab);
    w.app.handle_daemon_event(prompt(second));
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: true } if approval_id == second)
    );

    let third = uuid::Uuid::new_v4();
    let fourth = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(third));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab);
    w.app.state.local_prompt_scroll_limit = 10;
    press(&mut w.app, KeyCode::PageDown, NamedKey::PageDown);
    assert_eq!(w.app.state.local_prompt_scroll, 6);
    press(&mut w.app, KeyCode::End, NamedKey::End);
    assert_eq!(w.app.state.local_prompt_scroll, 10);
    assert!(w.idle(), "reviewing details must not decide the approval");
    w.app.handle_daemon_event(prompt(fourth));
    assert_eq!(w.app.state.local_prompt_scroll, 0);
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: false } if approval_id == fourth)
    );
}

#[test]
fn palette_presets_worktrees_and_confirmation_send_the_selected_workspace_ids() {
    use daedalus_proto::{CustomAction, WorkspaceManifest};
    use daedalus_ui::state::AgentPickerChoice;
    let mut w = Workbench::new();
    let mut ws = workspace("Tools");
    let id = ws.id;
    let agent = ws.panes[0].id;
    ws.manifest = Some(WorkspaceManifest {
        actions: ["build", "lint"]
            .into_iter()
            .map(|id| CustomAction {
                id: id.into(),
                label: id.into(),
                command: id.into(),
                target: PaneRole::Runner,
                shortcut: None,
            })
            .collect(),
        ..Default::default()
    });
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::ToggleActionPalette);
    w.app.handle_ui_action(UiAction::ActionPaletteUp);
    assert_eq!(w.app.state.action_palette.selected_index, 1);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::RunWorkspaceAction { workspace_id, action_id}
            if workspace_id == id && action_id == "build")
    );
    let choose_preset = |w: &mut Workbench, preset| {
        w.app.handle_ui_action(UiAction::ToggleAgentPicker);
        let picker = &mut w.app.state.picker;
        picker.selected_index = picker
            .choices()
            .iter()
            .position(|choice| *choice == AgentPickerChoice::Preset(preset))
            .unwrap();
    };
    let chosen = AgentPreset::ALL[0];
    choose_preset(&mut w, chosen);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(
        matches!(w.command(), UiCommand::AddAgent { workspace_id, preset, .. }
            if workspace_id == id && preset == chosen)
    );
    let chosen = AgentPreset::ALL[1];
    choose_preset(&mut w, chosen);
    w.app.handle_ui_action(UiAction::PickerConfirm);
    assert!(
        matches!(w.command(), UiCommand::ReplaceAgentPreset { workspace_id, preset, old_pane_id, .. }
            if workspace_id == id && preset == chosen && old_pane_id == Some(agent))
    );
    w.app.state.worktree_discovery_supported = true;
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    assert!(
        matches!(w.command(), UiCommand::DiscoverWorktrees { session, repo_dir }
            if session == w.app.state.worktree_modal.session()
                && repo_dir == std::path::Path::new("/project"))
    );
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(w.app.state.worktree_modal.missing_branch());
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("feature!".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalBackspace);
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("topic".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace {repo_dir, branch, .. }
            if repo_dir == std::path::Path::new("/project") && branch == "topic")
    );
    assert!(w.app.state.worktree_modal.submitting);
    w.app.handle_ui_action(UiAction::WorktreeModalCancel);
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app.handle_ui_action(UiAction::CloseModalToggleCompose);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CloseWorkspace { id: closed, compose_down: true, .. } if closed == id)
    );
    w.app.handle_ui_action(UiAction::CloseModalCancel);
    assert!(w.app.state.close_modal.open);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCloseFinished(id));
    w.app.handle_ui_action(UiAction::CloseModalCancel);
    assert!(!w.app.state.close_modal.open);
}

#[test]
fn workspace_close_keyboard_starts_on_cancel_and_requires_explicit_confirmation() {
    use winit::keyboard::{Key, KeyCode, NamedKey};

    let mut w = Workbench::new();
    let mut ws = workspace("Project");
    ws.compose_teardown_available = Some(false);
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));

    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    assert!(!w.app.state.close_modal.open);
    assert!(w.commands.try_recv().is_err());

    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app
        .key_pressed(KeyCode::Tab.into(), &Key::Named(NamedKey::Tab), None, false);
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    assert!(matches!(w.command(), UiCommand::CloseWorkspace { id: closed, .. } if closed == id));
}

#[test]
fn dormant_workspaces_spawn_once_and_failure_forwarding_revalidates_agent_choices() {
    let mut w = Workbench::new();
    let mut dormant = workspace("Dormant");
    dormant.panes.clear();
    dormant.default_panes_pending = Some(true);
    let mut failed = workspace("Failed");
    let agent = failed.panes[0].id;
    let runner = failed.panes[2].id;
    failed.panes[2].has_failure_trace = true;
    failed.panes[2].last_exit_code = Some(1);
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        dormant.clone(),
        failed.clone(),
    ]));
    assert!(
        matches!(w.command(), UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == dormant.id)
    );
    w.app.ensure_active_workspace_panes();
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::WorkspacePanesEnsured {
        workspace_id: dormant.id,
        complete: true,
    });
    assert!(w.app.state.spawning_workspaces.is_empty());
    w.app.handle_ui_action(UiAction::OpenNextFailedRun);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    w.app.handle_ui_action(UiAction::ToggleZoom);
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    assert!(w.app.state.failure_recipients.is_some());
    assert!(
        w.idle(),
        "review must precede forwarding to the only eligible Agent"
    );
    w.app.handle_ui_action(UiAction::FailureRecipientConfirm);
    assert!(
        matches!(w.command(), UiCommand::ForwardRunnerFailureToAgent { runner_pane_id, agent_pane_id}
            if (runner_pane_id, agent_pane_id) == (runner, agent))
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
    let mut second = failed.panes[0].clone();
    second.id = PaneId::new();
    second.launch_preset = Some("claude".into());
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: second,
        select_tab: PaneSelection::Select,
    });
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    let choices = w.app.state.failure_recipients.take().unwrap();
    w.app.handle_ui_action(UiAction::SwitchWorkspacePrev);
    w.app.state.failure_recipients = Some(choices);
    w.app.handle_ui_action(UiAction::FailureRecipientConfirm);
    assert!(w.app.state.toast.as_ref().unwrap().0.contains("changed"));
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::SwitchWorkspaceNext);
    assert_eq!(w.app.state.active_workspace_id, Some(failed.id));
}

#[test]
fn settings_persist_bindings_restore_names_and_launch_saved_tests_in_an_isolated_profile() {
    use daedalus_ui::{
        assignments::{self, Assignment},
        settings::SettingsAction,
    };
    const CHILD: &str = "DAEDALUS_TEST_SETTINGS_CONTROLLER";
    if std::env::var_os(CHILD).is_none() {
        let profile = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "controller_tests::settings_persist_bindings_restore_names_and_launch_saved_tests_in_an_isolated_profile",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("DAEDALUS_CONFIG", profile.path().join("config.toml"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let mut w = Workbench::new();
    let ws = workspace("Settings");
    let id = ws.id;
    let runner = ws.panes[2].id;
    let entry = Assignment {
        id: "setup-runner".into(),
        name: "Regression suite".into(),
        role: PaneRole::Runner,
        argv: vec!["cargo".into(), "test".into()],
    };
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCreated(ws.clone()));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    assert!(w.app.state.settings.open);
    w.app
        .handle_settings_action(SettingsAction::Save(vec![entry.clone(), entry.clone()]));
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("unique")
    );
    w.app.handle_settings_action(SettingsAction::Launch(
        vec![entry.clone()],
        vec![entry.id.clone()],
    ));
    assert!(w.app.state.settings.open);
    let UiCommand::LaunchSettingsPresets(launch) = w.command() else {
        panic!("expected runner launch");
    };
    assert_eq!(launch.workspace_id, id);
    assert_eq!(launch.assignments, std::slice::from_ref(&entry));
    assert_eq!(launch.size, (FALLBACK_PANE_COLS, FALLBACK_PANE_ROWS));
    w.app.handle_daemon_event(UiEvent::AssignmentStarted {
        workspace_id: id,
        pane_id: runner,
        assignment: entry.clone(),
        navigation: launch.navigation,
    });
    w.app
        .workspace_presets_launched(id, launch.request_id, Ok(Vec::new()));
    assert!(w.app.state.settings.open);
    w.app.settings_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.settings.open);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    assert_eq!(assignments::load_bindings(id).unwrap()[&runner], entry.id);
    w.app.state.session_names.clear();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert_eq!(w.app.state.session_names[&runner], "Regression suite");
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { workspace_id, assignment, .. }
            if workspace_id == id && assignment == entry)
    );
    w.app.bridge = None;
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(w.app.state.toast.as_ref().unwrap().0.contains("Reconnect"));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app.handle_settings_action(SettingsAction::Launch(
        vec![entry.clone()],
        vec![entry.id.clone()],
    ));
    assert!(w.app.state.settings.open);
    assert_eq!(
        w.app.state.settings.focus,
        daedalus_ui::settings::Control::RetryPresetLaunch
    );
    assert!(
        w.app
            .state
            .settings
            .label(daedalus_ui::settings::Control::PresetLaunchFailure(0))
            .contains("Reconnect")
    );
    w.app.settings_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.settings.open);
    assignments::save(id, &[]).unwrap();
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(
        w.app
            .state
            .toast
            .as_ref()
            .unwrap()
            .0
            .contains("no longer configured")
    );
    assert!(!w.app.state.test_workspaces.contains(&id));
    let bad = daedalus_proto::default_config_file_path()
        .with_file_name("assignments")
        .join(format!("{id}.toml"));
    std::fs::write(bad, "[invalid").unwrap();
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    assert!(!w.app.state.settings.open);
    assert!(
        w.app
            .state
            .toast
            .as_ref()
            .unwrap()
            .0
            .contains("Invalid assignments")
    );
}

#[test]
fn workspace_toast_waits_for_a_dialog_to_close_and_then_expires() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    w.app.state.settings.begin(vec![]);
    w.app.state.show_toast("Background workspace notice", true);
    let received = w.app.state.toast.as_ref().unwrap().2;
    assert!(
        !w.app.has_top_banner(),
        "the workspace banner must stay behind the dialog"
    );
    w.app.expire_toast_if_due(received + TOAST_TTL);
    assert!(
        w.app.state.toast.is_some(),
        "an obscured toast must not expire unseen"
    );
    w.app.state.settings.open = false;
    let visible = received + TOAST_TTL;
    w.app.expire_toast_if_due(visible);
    assert!(w.app.has_top_banner());
    w.app.expire_toast_if_due(visible + TOAST_TTL);
    assert!(!w.app.has_top_banner());
}

#[test]
fn disconnected_state_clears_pending_commands_and_keeps_actionable_feedback_visible() {
    let mut w = Workbench::new();
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    assert!(w.app.state.settings.is_local_preferences());
    w.app
        .handle_settings_action(daedalus_ui::settings::SettingsAction::Cancel);
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    assert!(w.app.state.toast.as_ref().unwrap().1);
    w.app.handle_ui_action(UiAction::OpenNextFailedRun);
    assert!(w.app.state.toast.as_ref().unwrap().0.contains("No failed"));
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(w.app.state.toast.as_ref().unwrap().0.contains("No test"));
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    assert!(
        w.app
            .state
            .toast
            .as_ref()
            .unwrap()
            .0
            .contains("not available")
    );
    w.app.handle_daemon_event(UiEvent::Toast {
        message: "attention".into(),
        is_error: false,
    });
    assert!(w.app.has_top_banner());
    let shown = w.app.state.toast.as_ref().unwrap().2;
    w.app.expire_toast_if_due(shown);
    assert!(w.app.state.toast.is_some());
    w.app.expire_toast_if_due(shown + TOAST_TTL);
    assert!(!w.app.has_top_banner());
    let ws = workspace("Reconnecting");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert_eq!(
        w.app.state.close_workspace_feedback(),
        Some("Reconnect before closing this workspace")
    );
    assert!(w.app.state.toast.is_none());
    assert!(w.idle());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCloseFailed(vec![ws]));
    assert_eq!(w.app.state.active_workspace_id, Some(id));
}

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
            choice_picker_layout, close_modal_cancel_rect, close_workspace_modal_rect,
            worktree_button_rects, worktree_modal_rect,
        },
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
    w.app.state.zoomed = false;
    let layout = w.app.layout_for(metrics);
    let list = layout.sidebar_content.as_ref().unwrap();
    let second_rect = list.rows[list.visible.clone()]
        .iter()
        .zip(&list.rects)
        .find_map(|(row, rect)| matches!(row, SidebarRow::Workspace(1)).then_some(*rect))
        .unwrap();
    click(&mut w.app, second_rect);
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
    let old = w.app.state.failure_recipients.as_ref().unwrap().selected;
    w.app.key_pressed(
        KeyCode::ArrowDown.into(),
        &Key::Named(NamedKey::ArrowDown),
        None,
        false,
    );
    assert_ne!(
        old,
        w.app.state.failure_recipients.as_ref().unwrap().selected
    );
    w.app.key_pressed(
        KeyCode::ArrowUp.into(),
        &Key::Named(NamedKey::ArrowUp),
        None,
        false,
    );
    assert_eq!(
        old,
        w.app.state.failure_recipients.as_ref().unwrap().selected
    );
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
    assert!(w.app.state.failure_recipients.is_none());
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
    w.app.state.sidebar_override = Some(true);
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
    w.app.state.sidebar_override = Some(true);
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
    assert_eq!(w.app.state.sidebar_scroll, list.max_scroll);
    assert!(list.max_scroll > 0.);
    w.app.handle_left_mouse_up();
    w.app.move_pointer(gutter_x, top, Some(metrics));
    assert_eq!(w.app.state.sidebar_scroll, list.max_scroll);

    w.app.click_at(metrics);
    assert_eq!(w.app.state.sidebar_scroll, 0.);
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
    w.app.state.sidebar_override = Some(true);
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
    assert!(w.app.state.sidebar_scroll > 0.);
    assert!(w.idle());
    wheel(&mut w.app, 1.);
    assert_eq!(w.app.state.sidebar_scroll, 0.);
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
fn inspection_failures_leave_the_wizard_editable_and_a_closed_installer_is_rechecked() {
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    let save = || WorkspaceFormAction::Save {
        name: "Demo".into(),
        folder: PathBuf::from("/project"),
    };
    w.app.handle_workspace_form(save());
    let UiCommand::InspectSetup { session, .. } = w.command() else {
        panic!("expected inspection")
    };
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Err("missing folder".into()),
    });
    assert_eq!(
        w.app.state.workspace_form.error.as_deref(),
        Some("missing folder")
    );
    w.app.handle_workspace_form(save());
    let UiCommand::InspectSetup { session, .. } = w.command() else {
        panic!("expected retry")
    };
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    w.app.handle_setup_action(SetupAction::Check);
    let UiCommand::InspectSetup { session, .. } = w.command() else {
        panic!("expected tools")
    };
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Err("unavailable".into()),
    });
    assert_eq!(w.app.state.setup_review.feedback, "unavailable");
    assert!(!w.app.state.setup_review.busy);
    w.app
        .handle_setup_action(SetupAction::Install(vec!["npm".into()]));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected creation")
    };
    let mut ws = workspace("Demo");
    let id = ws.id;
    let installer = ws.panes[1].id;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    assert!(
        matches!(w.command(), UiCommand::InstallSetupTool { workspace_id, .. } if workspace_id == id)
    );
    w.app.handle_daemon_event(UiEvent::SetupInstallerFailed {
        workspace_id: id,
        message: "cannot start".into(),
    });
    assert_eq!(w.app.state.setup_review.feedback, "cannot start");
    w.app
        .handle_setup_action(SetupAction::Install(vec!["npm".into()]));
    assert!(
        matches!(w.command(), UiCommand::InstallSetupTool { workspace_id, .. } if workspace_id == id)
    );
    w.app.handle_daemon_event(UiEvent::SetupInstallerStarted {
        workspace_id: id,
        pane_id: installer,
    });
    w.app.handle_daemon_event(UiEvent::Disconnected);
    ws.panes.retain(|p| p.id != installer);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    assert!(!w.app.setup_installer_is_running());
    let UiCommand::InspectSetup { session, .. } = w.command() else {
        panic!("expected refresh after recovery")
    };
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert!(
        w.app
            .state
            .setup_review
            .feedback
            .contains("terminal closed")
    );
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(w.app.state.setup_review.open);
    assert!(
        w.app
            .state
            .setup_review
            .feedback
            .contains("Connection lost")
    );
    w.app.bridge = None;
    w.app.handle_setup_action(SetupAction::Check);
    assert!(!w.app.state.setup_review.busy);
    assert!(w.app.state.setup_review.feedback.contains("Reconnect"));
}

fn run_in_isolated_profile(test: &str, child: &str) -> bool {
    if std::env::var_os(child).is_some() {
        return true;
    }
    let profile = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(child, "1")
        .env("DAEDALUS_CONFIG", profile.path().join("config.toml"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A renamed test matches nothing and still exits 0.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 passed"),
        "the isolated run did not execute {test}: {stdout}"
    );
    false
}

fn runner_entry(name: &str) -> daedalus_ui::assignments::Assignment {
    daedalus_ui::assignments::Assignment {
        id: "setup-runner".into(),
        name: name.into(),
        role: PaneRole::Runner,
        argv: vec!["cargo".into(), "test".into()],
    }
}

fn daemon_capabilities(w: &mut Workbench, project_setups: bool) {
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: None,
        project_setups,
        recent_projects: true,
        agent_board: false,
    });
}

#[test]
fn daemon_backed_settings_save_sends_the_setup_and_follows_changes_from_the_daemon() {
    use daedalus_ui::settings::SettingsAction;
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Daemon");
    let (id, root) = (ws.id, ws.root_dir.clone());
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let entry = runner_entry("Suite");
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app
        .handle_settings_action(SettingsAction::Save(vec![entry.clone(), entry.clone()]));
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("unique")
    );
    assert!(w.idle());
    w.app
        .handle_settings_action(SettingsAction::Save(vec![entry.clone()]));
    assert!(w.app.state.settings.open);
    let UiCommand::SaveWorkspaceSettings {
        workspace_id,
        assignments,
        request_id,
        ..
    } = w.command()
    else {
        panic!("expected settings save");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(assignments, vec![entry]);
    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id,
        result: Ok(()),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(
        w.app.state.settings.preset_launch_feedback(),
        Some(("Shared settings saved.", false))
    );
    assert!(w.idle());
    w.app.settings_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.settings.open);
    let renamed = runner_entry("Renamed");
    w.app.handle_daemon_event(UiEvent::ProjectSetupChanged {
        root_dir: root,
        assignments: vec![renamed.clone()],
    });
    assert!(w.app.state.test_workspaces.contains(&id));
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment == renamed)
    );
}

#[test]
fn old_daemon_keeps_setups_in_local_files_and_sends_nothing() {
    use daedalus_ui::settings::SettingsAction;
    const CHILD: &str = "DAEDALUS_TEST_OLD_DAEMON_SETUP";
    if !run_in_isolated_profile(
        "controller_tests::old_daemon_keeps_setups_in_local_files_and_sends_nothing",
        CHILD,
    ) {
        return;
    }
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, false);
    let ws = workspace("Old");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    let entry = runner_entry("Suite");
    w.app
        .handle_settings_action(SettingsAction::Save(vec![entry.clone()]));
    assert!(w.idle());
    assert_eq!(
        daedalus_ui::assignments::load(id).unwrap(),
        std::slice::from_ref(&entry)
    );
    assert!(w.app.state.settings.open);
    let mut renamed = entry;
    renamed.name = "Next saved edit".into();
    w.app
        .handle_settings_action(SettingsAction::Save(vec![renamed.clone()]));
    assert_eq!(daedalus_ui::assignments::load(id).unwrap(), [renamed]);
    assert!(w.app.state.settings.open);
    assert!(w.idle());
}

#[test]
fn local_setups_are_sent_to_the_daemon_once_and_the_files_stay() {
    const CHILD: &str = "DAEDALUS_TEST_SETUP_MIGRATION";
    if !run_in_isolated_profile(
        "controller_tests::local_setups_are_sent_to_the_daemon_once_and_the_files_stay",
        CHILD,
    ) {
        return;
    }
    let mut w = Workbench::new();
    let ws = workspace("Migrate");
    let entry = runner_entry("Local");
    daedalus_ui::assignments::save(ws.id, std::slice::from_ref(&entry)).unwrap();
    daemon_capabilities(&mut w, true);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert!(
        matches!(w.command(), UiCommand::SaveProjectSetup { workspace_id, assignments, .. }
            if workspace_id == ws.id && assignments == vec![entry.clone()])
    );
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert!(w.idle());
    assert_eq!(daedalus_ui::assignments::load(ws.id).unwrap(), vec![entry]);
}

#[test]
fn opening_settings_retries_migration_and_ignores_late_rejections() {
    const CHILD: &str = "DAEDALUS_TEST_SETUP_MIGRATION_RETRY";
    if !run_in_isolated_profile(
        "controller_tests::opening_settings_retries_migration_and_ignores_late_rejections",
        CHILD,
    ) {
        return;
    }
    let mut w = Workbench::new();
    let ws = workspace("Retry");
    let id = ws.id;
    let entry = runner_entry("Local");
    daedalus_ui::assignments::save(id, std::slice::from_ref(&entry)).unwrap();
    daemon_capabilities(&mut w, true);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let UiCommand::SaveProjectSetup {
        request_id: first, ..
    } = w.command()
    else {
        panic!("expected initial migration");
    };
    let failed = |request_id| UiEvent::ProjectSetupMigrationFinished {
        workspace_id: id,
        request_id,
        result: Err("disk full".into()),
    };
    w.app.handle_daemon_event(failed(first));
    let toast = w.app.state.toast.as_ref().unwrap();
    assert!(toast.0.contains("disk full") && toast.1);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    let UiCommand::SaveProjectSetup {
        request_id: retry,
        assignments,
        ..
    } = w.command()
    else {
        panic!("expected settings to retry migration");
    };
    assert_ne!(first, retry);
    assert_eq!(assignments, vec![entry.clone()]);
    w.app.handle_daemon_event(failed(first));
    assert_eq!(w.app.project_setups.load(id).unwrap(), vec![entry.clone()]);
    w.app
        .handle_daemon_event(UiEvent::ProjectSetupMigrationFinished {
            workspace_id: id,
            request_id: retry,
            result: Ok(()),
        });
    w.app.handle_daemon_event(failed(retry));
    assert_eq!(w.app.project_setups.load(id).unwrap(), vec![entry]);
}

#[test]
fn rejected_or_unsent_setup_saves_fall_back_to_the_confirmed_setup() {
    use daedalus_ui::settings::SettingsAction;
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let mut ws = workspace("Fallback");
    let confirmed = runner_entry("Confirmed");
    ws.setup = Some(vec![confirmed.clone()]);
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let denied = runner_entry("Denied");
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app
        .handle_settings_action(SettingsAction::Save(vec![denied.clone()]));
    let UiCommand::SaveWorkspaceSettings { request_id, .. } = w.command() else {
        panic!("expected settings save");
    };
    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id,
        result: Err("disk full".into()),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.error.as_deref(), Some("disk full"));
    assert_eq!(
        w.app.project_setups.load(id).unwrap(),
        vec![confirmed.clone()]
    );
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app.bridge = None;
    w.app
        .handle_settings_action(SettingsAction::Save(vec![denied]));
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Reconnect")
    );
    assert_eq!(w.app.project_setups.load(id).unwrap(), vec![confirmed]);
}
#[test]
fn pane_setup_conflict_keeps_the_open_settings_draft_and_original_baseline() {
    use daedalus_ui::settings::{Control, SettingsAction};

    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let original = runner_entry("Original runner");
    let mut ws = workspace("Concurrent settings");
    let id = ws.id;
    let root = ws.root_dir.clone();
    ws.setup = Some(vec![original.clone()]);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    w.app.state.settings.set_value(Control::Name, "My draft");

    let latest = runner_entry("Other client's runner");
    w.app.handle_daemon_event(UiEvent::ProjectSetupChanged {
        root_dir: root,
        assignments: vec![latest.clone()],
    });
    let submit = runner_entry("My draft");
    w.app
        .handle_settings_action(SettingsAction::Save(vec![submit.clone()]));
    let UiCommand::SaveWorkspaceSettings {
        request_id,
        expected,
        assignments,
        ..
    } = w.command()
    else {
        panic!("expected a conditional save");
    };
    assert_eq!(expected.assignments, Some(vec![original.clone()]));
    assert_eq!(assignments, vec![submit.clone()]);

    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id,
        result: Err("Pane setup changed on another client.".into()),
    });
    assert!(w.app.state.settings.open);
    assert!(!w.app.state.settings.is_saving());
    assert_eq!(w.app.state.settings.value(Control::Name), Some("My draft"));
    assert_eq!(w.app.project_setups.load(id).unwrap(), vec![latest]);

    w.app
        .handle_settings_action(SettingsAction::Save(vec![submit]));
    assert!(matches!(
        w.command(),
        UiCommand::SaveWorkspaceSettings { expected, .. }
            if expected.assignments == Some(vec![original])
    ));
}

#[test]
fn save_and_launch_waits_for_confirmation_and_preserves_failed_drafts() {
    use daedalus_ui::settings::{Control, SettingsAction};
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Retry");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    let entry = runner_entry("Retry me");
    w.app.state.settings.begin(vec![entry.clone()]);

    let launch = w.app.state.settings.activate(Control::Launch);
    w.app.handle_settings_action(launch);
    let UiCommand::SaveWorkspaceSettings { request_id, .. } = w.command() else {
        panic!("expected settings save");
    };
    assert!(w.app.state.settings.open);
    assert!(w.app.state.settings.is_saving());
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: WorkspaceId::new(),
        request_id,
        result: Ok(()),
    });
    assert!(w.app.state.settings.is_saving());
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id,
        result: Err("disk full".into()),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.error.as_deref(), Some("disk full"));
    assert_eq!(w.app.state.settings.value(Control::Name), Some("Retry me"));
    assert!(w.idle());

    let launch = w.app.state.settings.activate(Control::Launch);
    w.app.handle_settings_action(launch);
    let UiCommand::SaveWorkspaceSettings {
        request_id: retry_id,
        assignments,
        ..
    } = w.command()
    else {
        panic!("expected settings retry");
    };
    assert_ne!(request_id, retry_id);
    assert_eq!(assignments, vec![entry.clone()]);
    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id,
        result: Ok(()),
    });
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::WorkspaceSettingsSaved {
        workspace_id: id,
        request_id: retry_id,
        result: Ok(()),
    });
    assert!(w.app.state.settings.open);
    let UiCommand::LaunchSettingsPresets(launch) = w.command() else {
        panic!("expected the saved Runner to launch");
    };
    assert_eq!(launch.workspace_id, id);
    assert_eq!(launch.assignments, [entry]);
    assert!(w.app.state.settings.is_saving());
    w.app
        .workspace_presets_launched(id, launch.request_id, Ok(Vec::new()));
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.focus, Control::SelectAssignment(0));
    w.app.settings_key(&Key::Named(NamedKey::Enter));
    assert!(w.idle());
    assert!(w.app.state.settings.open);
    let mut renamed = launch.assignments[0].clone();
    renamed.name = "Next edit".into();
    w.app
        .handle_settings_action(SettingsAction::Save(vec![renamed.clone()]));
    assert!(
        matches!(w.command(), UiCommand::SaveWorkspaceSettings { assignments, expected, .. }
        if assignments == [renamed] && expected.assignments == Some(launch.assignments))
    );
}

fn recent_project(name: &str, root: &str, has_setup: bool) -> daedalus_proto::RecentProject {
    daedalus_proto::RecentProject {
        name: name.into(),
        root_dir: root.into(),
        last_used: 1,
        has_setup,
    }
}

fn form_folder(w: &Workbench) -> String {
    w.app
        .state
        .workspace_form
        .value(daedalus_ui::workspace_form::Control::Folder)
        .unwrap()
        .to_owned()
}

#[test]
fn startup_without_dir_never_uses_working_directory() {
    // The workbench config carries a folder, as a stale working directory would.
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    assert!(w.app.state.workspace_form.open);
    assert_eq!(form_folder(&w), "");
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert_eq!(form_folder(&w), "/home/dev");
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));

    let mut w = Workbench::new();
    w.app.config.bootstrap_explicit_dir = true;
    w.app.config.initial_dir = "/p".into();
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert_eq!(form_folder(&w), "/p");
}

#[test]
fn recent_refresh_preserves_the_workspace_draft_and_ignores_a_stale_dialog_reply() {
    use daedalus_ui::workspace_form::Control;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    let mut w = Workbench::new();
    let cached = recent_project("Cached project", "/cached", false);
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![cached.clone()]));
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let earlier = w.app.state.workspace_form.session();
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session }) if session == earlier)
    );
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let session = w.app.state.workspace_form.session();
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session: queued }) if queued == session)
    );
    w.app
        .state
        .workspace_form
        .set_value(Control::Folder, "/draft");
    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session: earlier,
        result: Ok(vec![recent_project("Stale project", "/stale", false)]),
    });
    assert_eq!(
        w.app.state.workspace_form.recent_message(),
        Some("Loading recent projects…")
    );
    assert_eq!(
        w.app.state.workspace_form.recent(),
        std::slice::from_ref(&cached)
    );

    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session,
        result: Err("Fixture unavailable".into()),
    });
    let form = &mut w.app.state.workspace_form;
    assert_eq!(
        form.recent_message(),
        Some("Could not load recent projects.")
    );
    assert!(form.error.is_none());
    assert_eq!(form.recent(), std::slice::from_ref(&cached));
    form.set_focus(Control::RetryRecent);
    let retry = form.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
    w.app.handle_workspace_form(retry);
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session: queued }) if queued == session)
    );
    assert_eq!(w.app.state.workspace_form.focus, Control::Folder);
    assert_eq!(form_folder(&w), "/draft");
    assert_eq!(
        w.app.state.workspace_form.recent(),
        std::slice::from_ref(&cached)
    );

    let fresh = recent_project("Fresh project", "/fresh", false);
    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session,
        result: Ok(vec![fresh.clone()]),
    });
    assert_eq!(w.app.state.workspace_form.recent_message(), None);
    assert_eq!(w.app.state.workspace_form.recent(), &[fresh]);
    assert_eq!(form_folder(&w), "/draft");
}

#[test]
fn workspace_recent_projects_scroll_with_wheel_and_thumb() {
    use daedalus_ui::workspace_form::Control;

    let mut w = Workbench::new();
    let form = &mut w.app.state.workspace_form;
    form.begin(std::path::Path::new("/projects"));
    form.set_recent(
        (0..8)
            .map(|i| daedalus_proto::RecentProject {
                name: format!("Project {i}"),
                root_dir: format!("/projects/{i}").into(),
                last_used: 100 - i,
                has_setup: false,
            })
            .collect(),
    );
    let metrics = ViewportMetrics {
        size: (800, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let modal = form.modal_rect(800., 600., 1.);
    let visible = |app: &DaedalusApp, index| {
        app.state
            .workspace_form
            .controls(modal)
            .into_iter()
            .any(|(control, _)| control == Control::Recent(index))
    };
    let viewport = form.recent_viewport(modal).unwrap();
    w.app.pointer.position = (viewport.x + 10., viewport.y + 10.);
    w.app
        .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
    assert!(!visible(&w.app, 0));
    assert!(visible(&w.app, 5));
    let (track, thumb) = w.app.state.workspace_form.recent_scrollbar(modal).unwrap();
    let x = track.x - 2.;
    w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
    w.app.click_at(metrics);
    w.app.move_pointer(x, track.bottom(), Some(metrics));
    assert!(visible(&w.app, 7));
    w.app.pointer.end_drag();
    w.app.pointer.position = (x, track.y + 1.);
    w.app.click_at(metrics);
    assert!(visible(&w.app, 0));
    assert_eq!(w.app.state.workspace_form.focus, Control::Folder);
}

#[test]
fn worktree_checkouts_scroll_and_open_the_clicked_path() {
    let mut w = Workbench::new();
    w.app.state.worktree_discovery_supported = true;
    w.app.state.worktree_modal.open();
    let session = w.app.state.worktree_modal.session();
    w.app.handle_daemon_event(UiEvent::WorktreesDiscovered {
        session,
        result: Ok((0..7)
            .map(|index| daedalus_proto::GitWorktreeInfo {
                path: format!("/project/checkouts/{index}").into(),
                branch: Some(format!("topic-{index}")),
                head: "revision".into(),
                is_primary: index == 0,
                is_detached: false,
            })
            .collect()),
    });
    let metrics = ViewportMetrics {
        size: (816, 493).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let list = w.app.worktree_list_layout(metrics);
    assert_eq!(list.visible, 0..4);
    w.app.pointer.position = (list.viewport.x + 3., list.viewport.y + 3.);
    w.app
        .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
    let list = w.app.worktree_list_layout(metrics);
    assert_eq!(list.visible, 1..5);
    let (track, thumb) = list.scrollbar.unwrap();
    w.app.pointer.position = (track.x + 1., thumb.y + thumb.height / 2.);
    w.app.click_at(metrics);
    w.app
        .move_pointer(track.x + 1., track.bottom(), Some(metrics));
    w.app.pointer.end_drag();
    let list = w.app.worktree_list_layout(metrics);
    assert_eq!(list.visible, 3..7);
    let row = list.row(6);
    w.app.pointer.position = (row.x + 3., row.y + 3.);
    w.app.click_at(metrics);
    assert!(
        matches!(w.command(), UiCommand::CreateWorkspace { root_dir, .. }
        if root_dir == std::path::Path::new("/project/checkouts/6"))
    );
}

#[test]
fn worktree_tab_reaches_the_checkout_list_and_reverse_tab_reaches_cancel() {
    use winit::keyboard::ModifiersState;

    let mut w = Workbench::new();
    w.app.state.worktree_discovery_supported = true;
    let modal = &mut w.app.state.worktree_modal;
    modal.open();
    modal.repository = Some("/project".into());
    modal.worktrees = (1..=2)
        .map(|index| daedalus_proto::GitWorktreeInfo {
            path: format!("/project/checkouts/{index}").into(),
            branch: Some(format!("topic-{index}")),
            head: "revision".into(),
            is_primary: false,
            is_detached: false,
        })
        .collect();
    let press = |w: &mut Workbench, key, mods| {
        w.app.handle_ui_action(daedalus_ui::input::translate_key(
            &Key::Named(key),
            None,
            mods,
            false,
            true,
            false,
            false,
            false,
        ));
    };
    press(&mut w, NamedKey::Tab, ModifiersState::empty());
    press(&mut w, NamedKey::Tab, ModifiersState::empty());
    press(&mut w, NamedKey::ArrowDown, ModifiersState::empty());
    press(&mut w, NamedKey::Enter, ModifiersState::empty());
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::CreateWorkspace { root_dir, .. })
        if root_dir == std::path::Path::new("/project/checkouts/2"))
    );

    w.app.state.worktree_modal.open();
    press(&mut w, NamedKey::Tab, ModifiersState::SHIFT);
    press(&mut w, NamedKey::Enter, ModifiersState::empty());
    assert!(!w.app.state.worktree_modal.open);
}

#[test]
fn worktree_submission_waits_for_the_daemon_and_preserves_the_branch() {
    let mut w = Workbench::new();
    let modal = &mut w.app.state.worktree_modal;
    modal.open();
    let session = modal.session();
    modal.repository = Some("/project".into());
    modal.branch_input = "feature/health".into();
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace { session: queued, branch, .. }
        if queued == session && branch == "feature/health")
    );
    assert!(w.app.state.worktree_modal.open);
    assert!(!w.app.state.can_create_worktree());
    assert_eq!(
        w.app.state.worktree_modal.submission_status(),
        Some(("Creating worktree…", false))
    );
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(w.commands.try_recv().is_err());
    w.app.handle_daemon_event(UiEvent::WorktreeSubmission {
        session,
        result: Err("Branch already exists.".into()),
    });
    assert!(w.app.state.worktree_modal.open);
    assert_eq!(w.app.state.worktree_modal.branch_input, "feature/health");
    assert_eq!(
        w.app.state.worktree_modal.submission_status(),
        Some(("Branch already exists.", true))
    );
    w.app.handle_ui_action(UiAction::WorktreeSelectBranch(
        daedalus_proto::actions_v2::BranchIntent::Existing,
    ));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace { session: queued, branch, intent, .. }
        if queued == session && branch == "feature/health" && intent == Some(daedalus_proto::actions_v2::BranchIntent::Existing))
    );
    let mut created = workspace("Health checkout");
    created.root_dir = "/repo/feature-health".into();
    let id = created.id;
    w.app.handle_daemon_event(UiEvent::WorktreeSubmission {
        session,
        result: Ok(created),
    });
    assert!(!w.app.state.worktree_modal.open);
    assert_eq!(w.app.state.active_workspace_id, Some(id));
    assert!(
        matches!(&w.app.state.toast, Some((message, false, _)) if message == "Worktree opened · /repo/feature-health")
    );
}

#[test]
fn worktree_fallback_uses_folder_suggestion() {
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("topic".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::CreateWorktreeWorkspace { repo_dir, branch, intent, .. }
            if repo_dir == std::path::Path::new("/home/dev")
                && branch == "topic"
                && intent.is_none()
    ));
    w.app.handle_ui_action(UiAction::WorktreeModalCancel);
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    assert_eq!(
        w.app.state.worktree_modal.repository_context().as_deref(),
        Some("/home/dev")
    );
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("main".into()));
    w.app.handle_ui_action(UiAction::WorktreeCycleFocus(false));
    w.app.handle_ui_action(UiAction::WorktreeMoveBranch(1));
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("a".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::CreateWorktreeWorkspace { branch, intent, .. }
            if branch == "main" && intent == Some(daedalus_proto::actions_v2::BranchIntent::Existing)
    ));
}

fn stored_setup() -> Vec<daedalus_ui::assignments::Assignment> {
    use daedalus_ui::assignments::Assignment;
    let entry = |id: &str, role| Assignment {
        id: id.into(),
        name: id.into(),
        role,
        argv: vec![id.into()],
    };
    vec![
        entry("agent", PaneRole::Agent),
        entry("tests", PaneRole::Runner),
        entry("server", PaneRole::Service),
        entry("reviewer", PaneRole::Agent),
    ]
}

/// A freshly started UI: it never saw `/project` open, and the daemon lists it as recent.
fn start_screen_with_recent(w: &mut Workbench, has_setup: bool) {
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: None,
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![
            recent_project("Project", "/project", has_setup),
            recent_project("Other", "/other", false),
        ]));
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));
    assert_eq!(w.app.state.workspace_form.recent().len(), 2);
}

/// Reopens the first recent project and answers with the workspace the daemon created.
fn reopen_first(
    w: &mut Workbench,
    setup: Option<Vec<daedalus_ui::assignments::Assignment>>,
) -> WorkspaceInfo {
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace {
        session,
        name,
        root_dir,
    } = w.command()
    else {
        panic!("expected workspace creation")
    };
    assert_eq!(
        (name.as_str(), root_dir.as_path()),
        ("Project", std::path::Path::new("/project"))
    );
    assert!(w.app.state.workspace_form.submitting());
    assert!(!w.app.state.setup_review.open);
    let mut ws = workspace("Project");
    ws.setup = setup;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    ws
}

#[test]
fn reopen_with_setup_creates_and_launches_agents_only() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    // The setup only arrives on the workspace the daemon creates.
    let ws = reopen_first(&mut w, Some(stored_setup()));
    assert!(!w.app.state.workspace_form.open);
    let UiCommand::LaunchStoredSetup { workspace_id, .. } = w.command() else {
        panic!("expected a launch without saving setup")
    };
    assert_eq!(workspace_id, ws.id);
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    assert_eq!(w.app.state.active_workspace_id, Some(ws.id));
    assert!(!w.app.state.setup_review.open);
}

#[test]
fn dismissed_recent_reopen_registers_the_workspace_without_launching_or_selecting_it() {
    for setup in [Some(stored_setup()), None] {
        use daedalus_ui::workspace_form::Control;
        let mut w = Workbench::new();
        start_screen_with_recent(&mut w, true);
        let current = workspace("Current");
        let current_id = current.id;
        w.app
            .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![current]));
        w.commands.try_iter().for_each(drop);
        w.app.state.workspace_form.set_focus(Control::Recent(0));
        w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
        let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
            panic!("expected workspace creation");
        };
        w.app.workspace_form_key(&Key::Named(NamedKey::Escape));
        w.app.open_workspace_settings();
        assert!(w.app.state.settings.open);
        w.commands.try_iter().for_each(drop);

        let mut created = workspace("Project");
        let new_id = created.id;
        created.setup = setup;
        w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
            session,
            workspace: created,
        });
        assert!(
            w.app
                .state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == new_id)
        );
        assert_eq!(w.app.state.active_workspace_id, Some(current_id));
        assert!(w.app.state.settings.open);
        assert!(w.idle());
    }
}

#[test]
fn recent_setup_reply_preserves_navigation_after_a_current_reopen() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let reopened = reopen_first(&mut w, Some(stored_setup()));
    let UiCommand::LaunchStoredSetup { workspace_id, .. } = w.command() else {
        panic!("expected reviewed launch");
    };
    assert_eq!(workspace_id, reopened.id);
    let other = workspace("Other");
    let other_id = other.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![reopened, other]));
    w.app.activate_workspace(other_id);
    w.app.open_workspace_settings();
    assert!(w.app.state.settings.open);
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert!(w.app.state.settings.open);
}

#[test]
fn reopen_whose_created_workspace_has_no_setup_reviews_that_workspace() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_first(&mut w, None);
    let UiCommand::InspectSetup {
        session, root_dir, ..
    } = w.command()
    else {
        panic!("expected the environment review")
    };
    assert_eq!(root_dir, std::path::Path::new("/project"));
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert!(w.app.state.setup_review.open);
    assert!(!w.app.state.workspace_form.open);
    assert_eq!(w.app.state.setup_review.name, "Project");
    // Opening the review applies to the workspace that already exists.
    w.app.handle_setup_action(SetupAction::Open);
    assert!(matches!(
        w.command(),
        UiCommand::ApplySetup { workspace_id, .. } if workspace_id == ws.id
    ));
}

#[test]
fn reopen_without_setup_opens_review() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, false);
    let projects = w.app.state.workspace_form.recent().to_vec();
    for project in projects {
        w.app
            .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
        let UiCommand::InspectSetup {
            session, root_dir, ..
        } = w.command()
        else {
            panic!("expected the environment review for {}", project.name)
        };
        assert_eq!(root_dir, project.root_dir);
        w.app.handle_daemon_event(UiEvent::SetupInspected {
            session,
            result: Ok(inspection()),
        });
        assert!(w.app.state.setup_review.open);
        assert_eq!(w.app.state.setup_review.name, project.name);
        w.app.handle_setup_action(SetupAction::Cancel);
        w.app.handle_ui_action(UiAction::NewWorkspace);
        assert!(matches!(
            w.commands.try_recv(),
            Ok(UiCommand::RefreshRecentProjects { .. })
        ));
    }
}

#[test]
fn reopen_failures_are_reported_where_the_user_is() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let project = w.app.state.workspace_form.recent()[0].clone();
    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceFailed {
        session,
        message: "occupied".into(),
    });
    let form = &w.app.state.workspace_form;
    assert!(form.open && !form.submitting());
    assert_eq!(form.error.as_deref(), Some("occupied"));
    assert!(form.enabled(Control::Recent(0)));

    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    let mut ws = workspace("Project");
    ws.setup = Some(stored_setup());
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    assert!(matches!(w.command(), UiCommand::LaunchStoredSetup { .. }));
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id: ws.id,
        error: Some("agent missing".into()),
    });
    assert!(!w.app.state.setup_review.open);
    assert!(matches!(&w.app.state.toast, Some((message, true, _)) if message == "agent missing"));

    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.bridge = None;
    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project));
    assert_eq!(
        w.app.state.workspace_form.error.as_deref(),
        Some("Reconnect to open this project.")
    );
}

/// Reopens the first recent project, dismisses the form and opens it again before the
/// daemon answers, then answers with the created workspace.
fn reopen_dismissed_then_form_reopened(
    w: &mut Workbench,
    setup: Option<Vec<daedalus_ui::assignments::Assignment>>,
) -> WorkspaceInfo {
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert!(w.app.state.workspace_form.open);
    w.app
        .state
        .workspace_form
        .set_value(Control::Folder, "/newer");
    let mut ws = workspace("Project");
    ws.setup = setup;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    ws
}

#[test]
fn dismissed_reopen_with_setup_leaves_the_newer_form_and_skips_launch() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_dismissed_then_form_reopened(&mut w, Some(stored_setup()));
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == ws.id)
    );
    assert!(w.app.state.workspace_form.open);
    assert_eq!(
        w.app.state.workspace_form.value(Control::Folder),
        Some("/newer")
    );
    assert!(w.idle());
}

#[test]
fn dismissed_reopen_without_setup_does_not_reuse_the_newer_form() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_dismissed_then_form_reopened(&mut w, None);
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == ws.id)
    );
    assert!(w.app.state.workspace_form.open);
    assert!(!w.app.state.workspace_form.submitting());
    assert_eq!(
        w.app.state.workspace_form.value(Control::Folder),
        Some("/newer")
    );
    assert!(!w.app.state.setup_review.open);
    assert!(w.idle());
}

#[test]
fn dismissed_reopen_failure_is_still_reported() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceFailed {
        session,
        message: "occupied".into(),
    });
    assert!(matches!(&w.app.state.toast, Some((message, true, _)) if message == "occupied"));
}

#[test]
fn reopened_project_is_not_offered_again_while_the_refresh_is_pending() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    reopen_first(&mut w, Some(stored_setup()));
    // Opening the form again keeps the old list until the daemon answers.
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let listed: Vec<_> = w
        .app
        .state
        .workspace_form
        .recent()
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    assert_eq!(listed, ["Other"]);
    // A late answer that still lists the open project cannot bring it back.
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![
            recent_project("Project", "/project", true),
            recent_project("Other", "/other", false),
        ]));
    assert_eq!(w.app.state.workspace_form.recent().len(), 1);
}

#[test]
fn recent_list_is_cleared_when_the_daemon_has_no_recent_projects() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    assert_eq!(w.app.state.workspace_form.recent().len(), 2);
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: None,
        project_setups: false,
        recent_projects: false,
        agent_board: false,
    });
    assert!(w.app.state.workspace_form.recent().is_empty());
}

#[test]
fn draggable_gutters_resize_terminal_cells_without_changing_focus() {
    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![workspace("pairing")]));
    w.app.state.zoomed = false;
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
fn capped_terminal_history_navigation_uses_the_returned_page_offsets() {
    use daedalus_proto::HistoryPageBounds;

    let mut w = Workbench::new();
    let mut ws = workspace("Capped history");
    let pane = ws.panes[0].id;
    ws.panes[0].rows = 8;
    w.app.state.set_workspaces(vec![ws]);

    let request = |w: &Workbench, expected| {
        let UiCommand::RequestScrollback {
            pane_id,
            generation,
            offset_from_bottom,
            count,
            ..
        } = w.command()
        else {
            panic!("expected terminal history request");
        };
        assert_eq!((pane_id, offset_from_bottom, count), (pane, expected, 8));
        generation
    };
    let receive = |w: &mut Workbench, generation, offset, older, newer| {
        w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
            pane_id: pane,
            generation,
            total_scrollback: 50,
            page: Some(HistoryPageBounds {
                offset_from_bottom: offset,
                oldest_offset: 56,
                older_offset: older,
                newer_offset: newer,
            }),
            rows: vec![daedalus_proto::GridRow {
                abs_row: (56 - offset) as u64,
                row_index: 0,
                cells: Vec::new(),
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
            }],
        });
    };

    w.app.scroll_pane(pane, 100, Some(8));
    let oldest = request(&w, 100);
    receive(&mut w, oldest, 56, 56, 53);
    assert_eq!(w.app.state.panes[&pane].scroll_offset, 56);
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    assert!(
        w.idle(),
        "the oldest page does not send another offset request"
    );
    w.app.scroll_pane(pane, 1, Some(8));
    assert!(w.idle(), "the oldest page also stops wheel scrolling");

    w.app.scroll_pane(pane, -1, Some(8));
    let line = request(&w, 55);
    receive(&mut w, line, 55, 56, 52);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    let newer = request(&w, 52);
    receive(&mut w, line, 55, 56, 52);
    assert_eq!(w.app.state.panes[&pane].requested_scroll_offset, 52);
    receive(&mut w, newer, 52, 55, 49);
    assert_eq!(w.app.state.panes[&pane].scroll_offset, 52);

    w.app.handle_ui_action(UiAction::ScrollPageUp);
    let older = request(&w, 55);
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    receive(&mut w, older, 55, 56, 52);
    assert!(w.app.state.panes[&pane].follows_live());
}

#[test]
fn tall_terminal_find_and_scrolling_share_the_bounded_history_page() {
    use daedalus_proto::{GridRow, GridSnapshot, SearchMatch};

    let mut w = Workbench::new();
    let mut ws = workspace("Tall terminal history");
    let pane = ws.panes[0].id;
    ws.panes[0].cols = 120;
    ws.panes[0].rows = 400;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index: u16, abs_row: u64| GridRow {
        row_index: index,
        abs_row,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: vec![],
    };
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        pane_id: pane,
        seq: 1,
        cols: 120,
        rows: 400,
        cursor: Default::default(),
        rows_data: (0..400).map(|i| row(i, 100 + u64::from(i))).collect(),
        scrollback_len: 100,
        history_generation: 0,
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
    }));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("needle".into()));
    let UiCommand::SearchPane { generation, .. } = w.command() else {
        panic!("expected search");
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: vec![SearchMatch {
            continuations: Vec::new(),
            abs_row: 0,
            start_col: 0,
            end_col: 6,
        }],
    });
    let load_history = |w: &mut Workbench, requested, applied, first| {
        let UiCommand::RequestScrollback {
            pane_id,
            generation,
            offset_from_bottom,
            count,
            ..
        } = w.command()
        else {
            panic!("expected a bounded history request");
        };
        assert_eq!((pane_id, offset_from_bottom, count), (pane, requested, 256));
        w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
            pane_id,
            generation,
            total_scrollback: 100,
            page: None,
            rows: (0..256).map(|i| row(i, first + u64::from(i))).collect(),
        });
        let view = &w.app.state.panes[&pane];
        assert_eq!(
            (view.scroll_offset, view.visible_rows()[0].abs_row),
            (applied, first)
        );
    };
    load_history(&mut w, 244, 244, 0);
    w.app.scroll_pane(pane, -1, Some(400));
    load_history(&mut w, 243, 243, 1);
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    load_history(&mut w, 498, 244, 0);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    let view = &w.app.state.panes[&pane];
    assert_eq!(
        (view.scroll_offset, view.visible_rows()[0].abs_row),
        (0, 100)
    );

    w.app
        .state
        .panes
        .get_mut(&pane)
        .unwrap()
        .set_rendered_rows(40);
    w.app
        .handle_ui_action(UiAction::SearchSetQuery("another needle".into()));
    let UiCommand::SearchPane { generation, .. } = w.command() else {
        panic!("expected search for offscreen live content");
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: vec![SearchMatch {
            continuations: Vec::new(),
            abs_row: 300,
            start_col: 0,
            end_col: 6,
        }],
    });
    let view = &w.app.state.panes[&pane];
    assert!(!view.follows_live());
    assert_eq!(view.visible_rows().len(), 40);
    assert_eq!(view.visible_rows()[20].abs_row, 300);
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    let view = &w.app.state.panes[&pane];
    assert!(view.follows_live());
    assert_eq!(view.visible_rows()[0].abs_row, 100);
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
    assert!(w.app.state.image_preview.is_none());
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
    assert!(w.app.state.toast.is_none());
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::CloseTerminal);
    assert!(w.app.state.terminal_close_modal.target.is_none());
    assert!(w.app.state.image_preview.is_none());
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
fn image_preview_accepts_one_soft_wrapped_path_and_rejects_a_hard_break() {
    use daedalus_proto::{Cell, GridRow};

    let mut w = Workbench::new();
    let ws = workspace("Wrapped preview");
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index, wraps, text: &str| GridRow {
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

#[test]
fn cargo_bar_runs_on_the_selected_workspace_without_taking_agent_focus() {
    use daedalus_ui::assignments::CargoPreset;

    let mut w = Workbench::new();
    let mut ws = workspace("Rust project");
    let id = ws.id;
    let agent = ws.panes[0].id;

    let viewport = |height| ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1000, height),
        scale_factor: 1.,
        cell: (8., 19.),
    };
    w.app.state.set_workspaces(vec![ws.clone()]);
    assert!(w.app.layout_for(viewport(570)).cargo_bar.is_none());
    w.app
        .handle_ui_action(UiAction::RunCargo(CargoPreset::Test));
    assert!(w.idle());

    ws.project.tools.push("Cargo".into());
    w.app.state.set_workspaces(vec![ws]);
    let layout = w.app.layout_for(viewport(570));
    let bar = layout.cargo_bar.expect("Cargo footer");
    assert_eq!(bar.bottom(), 570.);
    assert!(layout.panes.iter().all(|pane| pane.outer.bottom() <= bar.y));
    assert!(w.app.layout_for(viewport(140)).cargo_bar.is_none());
    for preset in CargoPreset::ALL {
        w.app.handle_ui_action(UiAction::RunCargo(preset));
        let UiCommand::LaunchAssignment {
            workspace_id,
            assignment,
            navigation,
            ..
        } = w.command()
        else {
            panic!("expected Cargo runner launch");
        };
        assert_eq!(workspace_id, id);
        assert_eq!(assignment.argv, ["cargo", preset.command(), "--workspace"]);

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

        assert_eq!(w.app.state.focused_pane_id(), Some(agent));
        assert_eq!(w.app.state.pane_id_for_role(PaneRole::Runner), Some(pane));
        assert_eq!(w.app.state.panes[&pane].cargo_preset, Some(preset));
    }
    w.app.bridge = None;
    w.app
        .handle_ui_action(UiAction::RunCargo(CargoPreset::Check));
    assert_eq!(
        w.app.state.toast.as_ref().unwrap().0,
        "Reconnect to run Cargo"
    );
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
fn accessibility_can_choose_send_and_cancel_failure_recipients() {
    use accesskit::{Action, ActionRequest, TreeId};

    let mut ws = workspace("Failure recipients");
    let workspace_id = ws.id;
    let original_agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    ws.panes[2].has_failure_trace = true;
    let mut alternate = ws.panes[0].clone();
    alternate.id = PaneId::new();
    let chosen = alternate.id;
    ws.panes.push(alternate);
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .state
        .select_session(workspace_id, PaneRole::Agent, original_agent);
    w.app.state.session_names.insert(chosen, "Reviewer".into());
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    let mut controls = accessibility::TerminalControls::default();
    let request =
        |app: &DaedalusApp, controls: &mut accessibility::TerminalControls, label: &str, action| {
            let tree = accessibility::workbench_tree(&app.state, 960., 640., 1., controls);
            let (target_node, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) && node.supports_action(action))
                .expect("actionable recipient control");
            ActionRequest {
                target_node: *target_node,
                target_tree: TreeId::ROOT,
                action,
                data: None,
            }
        };
    let old = request(&w.app, &mut controls, "Cancel", Action::Click);
    let cancel = controls.choice_action(&mut w.app.state, &old).unwrap();
    w.app.handle_ui_action(cancel);
    assert!(w.app.state.failure_recipients.is_none());
    assert!(w.idle());

    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    let reviewer = w.app.state.failure_recipient_label(chosen);
    let focus = request(&w.app, &mut controls, &reviewer, Action::Focus);
    assert!(controls.choice_action(&mut w.app.state, &old).is_none());
    let focus = controls.choice_action(&mut w.app.state, &focus).unwrap();
    w.app.handle_ui_action(focus);
    assert_eq!(w.app.state.focused_pane_id(), Some(original_agent));
    assert!(w.idle());
    let send = request(&w.app, &mut controls, "Send failure", Action::Click);
    let action = controls.choice_action(&mut w.app.state, &send).unwrap();
    w.app.handle_ui_action(action);
    assert!(
        matches!(w.command(), UiCommand::ForwardRunnerFailureToAgent { runner_pane_id, agent_pane_id }
        if (runner_pane_id, agent_pane_id) == (runner, chosen))
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(chosen));
}

#[test]
fn find_reports_a_match_entirely_beyond_the_passive_pane_width() {
    use daedalus_proto::SearchMatch;

    let mut w = Workbench::new();
    let mut ws = workspace("Wide passive pane");
    ws.panes[0].cols = 120;
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.toggle_search(pane_id);
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let mut layout = w.app.layout_for(metrics);
    layout
        .panes
        .iter_mut()
        .find(|pane| pane.role == PaneRole::Agent)
        .unwrap()
        .cols = 40;
    let bar = layout.terminal_search_bar(&w.app.state, 1.);
    let mut controls = accessibility::TerminalControls::default();
    for (start_col, expected) in [(90, "Off-screen"), (38, "(1/1)")] {
        let search = w.app.state.search.as_mut().unwrap();
        search.set_query("needle".into());
        search.set_results(
            0,
            vec![SearchMatch {
                continuations: Vec::new(),
                abs_row: 0,
                start_col,
                end_col: start_col + 6,
            }],
        );
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            960.,
            640.,
            1.,
            &mut controls,
            bar,
            Some(&layout),
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(expected))
        );
    }
}

#[test]
fn close_uses_authoritative_compose_availability_on_open_and_submit() {
    use accesskit::Action;

    let mut w = Workbench::new();
    let mut ws = workspace("External Compose");
    let id = ws.id;
    ws.compose_project_name = Some("external".into());
    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    assert!(!w.app.state.close_modal.compose_down);
    w.app.handle_ui_action(UiAction::CloseModalToggleCompose);
    assert!(!w.app.state.close_modal.compose_down);

    let mut controls = accessibility::TerminalControls::default();
    let rendered = accessibility::workbench_tree(&w.app.state, 960., 640., 1., &mut controls);
    let compose = rendered
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Stop Docker Compose"));
    assert!(
        compose.is_none_or(|(_, node)| node.is_disabled() && !node.supports_action(Action::Click))
    );

    w.app.state.close_modal.close();
    ws.compose_teardown_available = None;
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    assert!(w.app.state.close_modal.compose_down);

    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws]);
    w.app.confirm_close_workspace();
    assert!(
        matches!(w.command(), UiCommand::CloseWorkspace { id: target, compose_down: false, .. } if target == id)
    );
}

#[test]
fn worktree_intent_and_close_impact() {
    let mut w = Workbench::new();
    let mut ws = workspace("Branch checkout");
    ws.root_dir = "/repo/linked/feature".into();
    ws.git_branch = Some("feature".into());
    ws.compose_teardown_available = Some(true);
    ws.git_status = Some(daedalus_proto::GitWorkspaceStatus {
        is_worktree: true,
        dirty: false,
        ahead: 0,
        behind: 0,
    });
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    w.app.handle_ui_action(UiAction::CloseModalToggleWorktree);

    fn sees(app: &DaedalusApp, label: &str) -> bool {
        accessibility::workbench_tree(&app.state, 320., 262., 1., &mut Default::default())
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label))
    }
    assert!(sees(&w.app, "Stop Compose · Remove checkout"));
    assert!(sees(&w.app, "feature · /repo/linked/feature"));
    ws.git_status.as_mut().unwrap().dirty = true;
    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws]);
    assert!(sees(
        &w.app,
        "Compose unchanged · Removal needs confirmation"
    ));
    w.app.confirm_close_workspace();
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::CloseModalToggleForce);
    assert!(sees(&w.app, "Compose unchanged · Remove dirty checkout"));
    w.app.confirm_close_workspace();
    assert!(matches!(w.command(), UiCommand::CloseWorkspace {
        id: target, compose_down: false, remove_worktree: true, force_remove_worktree: true,
    } if target == id));
}

#[test]
fn covering_surfaces_preserve_unread_terminal_attention() {
    use daedalus_proto::{GridDelta, GridSnapshot, ServerEvent, types::TerminalActivity};

    for surface in ["terminal", "board", "recipients", "local"] {
        let mut w = Workbench::new();
        let mut ws = workspace("Unread");
        let pane_id = ws.panes[0].id;
        ws.panes[2].has_failure_trace = true;
        let mut other_agent = ws.panes[0].clone();
        other_agent.id = PaneId::new();
        ws.panes.push(other_agent);
        w.app.state.set_workspaces(vec![ws]);
        w.app.state.select_session(
            w.app.state.active_workspace_id.unwrap(),
            PaneRole::Agent,
            pane_id,
        );
        w.app.focused = true;
        let activity = |attention_seq| {
            Some(TerminalActivity {
                title: "Test agent".into(),
                attention_seq,
            })
        };
        w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
            pane_id,
            seq: 1,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: vec![],
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: activity(0),
            insight: None,
        }));
        match surface {
            "board" => w.app.open_agent_board(),
            "recipients" => w.app.handle_ui_action(UiAction::ForwardFailureToAgent),
            "local" => {
                use daedalus_proto::actions::ActionOrigin;
                use daedalus_proto::actions_v2::{ActionRequest, client_local::Prompt};
                w.app.state.local_prompt = Some(Box::new(Prompt {
                    approval_id: uuid::Uuid::new_v4(),
                    requester: ActionOrigin::DaemonRpc,
                    request: ActionRequest::ClipboardReadText {},
                    expires_in_ms: 1000,
                }));
            }
            _ => {}
        }
        w.app
            .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                pane_id,
                seq: 2,
                cols: 80,
                rows: 24,
                cursor: Default::default(),
                dirty_rows: vec![],
                history_generation: 0,
                scrollback_len: None,
                terminal_modes: Default::default(),
                activity: activity(1),
                insight: None,
            })));
        assert_eq!(
            w.app.state.panes[&pane_id].unread_attention,
            surface != "terminal",
            "{surface}"
        );
    }
}

#[test]
fn external_pane_membership_prunes_removed_session_names() {
    let mut w = Workbench::new();
    let ws = workspace("Remote close");
    let old = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    w.app
        .state
        .session_names
        .insert(old, "Old bound agent".into());
    let mut current = ws;
    current.panes.remove(0);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![current]));
    assert!(!w.app.state.panes.contains_key(&old));
    assert!(!w.app.state.session_names.contains_key(&old));
}

#[test]
fn advertised_history_find_requests_an_anchored_page_and_ignores_retired_replies() {
    use daedalus_proto::{GridRow, SearchMatch};
    use daedalus_ui::bridge::AnchoredScrollback;

    let mut w = Workbench::new();
    let workspace = workspace("Anchored Find");
    let pane_id = workspace.panes[0].id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app
        .handle_daemon_event(UiEvent::AnchoredScrollbackCapability(true));
    w.app.state.toggle_search(pane_id);
    let search = w.app.state.search.as_mut().unwrap();
    search.set_query("needle".into());
    let generation = search.generation;
    let view = w.app.state.panes.get_mut(&pane_id).unwrap();
    view.viewport_rows.push(GridRow {
        abs_row: 9000,
        ..test_grid_row()
    });
    let hit = SearchMatch {
        abs_row: 103,
        start_col: 0,
        end_col: 1,
        continuations: Vec::new(),
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        total_scrollback: 1000,
        matches: vec![hit.clone()],
    });
    let UiCommand::RequestScrollbackAt {
        pane_id: source,
        ticket: stale,
        abs_row: 103,
        history_generation: 0,
        count,
    } = w.command()
    else {
        panic!("history Find must request an anchored page");
    };
    assert_eq!(source, pane_id);
    assert_eq!(count, w.app.state.panes[&pane_id].history_page_rows());
    let page = |offset_from_bottom| AnchoredScrollback {
        history_generation: 0,
        total_scrollback: 1000,
        offset_from_bottom,
        page: None,
        rows: vec![GridRow {
            abs_row: 103,
            ..test_grid_row()
        }],
    };

    let search = w.app.state.search.as_mut().unwrap();
    search.set_query("new query".into());
    let generation = search.generation;
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id,
        ticket: stale,
        result: Ok(page(Some(44))),
    });
    assert!(w.app.state.panes[&pane_id].follows_live());

    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        total_scrollback: 1000,
        matches: vec![hit],
    });
    let UiCommand::RequestScrollbackAt { ticket, .. } = w.command() else {
        panic!("current query must request its own anchor");
    };
    assert_ne!(ticket, stale);
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id,
        ticket,
        result: Ok(page(Some(87))),
    });
    let view = &w.app.state.panes[&pane_id];
    assert_eq!((view.scroll_offset, view.requested_scroll_offset), (87, 87));
    assert_eq!(view.visible_rows()[0].abs_row, 103);
    assert!(w.idle());

    fn test_grid_row() -> GridRow {
        GridRow {
            abs_row: 0,
            row_index: 0,
            cells: Vec::new(),
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
        }
    }
}

#[test]
fn anchored_find_survives_a_deferred_snapshot_and_refreshes_for_resize() {
    use daedalus_proto::{GridDelta, GridRow, GridSnapshot, SearchMatch, ServerEvent};
    use daedalus_ui::bridge::AnchoredScrollback;

    for resize in [false, true] {
        let mut w = Workbench::new();
        let workspace = workspace("Anchored Find while hydrating");
        let pane_id = workspace.panes[0].id;
        let (cols, rows) = (workspace.panes[0].cols, workspace.panes[0].rows);
        w.app.state.set_workspaces(vec![workspace]);
        w.app
            .handle_daemon_event(UiEvent::AnchoredScrollbackCapability(true));
        let row = |abs_row| GridRow {
            abs_row,
            row_index: 0,
            wraps: false,
            wrap_column: None,
            links: Vec::new(),
            cells: Vec::new(),
        };
        w.app.state.toggle_search(pane_id);
        w.app
            .handle_ui_action(UiAction::SearchText("needle".into()));
        let UiCommand::SearchPane { generation, .. } = w.command() else {
            panic!("expected Search request");
        };
        w.app.handle_daemon_event(UiEvent::SearchResults {
            pane_id,
            generation,
            total_scrollback: 100,
            matches: vec![SearchMatch {
                abs_row: 103,
                start_col: 0,
                end_col: 1,
                continuations: Vec::new(),
            }],
        });
        let UiCommand::RequestScrollbackAt { ticket, count, .. } = w.command() else {
            panic!("expected initial Find anchor");
        };
        assert_eq!(count, usize::from(rows));

        w.app.handle_daemon_event(UiEvent::DeferredSnapshot {
            pane_id,
            snapshot: Some(GridSnapshot {
                pane_id,
                seq: 1,
                cols,
                rows,
                cursor: Default::default(),
                rows_data: vec![row(700)],
                scrollback_len: 100,
                history_generation: 0,
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
            }),
            retry_on_visible: true,
        });
        let revised_rows = rows - 1;
        if resize {
            w.app
                .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                    pane_id,
                    seq: 2,
                    cols,
                    rows: revised_rows,
                    cursor: Default::default(),
                    dirty_rows: vec![row(720)],
                    scrollback_len: Some(100),
                    history_generation: 0,
                    terminal_modes: Default::default(),
                    activity: None,
                    insight: None,
                })));
        }

        let reply = |ticket, offset| UiEvent::ScrollbackAt {
            pane_id,
            ticket,
            result: Ok(AnchoredScrollback {
                history_generation: 0,
                total_scrollback: 100,
                offset_from_bottom: Some(offset),
                page: None,
                rows: vec![row(103)],
            }),
        };
        w.app.handle_daemon_event(reply(ticket, 78));
        let active_offset = if resize {
            assert!(w.app.state.panes[&pane_id].follows_live());
            let UiCommand::RequestScrollbackAt {
                ticket: revised_ticket,
                abs_row: 103,
                history_generation: 0,
                count,
                ..
            } = w.command()
            else {
                panic!("expected a refreshed Find anchor after resize");
            };
            assert_ne!(revised_ticket, ticket);
            assert_eq!(count, usize::from(revised_rows));
            w.app.handle_daemon_event(reply(revised_ticket, 79));
            79
        } else {
            78
        };
        let view = &w.app.state.panes[&pane_id];
        assert_eq!(
            (view.scroll_offset, view.visible_rows()[0].abs_row),
            (active_offset, 103)
        );
        assert!(w.idle());
    }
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
    w.app.state.zoomed = false;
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
    assert_eq!(w.app.state.focused_divider, None);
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
        Cell, GridDelta, GridRow, MouseTracking, ServerEvent, TerminalModes, types::LinkSpan,
    };
    use daedalus_ui::links::DetectedLink;

    let mut w = Workbench::new();
    let ws = workspace("Stationary link");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let row = |url: &str| GridRow {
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
