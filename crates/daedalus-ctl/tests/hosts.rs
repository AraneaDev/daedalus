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
}

#[test]
fn ambient_agent_identity_is_rejected_before_selecting_another_daemon() {
    let dir = tempfile::tempdir().unwrap();
    for var in ["DAEDALUS_PANE_ID", "DAEDALUS_WORKSPACE_ID"] {
        for action in ["join", "next", "helpers", "board"] {
            let out = cli(&dir)
                .env_remove("DAEDALUS_PANE_ID")
                .env_remove("DAEDALUS_WORKSPACE_ID")
                .env(var, uuid::Uuid::new_v4().to_string())
                .args(["--host", "Build", "agent", action])
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("agent --host requires a shell"),
                "{out:?}"
            );
        }
    }
}
