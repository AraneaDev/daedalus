use super::*;
use daedalus_ui::input::StopWorkspaceAction;
use daedalus_ui::state::ActiveOverlay;
use winit::keyboard::{KeyCode, PhysicalKey};

fn running(workspaces: &[WorkspaceInfo]) -> (Workbench, Vec<WorkspaceId>) {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    let ids = workspaces.iter().map(|ws| ws.id).collect();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(workspaces.to_vec()));
    while !w.idle() {}
    (w, ids)
}

fn press(app: &mut DaedalusApp, code: KeyCode, key: NamedKey, repeat: bool) {
    app.key_pressed(PhysicalKey::Code(code), &Key::Named(key), None, repeat);
}

fn open_from_palette(w: &mut Workbench) {
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("stop workspace".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

#[test]
fn stopping_a_workspace_asks_first_and_defaults_to_cancel() {
    let (mut w, ids) = running(&[workspace("Hotel")]);
    let id = ids[0];

    open_from_palette(&mut w);
    assert!(w.idle(), "opening the confirmation must not stop anything");
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(id));
    assert_eq!(
        w.app.state.active_overlay(),
        Some(ActiveOverlay::StopWorkspace)
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(w.idle(), "Enter on the initial Cancel must not stop");
    assert!(w.app.state.stop_workspace_modal.target.is_none());

    w.app.handle_ui_action(UiAction::ToggleWorkspaceRunning);
    assert!(w.idle(), "the shortcut opens the confirmation too");
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(id));
    press(&mut w.app, KeyCode::Escape, NamedKey::Escape, false);
    assert!(w.idle());
    assert!(w.app.state.stop_workspace_modal.target.is_none());

    w.app.handle_ui_action(UiAction::StopWorkspace);
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab, false);
    assert!(w.app.state.stop_workspace_modal.confirm_focused);
    let session = w.app.state.stop_workspace_modal.session();
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(matches!(
        w.command(),
        UiCommand::StopWorkspace { workspace_id, session: sent }
            if workspace_id == id && sent == session
    ));
    assert_eq!(
        w.app.state.stop_workspace_modal.submission_status(),
        Some(("Stopping workspace…", false))
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, true);
    w.app
        .handle_ui_action(UiAction::WorkspaceStop(StopWorkspaceAction::Confirm));
    assert!(w.idle(), "a held or repeated confirm must not stop twice");
}

#[test]
fn stop_confirmation_cancels_by_button_and_says_what_it_stops() {
    let (mut w, ids) = running(&[workspace("Hotel")]);
    w.app.state.workspaces[0].compose_project_name = Some("hotel".into());
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert_eq!(
        w.app.state.stopping_workspace_title().as_deref(),
        Some("Stop Hotel?")
    );
    assert_eq!(
        w.app.state.stopping_workspace_notice().as_deref(),
        Some(
            "This stops 3 running terminals and runs docker compose stop. \
             Containers and volumes are kept. Stop deletes recovery entries and saved history."
        )
    );
    assert!(
        daedalus_ui::state::GlobalCommand::StopWorkspace
            .confirmation_description()
            .is_some(),
        "the palette marks Stop workspace as a confirmed, destructive command"
    );
    w.app
        .handle_ui_action(UiAction::WorkspaceStop(StopWorkspaceAction::Cancel));
    assert!(w.idle());
    assert!(w.app.state.stop_workspace_modal.target.is_none());

    w.app.state.workspaces[0].compose_project_name = None;
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(ids[0]));
    assert_eq!(
        w.app.state.stopping_workspace_notice().as_deref(),
        Some("This stops 3 running terminals. Stop deletes recovery entries and saved history.")
    );
}

#[test]
fn a_failed_stop_reports_in_the_dialog() {
    let (mut w, ids) = running(&[workspace("Hotel")]);
    let id = ids[0];
    w.app.handle_ui_action(UiAction::StopWorkspace);
    w.app
        .handle_ui_action(UiAction::WorkspaceStop(StopWorkspaceAction::Confirm));
    let UiCommand::StopWorkspace { session, .. } = w.command() else {
        panic!("expected a stop request");
    };
    w.app.handle_daemon_event(UiEvent::WorkspaceStopFailed {
        workspace_id: id,
        session: session.wrapping_add(1),
        message: "Stale failure.".into(),
    });
    assert_eq!(
        w.app.state.stop_workspace_modal.submission_status(),
        Some(("Stopping workspace…", false))
    );
    w.app.handle_daemon_event(UiEvent::WorkspaceStopFailed {
        workspace_id: id,
        session,
        message: "Compose stop failed.".into(),
    });
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(id));
    assert_eq!(
        w.app.state.stop_workspace_modal.submission_status(),
        Some(("Compose stop failed.", true))
    );
    assert!(w.app.state.stop_workspace_modal.confirm_focused);
    w.app
        .handle_ui_action(UiAction::WorkspaceStop(StopWorkspaceAction::Activate));
    assert!(
        matches!(w.command(), UiCommand::StopWorkspace { workspace_id, .. } if workspace_id == id),
        "the error keeps the retry one key away"
    );
}

#[test]
fn stop_confirmation_retires_when_stopping_no_longer_applies() {
    let hotel = workspace("Hotel");
    let inn = workspace("Inn");
    let (mut w, ids) = running(&[hotel.clone(), inn.clone()]);

    // The daemon reports the workspace stopped.
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert!(w.app.state.stop_workspace_modal.target.is_some());
    let mut stopped = hotel.clone();
    stopped.panes.clear();
    stopped.stopped = true;
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![stopped, inn]));
    assert!(w.app.state.stop_workspace_modal.target.is_none());

    // The active workspace changes.
    w.app.handle_ui_action(UiAction::SelectWorkspace(ids[1]));
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(ids[1]));
    w.app.handle_ui_action(UiAction::SelectWorkspace(ids[0]));
    assert!(w.app.state.stop_workspace_modal.target.is_none());

    // The connection drops.
    w.app.handle_ui_action(UiAction::SelectWorkspace(ids[1]));
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert!(w.app.state.stop_workspace_modal.target.is_some());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(w.app.state.stop_workspace_modal.target.is_none());
    while w.commands.try_recv().is_ok() {}

    // The workspace disappears.
    let (mut w, _) = running(&[workspace("Hotel")]);
    w.app.handle_ui_action(UiAction::StopWorkspace);
    assert!(w.app.state.stop_workspace_modal.target.is_some());
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![workspace("Lodge")]));
    assert!(w.app.state.stop_workspace_modal.target.is_none());
    assert!(
        !w.commands
            .try_iter()
            .any(|command| matches!(command, UiCommand::StopWorkspace { .. }))
    );
}

#[test]
fn a_workspace_with_running_containers_but_no_terminals_can_still_stop() {
    let container = |name: &str, state: &str| daedalus_proto::types::ContainerHealth {
        name: name.into(),
        service: None,
        state: state.into(),
        health: None,
        ports: Vec::new(),
    };
    let mut hotel = workspace("Hotel");
    hotel.panes.clear();
    hotel.default_panes_pending = Some(false);
    hotel.compose_project_name = Some("application-hotel".into());
    hotel.containers = vec![container("db", "running"), container("app", "exited")];
    let (mut w, ids) = running(&[hotel]);

    open_from_palette(&mut w);
    assert_eq!(w.app.state.stop_workspace_modal.target, Some(ids[0]));
    assert_eq!(
        w.app.state.stopping_workspace_notice().as_deref(),
        Some(
            "This runs docker compose stop for 1 running container. \
             Containers and volumes are kept. Stop deletes recovery entries and saved history."
        )
    );
    w.app
        .handle_ui_action(UiAction::WorkspaceStop(StopWorkspaceAction::Confirm));
    assert!(matches!(
        w.command(),
        UiCommand::StopWorkspace { workspace_id, .. } if workspace_id == ids[0]
    ));

    // Once every container is down there is nothing left for Stop to do.
    w.app.state.workspaces[0].containers = vec![container("db", "exited")];
    w.app.state.refresh_stop_workspace_modal();
    assert!(w.app.state.active_stoppable_workspace().is_none());
}
