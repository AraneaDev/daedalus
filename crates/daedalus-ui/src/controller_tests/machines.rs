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
    app.ui_config.labels.title = "{name} · {branch}".into();
    app.choose_machine(Uuid::nil(), None, None, None);
    assert_eq!(app.state.labels.title, "{name} · {branch}");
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

#[test]
fn phase_12_host_invalid_reload() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let path = app.machines.profile.with_extension("hosts.json");
    let valid = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, "{").unwrap();
    app.open_machines();
    assert_eq!(app.machine_rows()[1].id, id);
    assert!(app.machine_rows()[0].error.is_some());
    std::fs::write(&path, valid.replace("Build", "Builder")).unwrap();
    app.open_machines();
    assert_eq!(app.machine_rows()[1].name, "Builder");
    assert!(app.machine_rows()[0].error.is_none());
}

#[test]
fn phase_12_host_reload_never_retargets_active_input() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    app.choose_machine(id, None, None, None);
    let generation = app.machines.generation;
    let path = app.machines.profile.with_extension("hosts.json");
    let valid = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, valid.replace("ssh://build", "ssh://other")).unwrap();
    assert!(!app.reload_machines());
    assert_eq!(app.machines.generation, generation);
    assert_eq!(app.machine_rows()[1].endpoint, "ssh://build");
    assert_eq!(app.config.socket_path, std::path::Path::new("ssh://build"));
    assert!(
        app.edit_machine(HostEdit::Rename {
            id,
            name: "New".into()
        })
        .is_err()
    );
    app.choose_machine(Uuid::nil(), None, None, None);
    assert_eq!(app.machine_rows()[1].endpoint, "ssh://other");
    assert!(app.machine_rows()[0].active);
}

#[test]
fn phase_12_host_review_cannot_enable_a_replaced_alias() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let config = w.root.path().join("ssh");
    std::fs::write(&config, "Host trial").unwrap();
    app.edit_machine(HostEdit::Import { path: config }).unwrap();
    app.open_machines();
    app.state.set_palette_query("trial".into());
    app.confirm_machine(0);
    let path = app.machines.profile.with_extension("hosts.json");
    let valid = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, valid.replace("ssh://trial", "ssh://changed")).unwrap();
    app.confirm_machine(1);
    let host = &app.machine_rows()[1];
    assert_eq!(host.endpoint, "ssh://changed");
    assert!(!host.enabled);
    assert!(w.idle());
}

#[test]
fn phase_12_host_refreshes_token_reference_without_restarting() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let key = "DAEDALUS_HOST_TOKEN_NEW";
    app.machines.tokens.insert(key.into(), "only-new".into());
    app.edit_machine(HostEdit::Add {
        name: "Build".into(),
        endpoint: "ssh://build".into(),
        token_env: Some("DAEDALUS_HOST_TOKEN_MISSING".into()),
    })
    .unwrap();
    let id = app.machine_rows()[1].id;
    app.choose_machine(id, None, None, None);
    assert!(app.machine_rows()[0].active);
    app.open_machines();
    app.state.set_palette_query("change token variable".into());
    app.confirm_machine(0);
    app.state.set_palette_query(key.into());
    app.confirm_machine(0);
    let saved = std::fs::read_to_string(app.machines.profile.with_extension("hosts.json")).unwrap();
    assert!(saved.contains(key) && !saved.contains("only-new"));
    app.choose_machine(id, None, None, None);
    assert_eq!(app.config.auth_token.as_deref(), Some("only-new"));
}

#[test]
fn phase_13_hosts_same_ids() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let mut ws = workspace("Project");
    ws.panes[0].agent_state = Some(daedalus_proto::AgentState::Thinking);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.open_inbox();
    let ticket = app.fixture_monitor(id);
    let mut snapshot = daedalus_ui::machines::HostSnapshot {
        id,
        connection: Uuid::new_v4(),
        sequence: 1,
        version: None,
        name: String::new(),
        tasks: Default::default(),
        result: Ok(vec![ws.clone()]),
    };
    app.machine_update(ticket, snapshot.clone());
    let local = app.state.inbox.commands("Local");
    let remote = app.state.inbox.commands("Build");
    assert_eq!(local.len(), 1);
    assert_eq!(remote.len(), 1);
    assert_ne!(local, remote);
    assert_eq!(app.state.inbox.commands("Project").len(), 2);
    let daedalus_ui::state::GlobalCommand::InboxRow(old) = remote[0] else {
        panic!()
    };
    let generation = app.machines.generation;
    let connection = snapshot.connection;
    app.state.action_palette.close();
    let (tx, rx) = channel();
    app.notify = Box::new(move |key, _| tx.send(key).is_ok());
    app.ui_config.desktop_notifications = true;
    snapshot.sequence = 2;
    ws.panes[0].agent_state = Some(daedalus_proto::AgentState::WaitingForApproval);
    ws.panes[0].pinned = true;
    snapshot.result = Ok(vec![ws.clone()]);
    app.machine_update(ticket, snapshot.clone());
    let alert = rx.try_recv().unwrap().unwrap();
    assert!(app.activate_alert(alert.clone()));
    assert_eq!(app.machines.generation, generation);
    assert!(app.state.inbox.target(old).is_none());
    let daedalus_ui::state::GlobalCommand::InboxRow(selected) =
        app.state.action_palette.commands[app.state.action_palette.selected_index]
    else {
        panic!()
    };
    assert_eq!(
        app.state.inbox.commands("Pinned"),
        vec![daedalus_ui::state::GlobalCommand::InboxRow(selected)]
    );
    app.inbox_shortcut(true);
    app.inbox_shortcut(false);
    assert!(
        !w.commands
            .try_iter()
            .any(|cmd| matches!(cmd, UiCommand::SetPinned { .. }))
    );
    let late = snapshot.clone();
    snapshot.sequence = 3;
    snapshot.result = Err("offline".into());
    app.machine_update(ticket, snapshot.clone());
    assert!(app.state.action_palette.inbox_selection_removed);
    assert_eq!(app.state.inbox.commands("Stale").len(), 1);
    app.open_inbox_row(selected);
    assert_eq!(app.machines.generation, generation);
    snapshot.sequence = 4;
    snapshot.connection = Uuid::new_v4();
    snapshot.result = Ok(vec![ws.clone()]);
    app.machine_update(ticket, snapshot.clone());
    app.machine_update(ticket, late);
    assert_eq!(app.machine_rows()[1].connection, Some(snapshot.connection));
    app.choose_machine(id, Some(connection), Some(ws.id), Some(ws.panes[0].id));
    assert_eq!(app.machines.generation, generation);
    app.state.action_palette.close();
    assert!(!app.activate_alert(alert));
    app.open_inbox();
    let daedalus_ui::state::GlobalCommand::InboxRow(key) = app.state.inbox.commands("Build")[0]
    else {
        panic!()
    };
    app.open_inbox_row(key);
    assert_ne!(generation, app.machines.generation);
    assert!(app.machines.input_blocked());
    app.handle_daemon_event(UiEvent::Disconnected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.handle_daemon_event(UiEvent::Connected);
    assert!(app.machines.input_blocked());
    assert!(!app.send_command(UiCommand::SendInput {
        pane_id: ws.panes[0].id,
        data: b"reply".to_vec()
    }));
}

#[test]
fn phase_13_unvisited_task_search_does_not_authorize_input() {
    use daedalus_proto::actions_v2::{ActionRequest, TerminalTask, TerminalTasks};
    let mut w = Workbench::new();
    let first = workspace("First");
    let mut second = workspace("Other");
    second.panes[0].agent_state = Some(daedalus_proto::AgentState::Thinking);
    let id = second.id;
    let pane = second.panes[0].id;
    w.app.state.set_workspaces(vec![first.clone(), second]);
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app.refresh_tasks();
    w.app.open_inbox();
    let read = w
        .commands
        .try_iter()
        .find_map(|cmd| match cmd {
            UiCommand::TerminalTasks {
                request,
                navigation,
                ..
            } if *request == (ActionRequest::TerminalTasks { workspace_id: id }) => {
                Some(navigation)
            }
            _ => None,
        })
        .unwrap();
    let tasks = TerminalTasks {
        tabs: vec![TerminalTask {
            id: Uuid::new_v4(),
            name: "Delivery".into(),
            panes: vec![pane],
            vertical: false,
            ratio: 50,
        }],
        ..Default::default()
    };
    w.app.handle_daemon_event(UiEvent::TerminalTasks {
        workspace_id: id,
        navigation: read,
        select: None,
        result: Ok(tasks),
    });
    assert_eq!(w.app.state.inbox.commands("Delivery").len(), 1);
    assert_eq!(w.app.state.active_workspace_id, Some(first.id));
    assert!(!w.app.state.task_membership_verified(id));
    assert_eq!(w.app.state.task_views.pending, Some(first.id));
}

#[test]
fn phase_14_host_disconnected_input() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let ws = workspace("Same");
    let input = || UiCommand::SendInput {
        pane_id: ws.panes[0].id,
        data: b"one".to_vec(),
    };
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let local = app.machines.generation;
    app.choose_machine(id, None, None, None);
    let remote = app.machines.generation;
    let (tx, rx) = channel();
    app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.handle_daemon_event(UiEvent::Connected);
    assert!(app.send_command(input()));
    app.choose_machine(Uuid::nil(), None, None, None);
    assert_eq!(app.machines.generation, local);
    app.route_machine_event(remote, UiEvent::Disconnected);
    assert!(app.send_command(input()));
    app.choose_machine(id, None, None, None);
    assert!(!app.send_command(input()));
    app.route_machine_event(remote, UiEvent::Connected);
    let sent = |cmd: &UiCommand| matches!(cmd, UiCommand::SendInput { .. });
    assert_eq!(rx.try_iter().filter(sent).count(), 1);
    assert_eq!(w.commands.try_iter().filter(sent).count(), 1);
}

#[test]
fn phase_14_host_reused_identity() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let ws = workspace("Same");
    app.choose_machine(id, None, None, None);
    let old = app.machines.generation;
    app.handle_daemon_event(UiEvent::Connected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let connection = app.machine_rows()[1].connection;
    app.choose_machine(Uuid::nil(), None, None, None);
    assert_eq!(app.machine_rows()[1].connection, connection);
    let path = app.machines.profile.with_extension("hosts.json");
    let valid = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, valid.replace("ssh://build", "ssh://other")).unwrap();
    assert!(app.reload_machines());
    app.choose_machine(id, None, None, None);
    assert_ne!(app.machines.generation, old);
    app.handle_daemon_event(UiEvent::Connected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.route_machine_event(old, UiEvent::WorkspacesLoaded(vec![]));
    assert_eq!(app.state.active_workspace_id, Some(ws.id));
    app.choose_machine(id, connection, Some(ws.id), Some(ws.panes[2].id));
    assert_ne!(app.state.focused_pane_id(), Some(ws.panes[2].id));
}

#[test]
fn phase_14_live_rail_rejects_late_replies_and_closes_only_one_host() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let mut ws = workspace("Local project");
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let local = app.machines.generation;
    app.choose_machine(id, None, None, None);
    let remote = app.machines.generation;
    let first = Uuid::new_v4();
    app.begin_machine_connection(remote, first);
    app.route_machine_event(first, UiEvent::Connected);
    app.choose_machine(Uuid::nil(), None, None, None);
    ws.name = "Remote project".into();
    app.route_machine_event(first, UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert_eq!(app.state.workspaces[0].name, "Local project");
    let target = app
        .state
        .machine_rail
        .iter()
        .find_map(|(_, target)| target.filter(|t| t.workspace == Some(ws.id)))
        .unwrap();
    assert_eq!(target.machine, id);
    app.route_machine_event(first, UiEvent::Disconnected);
    let second = Uuid::new_v4();
    app.begin_machine_connection(remote, second);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    app.bind_machine_queue(second, tx);
    app.route_machine_event(second, UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.route_machine_event(second, UiEvent::Connected);
    app.route_machine_event(first, UiEvent::WorkspacesLoaded(vec![]));
    app.choose_machine(id, Some(target.connection), target.workspace, None);
    assert_eq!(app.machines.generation, local);
    app.state.set_zoomed(false);
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    app.pointer.painted_machines = app.layout_for(metrics).machine_rail_targets();
    let rect = app
        .pointer
        .painted_machines
        .iter()
        .find(|(_, item)| item.workspace == Some(ws.id))
        .unwrap()
        .0;
    app.handle_cursor_moved(rect.x + rect.width / 2., rect.y + rect.height / 2.);
    app.click_at(metrics);
    assert_eq!(app.state.workspaces[0].name, "Remote project");
    assert_eq!(app.machines.generation, remote);
    app.close_machine(id, remote).unwrap();
    assert!(rx.is_closed());
    assert_eq!(app.machines.generation, local);
    assert!(app.state.machine_rail.is_empty());
    assert!(app.close_machine(id, remote).is_err());
    app.route_machine_event(second, UiEvent::Disconnected);
    assert_eq!(app.state.connection, ConnectionState::Connected);
}

#[test]
fn phase_14_held_enter_stays_consumed_until_release_on_live_host() {
    use winit::keyboard::KeyCode;
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let ws = workspace("Same");
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.choose_machine(id, None, None, None);
    app.handle_daemon_event(UiEvent::Connected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    app.set_terminal_font_preference(19.);
    app.toggle_standard_theme();
    app.set_default_agent_preference(AgentPreset::Shell);
    let theme = app.theme_preference;
    app.open_machines();
    app.state.set_palette_query("Local · Connected".into());
    let enter = KeyCode::Enter.into();
    let key = Key::Named(NamedKey::Enter);
    app.key_pressed(enter, &key, None, false);
    assert!(app.machine_rows()[0].active);
    assert_eq!(app.theme_preference, theme);
    assert_eq!(app.ui_config.font_size, 19.);
    assert_eq!(app.ui_config.default_agent, AgentPreset::Shell);
    assert_eq!(
        *app.bridge_default_agent.lock().unwrap(),
        AgentPreset::Shell
    );
    app.key_pressed(enter, &key, None, true);
    let sent = |cmd: &UiCommand| matches!(cmd, UiCommand::SendInput { .. });
    assert!(!w.commands.try_iter().any(|cmd| sent(&cmd)));
    app.key_repeats.release(enter);
    app.key_pressed(enter, &key, None, false);
    assert_eq!(w.commands.try_iter().filter(sent).count(), 1);
}

#[test]
fn phase_14_accessibility_never_reuses_live_machine_controls() {
    use accesskit::{Action, ActionRequest, TreeId};
    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let ws = workspace("Same");
    let paint = |app: &mut DaedalusApp| {
        app.state.test_workspaces.insert(ws.id);
        let tree =
            accessibility::workbench_tree(&app.state, 900., 600., 1., &mut app.terminal_controls);
        let node = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Run tests"))
            .unwrap()
            .0;
        app.last_accessibility_tree = Some(tree);
        ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: node,
            action: Action::Click,
            data: None,
        }
    };
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let local = paint(app);
    app.choose_machine(id, None, None, None);
    app.handle_daemon_event(UiEvent::Connected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    let remote = paint(app);
    assert_eq!(
        accessibility::action(&app.state, &local, &app.terminal_controls),
        None
    );
    assert_eq!(
        accessibility::action(&app.state, &remote, &app.terminal_controls),
        Some(UiAction::RunTests)
    );
    app.choose_machine(Uuid::nil(), None, None, None);
    assert!(app.last_accessibility_tree.is_none());
    let current = paint(app);
    for stale in [local, remote] {
        assert_eq!(
            accessibility::action(&app.state, &stale, &app.terminal_controls),
            None
        );
    }
    assert_eq!(
        accessibility::action(&app.state, &current, &app.terminal_controls),
        Some(UiAction::RunTests)
    );
}

#[test]
fn held_terminal_keys_and_compositions_do_not_cross_machine_or_connection_changes() {
    use winit::event::Ime;
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let app = &mut w.app;
    let id = add(app);
    let ws = workspace("Same");
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    app.choose_machine(id, None, None, None);
    let (tx, remote) = channel();
    app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
    app.handle_daemon_event(UiEvent::Connected);
    app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));

    let enter = KeyCode::Enter.into();
    let key = Key::Named(NamedKey::Enter);
    let input = |cmd: &UiCommand| {
        matches!(
            cmd,
            UiCommand::SendInput { .. } | UiCommand::SendTerminalText { .. }
        )
    };
    for reconnect in [false, true] {
        app.key_pressed(enter, &key, None, false);
        app.key_pressed(enter, &key, None, true);
        app.handle_ime(Ime::Preedit("a".into(), None));
        if reconnect {
            assert_eq!(w.commands.try_iter().filter(input).count(), 2);
            app.handle_daemon_event(UiEvent::Disconnected);
            app.handle_daemon_event(UiEvent::Connected);
            app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws.clone()]));
        } else {
            assert_eq!(remote.try_iter().filter(input).count(), 2);
            app.choose_machine(Uuid::nil(), None, None, None);
        }
        app.key_pressed(enter, &key, None, true);
        app.handle_ime(Ime::Preedit("ab".into(), None));
        app.handle_ime(Ime::Preedit(String::new(), None));
        app.handle_ime(Ime::Commit("旧".into()));
        assert!(!w.commands.try_iter().any(|cmd| input(&cmd)));
        assert!(!remote.try_iter().any(|cmd| input(&cmd)));
        app.key_repeats.release(enter);
        app.handle_ime(Ime::Preedit("c".into(), None));
        app.handle_ime(Ime::Preedit(String::new(), None));
        app.handle_ime(Ime::Commit("新".into()));
        assert!(w.commands.try_iter().any(|cmd| matches!(cmd,
            UiCommand::SendTerminalText { text, .. } if text == "新")));
    }
}
