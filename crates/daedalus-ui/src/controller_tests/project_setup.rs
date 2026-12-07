use super::*;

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
                && assignments.iter().any(|a| a.id == "setup-runner" && a.name == "Tests" && a.argv == ["cargo", "test"]))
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
        "controller_tests::project_setup::guided_setup_on_an_old_daemon_remembers_an_explicitly_empty_local_setup",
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
        "controller_tests::project_setup::old_daemon_keeps_setups_in_local_files_and_sends_nothing",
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
        "controller_tests::project_setup::local_setups_are_sent_to_the_daemon_once_and_the_files_stay",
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
        "controller_tests::project_setup::opening_settings_retries_migration_and_ignores_late_rejections",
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
    let toast = w.app.state.toast.current.as_ref().unwrap();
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
