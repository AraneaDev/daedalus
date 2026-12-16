#![cfg(target_os = "linux")]

use daedalus_proto::NamedServer;
use daedalusd::{server::DaemonServer, supervisor::Supervisor};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::Command,
    time::Duration,
};
use uuid::Uuid;

// Cargo builds the daemon library, but not its executable, for a CLI-only test.
// Run the real server in a subprocess so every XDG path is private to this test.
#[tokio::test]
#[ignore = "launched by the temporary server executable"]
async fn serve_named() {
    let Some(launch) = std::env::var_os("TEST_LAUNCH") else {
        return;
    };
    let launch: Uuid = launch.to_str().unwrap().parse().unwrap();
    let server = NamedServer::new("blue").unwrap();
    let runtime = server.runtime_dir();
    assert_eq!(
        runtime,
        std::env::current_dir()
            .unwrap()
            .join("daedalus/server-blue")
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&runtime)
        .unwrap();
    let _lock = server.acquire_instance_lock().unwrap();
    let token = Uuid::new_v4().to_string();
    fs::write(server.token_path(), &token).unwrap();
    fs::write(runtime.join("instance"), launch.to_string()).unwrap();
    let mut daemon = DaemonServer::bind_with_auth(
        server.socket_path(),
        runtime,
        None,
        Some(server.state_file_path()),
        Supervisor::detect(),
        Some(token),
    )
    .await
    .unwrap();
    let stop = server.stop_path(launch);
    daemon.configure_named_owner(server).unwrap();
    daemon
        .serve(async {
            // Bound the lifetime even if the invoking test panics before stop.
            for _ in 0..4800 {
                if stop.exists() || !stop.parent().unwrap().exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
}

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn named_server_authenticates_rotates_and_deletes_only_after_review() {
    // A short, trusted Linux runtime path leaves room for the Unix socket.
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path();
    let bin = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let cli = bin.path().join("daedalus-ctl");
    fs::copy(env!("CARGO_BIN_EXE_daedalus-ctl"), &cli).unwrap();
    executable(
        &bin.path().join("daedalusd"),
        r#"#!/bin/sh
[ "$1 $2 $3" = "--server blue --server-instance" ] || exit 1
umask 077
export TEST_LAUNCH="$4"
exec "$TEST_BINARY" --ignored --exact serve_named
"#,
    );
    // Stand in for SSH locally. Only the fixed test host may reach the CLI.
    executable(
        &bin.path().join("ssh"),
        r#"#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do shift; done
[ "$2 $3 $4" = "box daedalus-ctl server" ] || exit 1
shift 2
exec "$@"
"#,
    );
    let run = |args: &[&str], success: bool| {
        let mut cmd = Command::new(&cli);
        cmd.env_clear()
            .current_dir(dir)
            .env("HOME", dir)
            .env("XDG_RUNTIME_DIR", dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("DAEDALUS_CONFIG", dir.join("config.toml"))
            .env("PATH", bin.path())
            .env("TOKIO_WORKER_THREADS", "2")
            .env("TEST_BINARY", std::env::current_exe().unwrap());
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        let output = cmd.args(args).output().unwrap();
        assert_eq!(output.status.success(), success, "{args:?} {output:?}");
        String::from_utf8(if success {
            output.stdout
        } else {
            output.stderr
        })
        .unwrap()
    };
    let ok = |args: &[&str]| run(args, true);
    let fail = |args: &[&str]| run(args, false);
    let runtime = dir.join("daedalus/server-blue");
    let owner = runtime.join("owner.token");
    assert_eq!(ok(&["server", "list", "--json"]).trim(), "[]");
    assert!(fail(&["server", "create", "invalid"]).contains("exited during startup"));
    assert!(ok(&["server", "create", "blue"]).contains("blue started"));
    assert!(fail(&["server", "create", "blue"]).contains("already running"));
    assert!(ok(&["server", "connect", "blue"]).contains("blue daedalusd v"));
    assert!(ok(&["server", "list"]).contains("blue\trunning"));
    assert!(fail(&["server", "delete", "blue"]).contains("stop the server"));
    fail(&["--server", "blue", "--owner", "ping"]);
    fail(&["server", "rotate-owner", "blue"]);
    ok(&["server", "provision-owner", "blue"]);
    let first = fs::read(&owner).unwrap();
    fail(&["server", "provision-owner", "blue"]);
    assert!(fs::read(&owner).unwrap() == first);
    ok(&["--server", "blue", "--owner", "ping"]);
    ok(&["host", "add", "lab", "ssh://box"]);
    assert!(ok(&["--host", "lab", "server", "list"]).contains("blue\trunning"));
    ok(&["--host", "lab", "server", "rotate-owner", "blue"]);
    assert!(fs::read(&owner).unwrap() != first);
    for mode in ["relay", "relay-owner"] {
        assert!(
            fail(&["--host", "lab", "server", mode, "blue"]).contains("local operation required")
        );
    }
    for args in [
        &["--host", "lab", "--server", "blue", "ping"][..],
        &["--host", "lab", "--server", "blue", "--owner", "ping"],
    ] {
        assert!(ok(args).contains("daedalusd v"));
    }
    ok(&["server", "stop", "blue"]);
    fail(&["server", "connect", "blue"]);
    assert!(ok(&["server", "list"]).contains("blue\tstopped"));
    let list = ok(&["server", "list", "--json"]);
    let entries: serde_json::Value = serde_json::from_str(&list).unwrap();
    let machine = entries[0]["machine"].as_str().unwrap();
    let digest = entries[0]["digest"].as_str().unwrap();
    assert!(
        ok(&["server", "delete", "blue"])
            .contains(&format!("--machine {machine} --confirm {digest}"))
    );
    let delete = |review: &str, success| {
        run(
            &[
                "server",
                "delete",
                "blue",
                "--machine",
                machine,
                "--confirm",
                review,
            ],
            success,
        )
    };
    assert!(delete(&"0".repeat(64), false).contains("review changed"));
    assert!(owner.exists());
    assert!(delete(digest, true).contains("blue deleted"));
    assert!(!owner.exists());
    assert!(!runtime.join("token").exists());
    assert_eq!(ok(&["server", "list", "--json"]).trim(), "[]");
}
