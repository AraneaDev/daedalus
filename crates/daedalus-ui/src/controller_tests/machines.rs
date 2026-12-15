use super::*;
use daedalus_proto::hosts::HostEdit;
use uuid::Uuid;

fn add(app: &mut DaedalusApp) -> Uuid {
    app.edit_machine(HostEdit::Add {
        name: "Build".into(),
        endpoint: "ssh://build".into(),
        token_env: None,
    })
    .unwrap();
    app.machine_rows()[1].id
}

#[test]
fn machines_same_ids_never_replay_input_or_old_bridge_events() {
    let mut w = Workbench::new();
    let ws = workspace("Project");
    let pane_id = ws.panes[0].id;
    let app = &mut w.app;
    let id = add(app);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let local = app.machines.generation;
    let command = || UiCommand::SendInput {
        pane_id,
        data: b"reply".to_vec(),
    };
    app.choose_machine(id, None, None, None);
    let remote = app.machines.generation;
    assert_ne!(local, remote);
    assert!(!app.config.auto_spawn_daemon);
    assert!(app.config.auth_token.is_none());
    assert!(app.state.panes.is_empty());
    app.route_machine_event(local, UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert!(app.state.panes.is_empty());
    let (tx, rx) = channel();
    app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.handle_daemon_event(UiEvent::Connected);
    assert!(app.send_command(command()));
    app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!app.send_command(command()));
    app.choose_machine(Uuid::nil(), None, None, None);
    let (tx, back) = channel();
    app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    app.handle_daemon_event(UiEvent::Connected);
    app.route_machine_event(remote, UiEvent::Disconnected);
    let input = |cmd: &UiCommand| matches!(cmd, UiCommand::SendInput { .. });
    assert_eq!(rx.try_iter().filter(input).count(), 1);
    assert!(!w.commands.try_iter().any(|cmd| input(&cmd)));
    assert!(!back.try_iter().any(|cmd| input(&cmd)));
    assert!(app.send_command(command()));
    assert_eq!(back.try_iter().filter(input).count(), 1);
}

#[test]
fn machines_require_current_connection_and_explicit_reselection_after_target_loss() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let ws = workspace("Build");
    let pane = ws.panes[2].id;
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let stale = app.machine_rows()[0].connection;
    app.handle_daemon_event(UiEvent::Disconnected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.handle_daemon_event(UiEvent::Connected);
    app.choose_machine(Uuid::nil(), stale, Some(ws.id), Some(pane));
    assert_ne!(app.state.focused_pane_id(), Some(pane));
    let live = app.machine_rows()[0].connection;
    app.choose_machine(Uuid::nil(), live, Some(ws.id), Some(pane));
    assert_eq!(app.state.focused_pane_id(), Some(pane));
    app.handle_daemon_event(UiEvent::TasksCapability(true));
    app.choose_machine(Uuid::nil(), live, Some(ws.id), Some(pane));
    assert!(app.machines.input_blocked());
    app.handle_daemon_event(UiEvent::Disconnected);
    app.handle_daemon_event(UiEvent::Connected);
    assert!(app.machines.input_blocked());
    app.choose_machine(Uuid::nil(), None, None, None);
    assert!(!app.machines.input_blocked());
}

#[test]
fn machines_missing_credential_does_not_fall_back_to_primary() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    app.edit_machine(HostEdit::Add {
        name: "Private".into(),
        endpoint: "ssh://private".into(),
        token_env: Some("DAEDALUS_HOST_TOKEN_BUILD".into()),
    })
    .unwrap();
    let generation = app.machines.generation;
    let id = app.machine_rows()[1].id;
    app.choose_machine(id, None, None, None);
    assert_eq!(app.machines.generation, generation);
    app.machines
        .tokens
        .insert("DAEDALUS_HOST_TOKEN_BUILD".into(), "only-private".into());
    app.choose_machine(id, None, None, None);
    assert_eq!(app.config.auth_token.as_deref(), Some("only-private"));
    assert!(app.edit_machine(HostEdit::Remove { id }).is_err());
    app.choose_machine(Uuid::nil(), None, None, None);
    assert!(app.config.auth_token.is_none());
}

#[test]
fn machines_delayed_task_confirmation_cannot_override_new_navigation() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let first = workspace("First");
    let other = workspace("Other");
    app.handle_daemon_event(UiEvent::TasksCapability(true));
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        first.clone(),
        other.clone(),
    ]));
    let live = app.machine_rows()[0].connection;
    app.choose_machine(Uuid::nil(), live, Some(first.id), Some(first.panes[1].id));
    assert!(app.machines.input_blocked());
    app.activate_workspace(other.id);
    app.handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![
        first,
        other.clone(),
    ]));
    assert_eq!(app.state.active_workspace_id, Some(other.id));
    assert!(!app.machines.input_blocked());
}
