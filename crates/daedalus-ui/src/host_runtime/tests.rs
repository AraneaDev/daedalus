use super::*;
use crate::host_picker::tests::{fixture, toast};
use daedalus_proto::{WorkspaceInfo, hosts::HostEdit};

fn probe(
    app: &mut DaedalusApp,
    id: Uuid,
    result: Result<Vec<WorkspaceInfo>, String>,
) -> HostSnapshot {
    let ticket = app.fixture_monitor(id);
    app.machines.watches.get_mut(&id).unwrap().testing = true;
    let snapshot = HostSnapshot {
        id,
        connection: Uuid::new_v4(),
        sequence: 1,
        version: Some("1.2.3".into()),
        name: String::new(),
        tasks: Default::default(),
        result,
    };
    app.machine_update(ticket, snapshot.clone());
    snapshot
}

#[test]
fn testing_an_unopened_host_publishes_only_fresh_snapshots() {
    let (_root, mut app, host) = fixture();
    let id = host.id;
    let snapshot = probe(&mut app, id, Ok(vec![]));
    toast(&app, false, "Builder connected · daedalusd v1.2.3");
    let ticket = app.machines.watches[&id].ticket;
    let mut stale = snapshot.clone();
    stale.result = Err("late".into());
    app.machine_update(ticket, stale);
    assert_eq!(app.machine_rows()[1].connection, Some(snapshot.connection));
    probe(&mut app, id, Err("unreachable".into()));
    toast(&app, true, "Builder — unreachable");
    app.machine_update(ticket, snapshot);
    let rows = app.machine_rows();
    assert_eq!(rows[1].error.as_deref(), Some("unreachable"));
    assert!(rows[1].connection.is_none());
    assert!(rows[0].active);
}

#[test]
fn active_and_parked_probes_never_replace_a_live_connection() {
    let (_root, mut app, host) = fixture();
    let id = host.id;
    app.choose_machine(id, None, None, None);
    app.handle_daemon_event(UiEvent::Connected);
    let connection = app.machine_rows()[1].connection.unwrap();
    let generation = app.machines.generation;
    probe(&mut app, id, Ok(vec![]));
    toast(&app, false, "Builder connected · daedalusd v1.2.3");
    assert!(!app.machines.watches.contains_key(&id));
    for edit in [
        HostEdit::Remove { id },
        HostEdit::Enable { id, enabled: false },
        HostEdit::TokenVariable {
            id,
            token_env: None,
        },
    ] {
        assert!(
            app.edit_machine(edit)
                .unwrap_err()
                .contains("Switch machines")
        );
    }
    app.choose_machine(PRIMARY, None, None, None);
    probe(&mut app, id, Err("timeout".into()));
    toast(&app, true, "Builder — timeout");
    assert!(!app.machines.watches.contains_key(&id));
    assert_eq!(app.machine_rows()[1].connection, Some(connection));
    assert!(app.close_machine(id, Uuid::new_v4()).is_err());
    let now = Instant::now();
    let deadline = now + Duration::from_secs(30);
    app.machines
        .parked
        .get_mut(&id)
        .unwrap()
        .state
        .task_views
        .refresh_at = Some(deadline);
    assert_eq!(app.poll_background_machines(now), Some(deadline));
    app.choose_machine(id, Some(connection), None, None);
    assert_eq!(app.machines.generation, generation);
    app.close_machine(id, generation).unwrap();
    assert_eq!(app.machines.active, PRIMARY);
    assert!(!app.machines.parked.contains_key(&id));
}

#[test]
fn conflicting_external_catalog_is_deferred_until_repaired() {
    let (_root, mut app, host) = fixture();
    app.machines
        .add_temporary(r#"{"name":"Lab","argv":["fixture"]}"#)
        .unwrap();
    let profile = app.machines.profile.clone();
    HostBook::edit(
        &profile,
        HostEdit::Rename {
            id: host.id,
            name: "lab".into(),
        },
    )
    .unwrap();
    assert!(!app.reload_machines());
    let rows = app.machine_rows();
    assert!(rows[0].error.as_ref().unwrap().contains("conflicts"));
    assert_eq!(rows[1].name, host.name);
    app.choose_machine(host.id, None, None, None);
    toast(&app, true, "Cannot verify saved machine");
    assert_eq!(app.machines.active, PRIMARY);
    HostBook::edit(
        &profile,
        HostEdit::Rename {
            id: host.id,
            name: "Repaired".into(),
        },
    )
    .unwrap();
    assert!(app.reload_machines());
    let rows = app.machine_rows();
    assert!(rows[0].error.is_none());
    assert_eq!(rows[1].name, "Repaired");
}
