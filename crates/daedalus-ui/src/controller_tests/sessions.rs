use super::*;
use daedalus_ui::{
    assignments::Assignment,
    bridge::AssignmentLaunch,
    layout::{
        Rect,
        overlays::{action_palette_layout, picker_item_rect},
        settings_button,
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
fn workbench_launch_opens_saved_sessions_and_stops_live_panes_without_saving() {
    let mut w = Workbench::new();
    let mut ws = workspace("Sessions project");
    ws.panes.truncate(1);
    let agent = ws.panes[0].id;
    let id = ws.id;
    let runner = runner();
    ws.setup = Some(vec![runner.clone()]);
    w.app.project_setups.set_daemon_backed(true);
    w.app.project_setups.absorb(std::slice::from_ref(&ws));
    w.app.state.set_workspaces(vec![ws]);

    for (zoomed, dpi) in [(false, 1), (true, 2)] {
        w.app.state.zoomed = zoomed;
        w.app.state.sidebar_override = Some(true);
        w.app.state.test_workspaces.insert(id);
        let metrics = metrics(320, dpi);
        let layout = w.app.layout_for(metrics);
        let launch = layout.launch_button.unwrap();
        let settings = settings_button(
            layout.sidebar_toggle.unwrap(),
            layout.sidebar_content.as_ref().and_then(|list| list.arrows),
            metrics.scale_factor,
        );
        assert!(launch.right() <= settings.x);
        assert!(layout.layout_button.unwrap().right() <= launch.x);
        click(&mut w.app, metrics, launch);
        assert!(!w.app.state.settings.open);
        assert_eq!(w.app.state.palette_len(), 2);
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
            assert!(matches!(w.command(), UiCommand::ClosePane(pane) if pane == agent));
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
    assert!(w.app.state.toast.is_some());
    w.app.handle_ui_action(UiAction::OpenSessions);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::LaunchAssignment { assignment, .. } if assignment == updated)
    );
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
fn runner_failure_output_does_not_replace_a_different_workspace() {
    use daedalus_proto::FailureTrace;
    use daedalus_ui::state::SessionAction;

    let mut w = Workbench::new();
    let mut failed = workspace("Failed Runner");
    let runner = &mut failed.panes[2];
    runner.status = PaneStatus::Exited { code: Some(9) };
    runner.has_failure_trace = true;
    let pane_id = runner.id;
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
    };
    w.app.handle_daemon_event(UiEvent::RunnerFailureTrace {
        pane_id,
        ticket: uuid::Uuid::new_v4(),
        result: Box::new(Ok(Some(trace.clone()))),
    });
    assert!(!w.app.state.settings.open);
    w.app.state.select_workspace(other_id);
    w.app.handle_daemon_event(UiEvent::RunnerFailureTrace {
        pane_id,
        ticket,
        result: Box::new(Ok(Some(trace))),
    });
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert!(!w.app.state.settings.open);
    assert!(w.app.runner_failure_ticket.is_none());
}
