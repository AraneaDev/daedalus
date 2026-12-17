use super::*;
use crate::host_picker::tests::{fixture, picker, toast};

fn preview() -> Preview {
    Preview {
        name: "build".into(),
        running: false,
        machine: "a".repeat(64),
        digest: "b".repeat(64),
        state_path: "/home/user folder/.local/state/daedalus/server-build/state.json".into(),
    }
}

fn pending(app: &mut DaedalusApp) -> Reply {
    let ticket = Uuid::new_v4();
    app.machines.servers_busy = true;
    app.machine_field(
        "Checking named servers",
        "",
        Choice::CancelServers(ticket),
        "Cancel",
    );
    Reply {
        ticket,
        host: None,
        deleting: false,
        result: Ok(vec![]),
    }
}

#[test]
fn inventory_only_offers_review_for_stopped_servers_and_defaults_to_cancel() {
    let (_root, mut app, host) = fixture();
    let mut reply = pending(&mut app);
    reply.host = Some(host.clone());
    let mut running = preview();
    running.name = "active".into();
    running.running = true;
    running.digest.clear();
    assert!(
        app.review_server(None, running.clone())
            .unwrap_err()
            .contains("Stop")
    );
    reply.result = Ok(vec![running, preview()]);
    app.servers_finished(reply);
    let list = picker(&app);
    assert!(list.search);
    assert!(list.choices[1].label().contains("active · Running"));
    assert!(matches!(
        list.choices[1],
        SessionAction::Machine {
            choice: Choice::Refresh,
            ..
        }
    ));
    assert!(list.choices[2].label().contains("build · Stopped"));
    app.confirm_machine(2);
    let review = picker(&app);
    assert!(!review.search);
    assert_eq!(review.choices[0].label(), "Cancel");
    assert!(review.choices[1].label().contains(&host.endpoint));
    let details: String = review.choices[3..review.choices.len() - 1]
        .iter()
        .map(SessionAction::label)
        .collect();
    assert_eq!(
        details,
        format!("{}{}", preview().machine, preview().state_path)
    );
    assert!(
        matches!(review.choices.last(), Some(SessionAction::Machine {
            choice: Choice::DeleteServer(Some(saved), server), ..
        }) if *saved == host && **server == preview())
    );
    app.confirm_machine(0);
    assert_eq!(picker(&app).title, "Machines");
    assert!(!app.machines.servers_busy);
}

#[test]
fn cancellation_ignores_late_inventory_and_worker_errors_leave_no_delete_action() {
    let (_root, mut app, host) = fixture();
    let mut reply = pending(&mut app);
    reply.result = Err("late".into());
    app.confirm_machine(0);
    assert!(
        app.run_machine_choice(Choice::Servers(Some(host.id)), String::new())
            .unwrap_err()
            .contains("in progress")
    );
    app.servers_finished(reply);
    assert_eq!(picker(&app).title, "Machines");
    assert!(!app.machines.servers_busy);
    assert!(app.state.toast.current.is_none());

    let reply = pending(&mut app);
    app.servers_finished(reply);
    assert_eq!(picker(&app).hint, "No named servers found");
    let mut reply = pending(&mut app);
    let mut invalid = preview();
    invalid.state_path.push('\u{202e}');
    reply.result = Ok(vec![preview(), invalid]);
    app.servers_finished(reply);
    assert!(app.state.action_palette.machine_picker.is_none());
    toast(&app, true, "Invalid server details");

    app.review_server(None, preview()).unwrap();
    let last = picker(&app).choices.len() - 1;
    app.confirm_machine(last);
    toast(&app, true, "event loop unavailable");
    assert!(!app.machines.servers_busy);
}

#[test]
fn deletion_completion_rechecks_machine_without_closing_an_unrelated_picker() {
    let (_root, mut app, mut host) = fixture();
    app.open_machines();
    let complete = |host| Reply {
        ticket: Uuid::new_v4(),
        host: Some(host),
        deleting: true,
        result: Ok(vec![]),
    };
    app.servers_finished(complete(host.clone()));
    toast(&app, false, "state deleted");
    host.endpoint = "ssh://other".into();
    assert!(app.review_server(Some(host.clone()), preview()).is_err());
    app.servers_finished(complete(host));
    toast(&app, true, "Saved machine changed");
    assert_eq!(picker(&app).title, "Machines");
}

#[cfg(unix)]
#[test]
fn ssh_inventory_and_delete_use_the_reviewed_destination_and_receipt() {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        process::Command,
    };

    // Give only this subprocess a private PATH and server directories.
    if std::env::var_os("DAEDALUS_SERVER_FIXTURE").is_none() {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let path = root.path().canonicalize().unwrap();
        let ssh = root.path().join("ssh");
        fs::write(
            &ssh,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > args\n/bin/cat response\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .current_dir(&path)
            .env("DAEDALUS_SERVER_FIXTURE", "1")
            .env("PATH", &path)
            .env("XDG_RUNTIME_DIR", path.join("runtime"))
            .env("XDG_STATE_HOME", path.join("state"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && root.path().join("args").exists(),
            "{output:?}"
        );
        return;
    }
    let root = std::env::current_dir().unwrap();
    assert_eq!(std::env::var_os("PATH").unwrap(), root.as_os_str());
    let (_root, _app, host) = fixture();
    let server = preview();
    fs::write("response", serde_json::to_vec(&[&server]).unwrap()).unwrap();
    let rows = run(Some(&host), None).unwrap();
    assert_eq!(rows, vec![server.clone()]);
    let args = fs::read_to_string("args").unwrap();
    assert!(args.contains("BatchMode=yes"));
    assert!(
        args.ends_with("-p\n2222\n--\ndev@build\ndaedalus-ctl\nserver\nlist\n--json\n"),
        "{args}"
    );
    assert!(run(Some(&host), Some(&rows[0])).unwrap().is_empty());
    assert!(fs::read_to_string("args").unwrap().ends_with(&format!(
        "delete\nbuild\n--machine\n{}\n--confirm\n{}\n",
        server.machine, server.digest
    )));
    fs::write("response", "invalid").unwrap();
    assert!(
        run(Some(&host), None)
            .unwrap_err()
            .contains("named server list")
    );
    fs::remove_file("response").unwrap();
    assert!(
        run(Some(&host), None)
            .unwrap_err()
            .contains("command failed")
    );

    let local = NamedServer::new("local").unwrap();
    assert!(local.runtime_dir().starts_with(root.join("runtime")));
    assert!(local.state_file_path().starts_with(root.join("state")));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(local.runtime_dir())
        .unwrap();
    drop(local.acquire_instance_lock().unwrap());
    fs::write(local.token_path(), Uuid::new_v4().to_string()).unwrap();
    fs::set_permissions(local.token_path(), fs::Permissions::from_mode(0o600)).unwrap();
    let inventory = run(None, None).unwrap();
    assert_eq!(inventory.len(), 1);
    assert!(run(None, Some(&inventory[0])).unwrap().is_empty());
    assert!(!local.token_path().exists());
}
