use std::process::Command;

fn cli(dir: &tempfile::TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
    cmd.env("DAEDALUS_CONFIG", dir.path().join("config.toml"))
        .env("DAEDALUS_SOCKET", dir.path().join("unused.sock"))
        .env("DAEDALUS_AUTH_TOKEN", "secret-local")
        .env("DAEDALUS_HOST_TOKEN_LAB", "secret-remote");
    cmd
}

fn success(dir: &tempfile::TempDir, args: &[&str]) -> String {
    let out = cli(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!format!("{out:?}").contains("secret-"));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn offline_host_commands_are_profile_local_and_store_only_token_references() {
    let dir = tempfile::tempdir().unwrap();
    success(
        &dir,
        &[
            "host",
            "add",
            "Lab",
            "ssh://worker",
            "--token-env",
            "DAEDALUS_HOST_TOKEN_LAB",
        ],
    );
    assert!(
        !std::fs::read_to_string(dir.path().join("config.hosts.json"))
            .unwrap()
            .contains("secret-")
    );
    let list = || {
        serde_json::from_str::<serde_json::Value>(&success(&dir, &["host", "list", "--json"]))
            .unwrap()
    };
    let before = list();
    assert_eq!(before[0]["enabled"], true);
    assert_eq!(before[0]["token_env"], "DAEDALUS_HOST_TOKEN_LAB");
    assert_eq!(
        success(
            &dir,
            &[
                "--config",
                dir.path().join("other.toml").to_str().unwrap(),
                "host",
                "list"
            ]
        ),
        ""
    );
    success(&dir, &["host", "rename", "lab", "Remote"]);
    success(&dir, &["host", "disable", "Remote"]);
    let after = list();
    assert_eq!(before[0]["id"], after[0]["id"]);
    assert_eq!(after[0]["enabled"], false);
    success(&dir, &["host", "enable", "Remote"]);
    assert_eq!(list()[0]["enabled"], true);
    for args in [["host", "test", "Remote"], ["--host", "Remote", "ping"]] {
        let out = cli(&dir)
            .env_remove("DAEDALUS_HOST_TOKEN_LAB")
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("missing host token"));
    }
    success(&dir, &["host", "remove", "Remote"]);
    assert_eq!(list(), serde_json::json!([]));
    let out = cli(&dir)
        .args(["--host", "Remote", "ping"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown saved host"));
}

#[cfg(unix)]
#[test]
fn explicit_connections_use_only_the_selected_hosts_credentials() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let ssh = dir.path().join("ssh");
    std::fs::write(
        &ssh,
        r#"#!/bin/sh
set -eu
if [ "${EXPECT_FRESH_LOGIN:-}" = yes ]; then
    [ "$1" = "-o" ] && [ "$2" = "BatchMode=yes" ] || exit 1
    [ "$3" = "-S" ] && [ "$4" = "none" ] || exit 1
fi
if [ -n "${MOCK_FAILURE:-}" ]; then
    echo "$MOCK_FAILURE secret-remote" >&2
    exit 255
fi
while [ "$1" != "-L" ]; do shift; done
export MOCK_SSH_FORWARD="$2" MOCK_SSH_ALIAS="$4"
exec "$TEST_BINARY" --exact fake_ssh --nocapture
"#,
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = dir.path().join("ssh.config");
    std::fs::write(&config, "Host offline").unwrap();
    success(&dir, &["host", "import", config.to_str().unwrap()]);
    assert!(success(&dir, &["host", "list"]).contains("disabled"));
    success(
        &dir,
        &[
            "host",
            "add",
            "Lab",
            "ssh://worker",
            "--token-env",
            "DAEDALUS_HOST_TOKEN_LAB",
        ],
    );
    for (failure, message) in [
        (
            "Permission denied (publickey)",
            "SSH login required. Verify the host key and sign in with ssh -- worker",
        ),
        ("Could not resolve hostname", "Host unreachable"),
    ] {
        let out = cli(&dir)
            .env("PATH", dir.path())
            .env("EXPECT_FRESH_LOGIN", "yes")
            .env("MOCK_FAILURE", failure)
            .args(["host", "test", "Lab"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            error.contains(message) && !error.contains("secret-"),
            "{error}"
        );
    }
    for args in [["--host", "offline", "ping"], ["host", "test", "Lab"]] {
        let out = cli(&dir)
            .env("PATH", dir.path())
            .env(
                "EXPECT_FRESH_LOGIN",
                if args[0] == "host" { "yes" } else { "no" },
            )
            .env("TEST_BINARY", std::env::current_exe().unwrap())
            .env("DAEDALUS_HOST_TOKEN_OTHER", "secret-other")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("daedalusd vmock"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn fake_ssh() {
    use daedalus_proto::{
        ClientMessage, PongInfo, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
    };
    let Ok(forward) = std::env::var("MOCK_SSH_FORWARD") else {
        return;
    };
    for key in [
        "DAEDALUS_AUTH_TOKEN",
        "DAEDALUS_HOST_TOKEN_LAB",
        "DAEDALUS_HOST_TOKEN_OTHER",
    ] {
        assert!(std::env::var_os(key).is_none());
    }
    let alias = std::env::var("MOCK_SSH_ALIAS").unwrap();
    let port: u16 = forward.split(':').nth(1).unwrap().parse().unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    // Discard the readiness probe before accepting the actual client.
    drop(listener.accept().await.unwrap());
    let (mut stream, _) = listener.accept().await.unwrap();
    if alias == "worker" {
        let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert!(
            matches!(req.payload, ClientMessage::Authenticate{ token } if token == "secret-remote")
        );
        write_frame(
            &mut stream,
            &ServerMessage::Response {
                id: req.id,
                result: Ok(ResponsePayload::Ok),
            },
        )
        .await
        .unwrap();
    } else {
        assert_eq!(alias, "offline");
    }
    let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
    assert_eq!(req.payload, ClientMessage::Ping);
    let pong = PongInfo {
        version: "mock".into(),
        daemon_epoch: Some(uuid::Uuid::from_u128(1)),
        jobs_supported: true,
        ..Default::default()
    };
    write_frame(
        &mut stream,
        &ServerMessage::Response {
            id: req.id,
            result: Ok(ResponsePayload::Pong(pong)),
        },
    )
    .await
    .unwrap();

    if let Ok(root) = std::env::var("JOB_FIXTURE") {
        use daedalus_proto::{JobKey, JobPage, JobRequest, PaneId};
        let root = std::path::Path::new(&root);
        let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
        let reply = match req.payload {
            ClientMessage::Job(JobRequest::Run { .. }) => ResponsePayload::JobStarted(JobKey {
                instance: uuid::Uuid::from_u128(1),
                job: uuid::Uuid::new_v4(),
                pane: PaneId::new(),
            }),
            ClientMessage::Job(JobRequest::Read { .. }) => {
                std::fs::write(root.join("waiting"), "").unwrap();
                while !root.join("release").exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                ResponsePayload::JobPage(JobPage {
                    next: 0,
                    bytes: vec![],
                    truncated: false,
                    turn: 0,
                    exit: Some(Some(0)),
                })
            }
            other => panic!("{other:?}"),
        };
        write_frame(
            &mut stream,
            &ServerMessage::Response {
                id: req.id,
                result: Ok(reply),
            },
        )
        .await
        .unwrap();
    }
    // A real SSH tunnel stays alive until the client tears it down. Exiting
    // here races that cleanup and can interrupt the test process's exit hooks.
    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
}

#[test]
fn ambient_agent_identity_is_rejected_before_selecting_another_daemon() {
    let dir = tempfile::tempdir().unwrap();
    for (target, diagnostic) in [
        (
            "--host",
            "agent --host requires a shell without DAEDALUS_PANE_ID or DAEDALUS_WORKSPACE_ID",
        ),
        ("--server", "agent --server requires an unscoped shell"),
    ] {
        for var in ["DAEDALUS_PANE_ID", "DAEDALUS_WORKSPACE_ID"] {
            for action in ["join", "next", "helpers", "board"] {
                let out = cli(&dir)
                    .env_remove("DAEDALUS_PANE_ID")
                    .env_remove("DAEDALUS_WORKSPACE_ID")
                    .env(var, uuid::Uuid::new_v4().to_string())
                    .args([target, "Build", "agent", action])
                    .output()
                    .unwrap();
                assert!(!out.status.success());
                assert!(
                    String::from_utf8_lossy(&out.stderr).contains(diagnostic),
                    "{out:?}"
                );
            }
        }
    }
}

#[test]
fn explicit_auth_does_not_override_inherited_agent_scope_for_named_servers() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["server", "list"][..],
        &["--server", "blue", "ping"],
        &["--host", "lab", "server", "connect", "blue"],
        &["server", "relay", "blue"],
    ] {
        let out = cli(&dir)
            .env("DAEDALUS_AUTH_TOKEN", "dagent.fixture")
            .args(["--auth-token", "unrelated"])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("unscoped shell"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn named_server_uses_one_scrubbed_ssh_session_for_authentication_and_rpc() {
    use daedalus_proto::{
        ClientMessage, PongInfo, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
    };
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    success(&dir, &["host", "add", "Lab", "ssh://worker"]);
    let ssh = dir.path().join("ssh");
    std::fs::write(&ssh, r#"#!/bin/sh
set -eu
[ "$*" = "-T -o BatchMode=yes -o ConnectTimeout=10 -- worker daedalus-ctl server relay blue" ]
[ -z "${DAEDALUS_AUTH_TOKEN:-}${DAEDALUS_HUMAN_TOKEN:-}${DAEDALUS_AUTOMATION_TOKEN:-}${DAEDALUS_HOST_TOKEN_LAB:-}" ]
echo used >> "$XDG_RUNTIME_DIR/logins"
exec "$REMOTE_CLI" server relay blue
"#).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("daedalus");
    let server = root.join("server-blue");
    std::fs::create_dir_all(&server).unwrap();
    for path in [&root, &server] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let credential = uuid::Uuid::new_v4().to_string();
    std::fs::write(server.join("token"), &credential).unwrap();
    let listener = tokio::net::UnixListener::bind(server.join("rpc.sock")).unwrap();
    let mut command = tokio::process::Command::from(cli(&dir));
    command
        .env("PATH", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("REMOTE_CLI", env!("CARGO_BIN_EXE_daedalus-ctl"))
        .env("DAEDALUS_HUMAN_TOKEN", "secret-human")
        .env("DAEDALUS_AUTOMATION_TOKEN", "secret-automation")
        .args(["--host", "Lab", "--server", "blue", "ping"])
        .kill_on_drop(true);
    let daemon = async {
        let (mut stream, _) = listener.accept().await.unwrap();
        for id in 1..=3 {
            let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
            assert_eq!(req.id, id);
            let payload = if id == 1 {
                assert!(
                    matches!(req.payload, ClientMessage::Authenticate{ token } if token == credential)
                );
                ResponsePayload::Ok
            } else {
                assert_eq!(req.payload, ClientMessage::Ping);
                ResponsePayload::Pong(PongInfo {
                    version: "mock".into(),
                    ..Default::default()
                })
            };
            write_frame(
                &mut stream,
                &ServerMessage::Response {
                    id,
                    result: Ok(payload),
                },
            )
            .await
            .unwrap();
        }
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(command.output(), daemon)
    })
    .await
    .unwrap();
    let out = result.unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("daedalusd vmock"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains(&credential));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("logins")).unwrap(),
        "used\n"
    );
}

#[cfg(unix)]
#[test]
fn host_rename_pending_wait() {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ssh = root.join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
echo "$*" >> "$JOB_FIXTURE/logins"
while [ "$#" -gt 0 ] && [ "$1" != "-L" ]; do shift; done
[ "$4" = worker ] || exit 1
export MOCK_SSH_FORWARD="$2" MOCK_SSH_ALIAS="$4"
exec "$TEST_BINARY" --exact fake_ssh --nocapture
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    success(
        &dir,
        &[
            "host",
            "add",
            "Lab",
            "ssh://worker",
            "--token-env",
            "DAEDALUS_HOST_TOKEN_LAB",
        ],
    );
    let hosts: serde_json::Value =
        serde_json::from_str(&success(&dir, &["host", "list", "--json"])).unwrap();
    let a = hosts[0]["id"].as_str().unwrap();
    let job = |args: &[&str]| {
        let mut cmd = cli(&dir);
        cmd.env("PATH", root)
            .env("JOB_FIXTURE", root)
            .env("TEST_BINARY", std::env::current_exe().unwrap())
            .args(args);
        cmd
    };
    let workspace = uuid::Uuid::new_v4().to_string();
    let launch = || {
        let out = job(&[
            "--host",
            "Lab",
            "job",
            "run",
            &workspace,
            "--background",
            "--",
            "true",
        ])
        .output()
        .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let parent = launch();
    let child = launch();
    let wait_for_read = || {
        for _ in 0..500 {
            if root.join("waiting").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(root.join("waiting").exists());
    };
    let mut wait = job(&[
        "--host",
        "Lab",
        "job",
        "wait",
        &child,
        "--timeout-seconds",
        "8",
    ])
    .spawn()
    .unwrap();
    wait_for_read();
    success(&dir, &["host", "rename", "Lab", "Renamed"]);
    success(&dir, &["host", "add", "Lab", "ssh://other"]);
    fs::write(root.join("release"), "").unwrap();
    assert!(wait.wait().unwrap().success());
    for id in [&parent, &child] {
        assert_eq!(id.split('.').nth(1), Some(a));
        assert!(!id.contains("secret-"));
    }
    fs::remove_file(root.join("release")).unwrap();
    fs::remove_file(root.join("waiting")).unwrap();
    let interrupted = job(&[
        "--host",
        "Renamed",
        "job",
        "wait",
        &child,
        "--timeout-seconds",
        "8",
    ])
    .stderr(std::process::Stdio::piped())
    .spawn()
    .unwrap();
    wait_for_read();
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(interrupted.id() as i32),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let out = interrupted.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(130));
    assert!(!format!("{out:?}").contains("secret-"));
    let hint = String::from_utf8(out.stderr).unwrap();
    let words = shell_words::split(hint.lines().last().unwrap()).unwrap();
    let collect: Vec<_> = words[1..].iter().map(String::as_str).collect();
    assert_eq!(&collect[2..], ["--host-id", a, "job", "collect", &child]);
    fs::write(root.join("release"), "").unwrap();
    assert!(
        job(&collect)
            .env_remove("DAEDALUS_CONFIG")
            .status()
            .unwrap()
            .success()
    );
    let rejected = |args: &[&str]| {
        let out = job(args).output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(!format!("{out:?}").contains("secret-"));
        assert_eq!(
            fs::read_to_string(root.join("logins"))
                .unwrap()
                .lines()
                .count(),
            5
        );
    };
    rejected(&["--host", "Lab", "job", "collect", &child]);
    rejected(&[
        "--host", "Renamed", "--server", "blue", "job", "wait", &child,
    ]);
    let path = root.join("config.hosts.json");
    let book = fs::read_to_string(&path).unwrap();
    fs::write(&path, book.replace("ssh://worker", "ssh://replacement")).unwrap();
    rejected(&collect);
    success(&dir, &["host", "remove", "Renamed"]);
    rejected(&collect);
}
