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

mod close_workspace;
mod command_palette;
mod feedback;
mod launchers;
mod machine_picker;
mod stop_workspace;

mod plugins;
mod pointer_input;
mod project_setup;

mod recent_projects;
mod terminal_find;

mod inbox_alerts;
mod terminal_interaction;
mod terminal_tasks;
mod widgets;

struct Workbench {
    app: DaedalusApp,
    commands: Receiver<UiCommand>,
    root: TempDir,
}

mod agent_board;
mod automation;

mod coverage_paths;
mod machines;
mod membership;
mod recovery;

mod sessions;
mod settings_workflows;

mod widget_library;
mod widget_viewport;

/// A read the controller sends on its own, which tests about other commands skip.
fn background_read(command: &UiCommand) -> bool {
    matches!(
        command,
        UiCommand::RefreshRecentProjects { .. }
            | UiCommand::CloseWorkspaceTeam { .. }
            | UiCommand::AgentTeam {
                request: daedalus_proto::actions_v2::ActionRequest::TeamWorktrees { .. },
                ..
            }
    )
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

    /// Nothing was sent apart from background reads.
    fn idle(&self) -> bool {
        self.commands
            .try_iter()
            .all(|command| background_read(&command))
    }

    /// The next command, past the background reads: the recent-project refresh every opened
    /// form asks for, the team worktrees every board refresh reads, and the close dialog's
    /// read of the team.
    fn command(&self) -> UiCommand {
        loop {
            let command = self
                .commands
                .try_recv()
                .expect("expected controller command");
            if !background_read(&command) {
                return command;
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
        install_commands: None,
        guides: None,
    }
}

pub(crate) fn workspace(name: &str) -> WorkspaceInfo {
    let id = WorkspaceId::new();
    let panes = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
        .into_iter()
        .map(|role| PaneSummary {
            assignment_id: None,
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
            pinned: false,
            program_status: None,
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
        stopped: false,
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
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("Reconnect")
    );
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
            .current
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
            .current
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
    let received = w.app.state.toast.current.as_ref().unwrap().2;
    assert!(
        !w.app.has_top_banner(),
        "the workspace banner must stay behind the dialog"
    );
    w.app.expire_toast_if_due(received + TOAST_TTL);
    assert!(
        w.app.state.toast.current.is_some(),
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
    assert!(w.app.state.toast.current.as_ref().unwrap().1);
    w.app.handle_ui_action(UiAction::OpenNextFailedRun);
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("No failed")
    );
    w.app.handle_ui_action(UiAction::RunTests);
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("No test")
    );
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    assert!(
        w.app
            .state
            .toast
            .current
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
    let shown = w.app.state.toast.current.as_ref().unwrap().2;
    w.app.expire_toast_if_due(shown);
    assert!(w.app.state.toast.current.is_some());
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
    assert!(w.app.state.toast.current.is_none());
    assert!(w.idle());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCloseFailed(vec![ws]));
    assert_eq!(w.app.state.active_workspace_id, Some(id));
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
        w.app.state.toast.current.as_ref().unwrap().0,
        "Reconnect to run Cargo"
    );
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
    assert!(w.app.state.failure_recipients().is_none());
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
mod review;

#[test]
fn reset_controls_backup_requires_confirmation_and_leaves_the_bridge_idle() {
    let mut w = Workbench::new();
    let path = w.root.path().join("config.toml");
    let original =
        "[personalization.keys]\nzoom='i'\n[personalization.layouts.split]\nfont_size=22.0\n";
    std::fs::write(&path, original).unwrap();
    w.app.ui_config = UiConfig::parse(original).unwrap();
    let before = w.app.ui_config.personalization.clone();
    use daedalus_ui::settings::Control;
    let ws = workspace("Live");
    let pane = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.state.settings.begin_local_preferences();
    let click = |app: &mut DaedalusApp, control| {
        assert!(app.state.settings.enabled(control), "{control:?}");
        let action = app.state.settings.activate(control);
        app.handle_settings_action(action);
    };
    click(&mut w.app, Control::ResetControls);
    assert!(
        w.app
            .state
            .settings
            .label(Control::ControlsDetail(2))
            .contains("zoom")
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::ControlsDetail(3))
            .contains("split")
    );
    click(&mut w.app, Control::CancelControls);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    assert!(!w.app.preferences.has_controls_backup());
    click(&mut w.app, Control::ResetControls);
    click(&mut w.app, Control::ConfirmControls);
    assert!(w.app.preferences.has_controls_backup());
    assert_eq!(w.app.ui_config.personalization, Default::default());
    click(&mut w.app, Control::RestoreControls);
    click(&mut w.app, Control::ConfirmControls);
    assert_eq!(w.app.state.panes[&pane].summary.status, PaneStatus::Busy);
    assert_eq!(w.app.ui_config.personalization, before);
    assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    assert!(w.idle());
}
