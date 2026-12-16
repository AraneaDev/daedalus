use super::*;
use crate::{host_picker::machine_choices, host_runtime::MachineRow};
use daedalus_proto::{
    hosts::{HostBook, HostEdit},
    types::{ProgramState, ProgramStatus},
};
use daedalus_ui::state::{MachineChoice, SessionAction};
use uuid::Uuid;

fn submit(app: &mut DaedalusApp, query: &str) {
    app.handle_ui_action(UiAction::CommandPaletteSetQuery(query.to_owned()));
    app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

#[test]
fn machine_picker_profile_actions_work_offline_without_sending_commands() {
    let mut w = Workbench::new();
    let profile = w.root.path().join("config.toml");
    w.app.state.daemon_disconnected();
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    submit(&mut w.app, "machines");
    assert!(w.app.state.action_palette.machine_picker.is_some());
    submit(&mut w.app, "add ssh");
    submit(&mut w.app, "Build");
    submit(&mut w.app, "ssh://dev");
    submit(&mut w.app, "DAEDALUS_HOST_TOKEN_BUILD");
    let book = HostBook::load(&profile).unwrap();
    let host = &book.hosts[0];
    assert_eq!(host.name, "Build");
    assert_eq!(host.token_env.as_deref(), Some("DAEDALUS_HOST_TOKEN_BUILD"));
    submit(&mut w.app, "rename");
    submit(&mut w.app, "Other");
    let renamed = HostBook::load(&profile).unwrap();
    assert_eq!(renamed.hosts[0].name, "Other");
    assert_eq!(renamed.hosts[0].id, host.id);
    submit(&mut w.app, "remove");
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(HostBook::load(&profile).unwrap().hosts.is_empty());
    assert!(w.idle());
}

#[test]
fn machine_picker_import_requires_explicit_review_and_defaults_to_cancel() {
    let mut w = Workbench::new();
    let path = w.root.path().join("config");
    std::fs::write(&path, "Host example\nHost *\n").unwrap();
    w.app.edit_machine(HostEdit::Import { path }).unwrap();
    w.app.open_machines();
    w.app.state.set_palette_query("example".to_owned());
    let actions = w.app.state.action_palette.session_actions.as_ref().unwrap();
    assert!(!actions.is_empty());
    assert!(actions.iter().all(|action| matches!(
        action,
        SessionAction::Machine {
            choice: MachineChoice::Review { .. }
                | MachineChoice::Rename(_)
                | MachineChoice::Remove(_),
            ..
        }
    )));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(!w.app.machine_rows()[1].enabled);
    submit(&mut w.app, "example");
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.machine_rows()[1].enabled);
    assert!(w.app.machine_rows()[0].active);
    assert!(w.idle());
}

#[test]
fn machine_picker_prioritizes_pins_and_attention_across_duplicate_ids() {
    let mut ws = workspace("shared");
    ws.panes[0].pinned = true;
    for (pane, state) in ws.panes[1..]
        .iter_mut()
        .zip([ProgramState::Blocked, ProgramState::Done])
    {
        pane.program_status = Some(ProgramStatus { state, revision: 1 });
    }
    let host = |name: &str| MachineRow {
        id: Uuid::new_v4(),
        name: name.into(),
        endpoint: format!("ssh://{name}"),
        open_generation: None,
        primary: false,
        temporary: false,
        active: false,
        enabled: true,
        connection: Some(Uuid::new_v4()),
        error: None,
        workspaces: vec![ws.clone()],
    };
    let second = host("second");
    let id = second.id;
    let connection = second.connection;
    let rows = machine_choices(vec![host("first"), second]);
    for (index, status) in ["Pinned", "Blocked", "Done"].iter().enumerate() {
        assert!(rows[index].label().starts_with(status));
        let item = &rows[index + 3];
        assert!(item.label().contains("second / shared"));
        assert!(item.label().contains(&ws.panes[index].id.to_string()));
        assert!(
            matches!(item, SessionAction::Machine { choice, .. } if *choice == MachineChoice::Open{ id,connection,workspace:Some(ws.id),pane:Some(ws.panes[index].id) })
        );
    }
    let mut offline = host("offline");
    offline.error = Some("Connection failed".into());
    offline.connection = None;
    let rows = machine_choices(vec![offline]);
    assert!(rows[0].label().contains("offline · Connection failed"));
    assert!(!rows.iter().any(|r| r.label().contains("shared")));
}

#[test]
fn machine_picker_filters_by_full_pane_id_then_focuses_that_terminal() {
    let mut w = Workbench::new();
    let ws = workspace("App");
    let pane = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    submit(&mut w.app, "hosts");
    assert!(w.app.state.action_palette.machine_picker.is_some());
    w.app
        .handle_ui_action(UiAction::CommandPaletteText(pane.to_string()));
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert!(w.app.state.action_palette.machine_picker.is_none());
}

#[test]
fn temporary_profiles_open_only_by_choice_and_never_edit_the_ssh_catalog() {
    let mut w = Workbench::new();
    w.app
        .edit_machine(HostEdit::Add {
            name: "Saved".into(),
            endpoint: "ssh://example".into(),
            token_env: None,
        })
        .unwrap();
    let path = w.root.path().join("config.hosts.json");
    let before = std::fs::read(&path).unwrap();
    let spec = r#"{"name":"Sandbox","argv":["fixture","opaque argument"]}"#;
    w.app.machines.add_temporary(spec).unwrap();
    assert!(w.app.machines.add_temporary(spec).is_err());
    assert!(
        w.app
            .edit_machine(HostEdit::Add {
                name: "sandbox".into(),
                endpoint: "ssh://other".into(),
                token_env: None,
            })
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(
        w.app
            .machines
            .add_temporary(r#"{"name":"saved","argv":["fixture"]}"#)
            .is_err()
    );
    let rows = w.app.machine_rows();
    let temp = rows.iter().find(|r| r.temporary).unwrap();
    let id = temp.id;
    assert!(temp.open_generation.is_none());
    let choices = machine_choices(rows);
    assert_eq!(
        choices
            .iter()
            .filter(|c| c.label().contains("Sandbox"))
            .count(),
        1
    );
    assert!(
        !choices
            .iter()
            .any(|c| c.label().contains("opaque argument"))
    );
    w.app.open_machines();
    submit(&mut w.app, "Sandbox");
    assert!(
        w.app
            .config
            .socket_path
            .to_string_lossy()
            .starts_with("temporary://")
    );
    assert!(!w.app.config.auto_spawn_daemon);
    let generation = w.app.machines.generation;
    w.app.choose_machine(Uuid::nil(), None, None, None);
    w.app.close_machine(id, generation).unwrap();
    assert!(
        w.app
            .machine_rows()
            .iter()
            .any(|h| h.id == id && h.open_generation.is_none())
    );
    w.app.shutdown_machines();
    assert!(!w.app.machine_rows().iter().any(|r| r.temporary));
    assert_eq!(before, std::fs::read(path).unwrap());
}

#[test]
fn ssh_package_requires_review_and_refreshes_only_the_verified_machine() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let key = "DAEDALUS_HOST_TOKEN_BUILD";
    for name in ["build", "other"] {
        app.edit_machine(HostEdit::Add {
            name: name.into(),
            endpoint: format!("ssh://{name}"),
            token_env: Some(key.into()),
        })
        .unwrap();
    }
    let id = app.machine_rows()[1].id;
    assert!(app.machines.package_host(id).unwrap_err().contains(key));
    app.machines.tokens.insert(key.into(), "fixture".into());
    let host = app.machines.package_host(id).unwrap();
    let ticket = Uuid::new_v4();
    let package = format!("absent amd64 {} {} batch", "a".repeat(64), "b".repeat(64));
    let unexpected = |_: &mut DaedalusApp, _: Uuid| -> Result<(), String> {
        panic!("unconfirmed or failed operation refreshed a host")
    };
    app.package_finished(
        ticket,
        host.clone(),
        false,
        Ok(package.clone()),
        None,
        unexpected,
    );
    assert!(app.state.action_palette.machine_picker.is_none());
    app.open_machines();
    app.state
        .action_palette
        .machine_picker
        .as_mut()
        .unwrap()
        .choices = vec![SessionAction::Machine {
        choice: MachineChoice::CancelProbe(ticket),
        label: "Cancel".into(),
    }];
    app.package_finished(ticket, host.clone(), false, Ok(package), None, unexpected);
    let picker = app.state.action_palette.machine_picker.as_ref().unwrap();
    assert!(matches!(
        picker.choices[0],
        SessionAction::Machine {
            choice: MachineChoice::Refresh,
            ..
        }
    ));
    assert!(
        matches!(picker.choices.last(),Some(SessionAction::Machine{choice:MachineChoice::ApplyPackage(h,_),..}) if h==&host)
    );
    app.confirm_machine(0);
    assert!(!app.machines.package_busy);
    app.package_finished(
        ticket,
        host.clone(),
        true,
        Err("failed upgrade".into()),
        None,
        unexpected,
    );
    let mut probes = vec![];
    app.package_finished(
        ticket,
        host.clone(),
        true,
        Ok("installed".into()),
        None,
        |_, id| {
            probes.push(id);
            Ok(())
        },
    );
    assert_eq!(probes, vec![host.id]);
    app.edit_machine(HostEdit::Enable { id, enabled: false })
        .unwrap();
    app.package_finished(ticket, host, true, Ok("installed".into()), None, unexpected);
    assert!(app.machine_rows()[0].active);
    assert!(w.idle());
}
