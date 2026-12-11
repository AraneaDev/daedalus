use super::{send_rpc, send_rpc_result, test_supervisor};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, PaneRole, ProtoError, ResponsePayload};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
use std::path::PathBuf;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[tokio::test]
async fn direct_tcp_requires_auth_before_bind() {
    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");
    let endpoint = PathBuf::from("tcp://127.0.0.1:0");
    let result =
        DaemonServer::bind_with_supervisor(endpoint.clone(), runtime.clone(), test_supervisor())
            .await;
    let error = result
        .err()
        .expect("a TCP listener without a token must be rejected");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(!runtime.exists(), "validate before preparing the daemon");

    for token in ["", " \t\r\n\u{2003}"] {
        let result = DaemonServer::bind_with_auth(
            endpoint.clone(),
            runtime.clone(),
            None,
            None,
            test_supervisor(),
            Some(token.to_owned()),
        )
        .await;
        let error = result
            .err()
            .expect("a TCP listener with a blank token must be rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!runtime.exists(), "validate before preparing the daemon");
    }

    let server = DaemonServer::bind_with_auth(
        endpoint.clone(),
        runtime,
        None,
        None,
        test_supervisor(),
        Some("test-token".into()),
    )
    .await
    .unwrap();
    assert_ne!(server.socket_path(), endpoint);
}

#[tokio::test]
async fn external_status_hook_rejects_tcp_before_bind() {
    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");
    let rpc_endpoint = dir.path().join("daedalusd.sock");
    let events_endpoint = PathBuf::from("tcp://127.0.0.1:0");
    let result = DaemonServer::bind_with_events_socket(
        rpc_endpoint,
        runtime.clone(),
        Some(events_endpoint),
        test_supervisor(),
    )
    .await;
    let error = result.err().expect("the status hook requires local IPC");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(!runtime.exists(), "validate before preparing the daemon");
}

#[tokio::test]
async fn local_bind_does_not_require_auth() {
    let dir = TempDir::new().unwrap();
    let endpoint = dir.path().join("daedalusd.sock");
    let server = DaemonServer::bind_with_supervisor(
        endpoint.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut client = IpcStream::connect(&endpoint).await.unwrap();
    assert!(matches!(
        send_rpc(&mut client, 1, ClientMessage::Ping).await,
        ResponsePayload::Pong(_)
    ));
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn tcp_wsl2_bridge_rpc_round_trip() {
    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");
    let ws_dir = dir.path().join("bridge-ws");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let supervisor = test_supervisor();
    let expected_mode = supervisor.isolation_mode().as_str().to_string();

    const TOKEN: &str = "bridge-rpc-token";
    let server = DaemonServer::bind_with_auth(
        PathBuf::from("tcp://127.0.0.1:0"),
        runtime,
        None,
        None,
        supervisor,
        Some(TOKEN.into()),
    )
    .await
    .unwrap();
    let endpoint = server.socket_path();
    let endpoint_str = endpoint.to_string_lossy();
    assert!(
        endpoint_str.starts_with("tcp://127.0.0.1:"),
        "expected resolved tcp://127.0.0.1:<port>, got {endpoint_str}"
    );
    assert_ne!(endpoint_str, "tcp://127.0.0.1:0");

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&endpoint).await.unwrap();
    assert_eq!(
        send_rpc(
            &mut client,
            0,
            ClientMessage::Authenticate {
                token: TOKEN.into()
            }
        )
        .await,
        ResponsePayload::Ok
    );
    match send_rpc(&mut client, 1, ClientMessage::Ping).await {
        ResponsePayload::Pong(daedalus_proto::PongInfo {
            version,
            vt_backend,
            isolation_mode,
            journal_supported,
            inspect_setup_supported,
            ..
        }) => {
            assert!(inspect_setup_supported);
            assert!(journal_supported);
            assert_eq!(version, env!("CARGO_PKG_VERSION"));
            assert!(!vt_backend.is_empty());
            assert_eq!(isolation_mode, expected_mode);
        }
        other => panic!("expected Pong, got {other:?}"),
    }

    std::fs::write(ws_dir.join("Cargo.toml"), "[workspace]").unwrap();
    let ResponsePayload::SetupInspection(inspection) = send_rpc(
        &mut client,
        20,
        ClientMessage::InspectSetup {
            root_dir: ws_dir.clone(),
            executables: vec![],
        },
    )
    .await
    else {
        panic!("expected setup inspection")
    };
    assert!(
        inspection
            .commands
            .contains(&(PaneRole::Runner, vec!["cargo".into(), "test".into()]))
    );
    let ResponsePayload::Workspaces(entries) =
        send_rpc(&mut client, 21, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace list")
    };
    assert!(entries.is_empty(), "inspection must not create a workspace");

    let created = match send_rpc(
        &mut client,
        2,
        ClientMessage::CreateWorkspace {
            name: "wsl2-bridge".to_string(),
            root_dir: ws_dir,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("expected WorkspaceCreated, got {other:?}"),
    };
    assert_eq!(created.name, "wsl2-bridge");
    let ResponsePayload::Activity(baseline) = send_rpc(
        &mut client,
        30,
        ClientMessage::ReadActivity {
            workspace_id: created.id,
            cursor: None,
        },
    )
    .await
    else {
        panic!("expected activity baseline")
    };
    assert_eq!(baseline.workspace_id, created.id);
    assert!(baseline.entries.is_empty());
    assert!(!baseline.gap);

    let listed = match send_rpc(&mut client, 3, ClientMessage::ListWorkspaces).await {
        ResponsePayload::Workspaces(list) => list,
        other => panic!("expected Workspaces, got {other:?}"),
    };
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);

    let ok = send_rpc(
        &mut client,
        4,
        ClientMessage::CloseWorkspace {
            id: created.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    assert_eq!(ok, ResponsePayload::Ok);

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn auth_token_rejects_unauthenticated_and_allows_authenticated_clients() {
    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");

    const TOKEN: &str = " super-secret-token \t";
    let server = DaemonServer::bind_with_auth(
        PathBuf::from("tcp://127.0.0.1:0"),
        runtime,
        None,
        None,
        test_supervisor(),
        Some(TOKEN.into()),
    )
    .await
    .unwrap();
    let endpoint = server.socket_path();

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut c1 = IpcStream::connect(&endpoint).await.unwrap();
    assert!(matches!(
        send_rpc_result(&mut c1, 1, ClientMessage::Ping).await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert!(matches!(
        send_rpc_result(&mut c1, 2, ClientMessage::ListWorkspaces).await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert!(matches!(
        send_rpc_result(
            &mut c1,
            3,
            ClientMessage::Authenticate {
                token: TOKEN.trim().into(),
            },
        )
        .await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert!(matches!(
        send_rpc_result(&mut c1, 4, ClientMessage::Ping).await,
        Err(ProtoError::Unauthorized(_))
    ));

    let auth_ok = send_rpc(
        &mut c1,
        5,
        ClientMessage::Authenticate {
            token: TOKEN.into(),
        },
    )
    .await;
    assert_eq!(auth_ok, ResponsePayload::Ok);

    assert!(matches!(
        send_rpc(&mut c1, 6, ClientMessage::Ping).await,
        ResponsePayload::Pong(_)
    ));
    assert!(matches!(
        send_rpc(&mut c1, 7, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(_)
    ));

    // Auth state is per-connection: a second client must also authenticate.
    let mut c2 = IpcStream::connect(&endpoint).await.unwrap();
    assert!(matches!(
        send_rpc_result(&mut c2, 1, ClientMessage::Ping).await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert_eq!(
        send_rpc(
            &mut c2,
            2,
            ClientMessage::Authenticate {
                token: TOKEN.into()
            },
        )
        .await,
        ResponsePayload::Ok
    );
    assert!(matches!(
        send_rpc(&mut c2, 3, ClientMessage::Ping).await,
        ResponsePayload::Pong(_)
    ));

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn daemon_uses_env_token_without_passing_it_to_panes() {
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("control.sock");
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .arg("--socket")
        .arg(&socket)
        .arg("--events-socket")
        .arg(dir.path().join("events.sock"))
        .arg("--runtime-dir")
        .arg(dir.path().join("runtime"))
        .arg("--state-file")
        .arg(dir.path().join("state.json"))
        .env("DAEDALUS_AUTH_TOKEN", "test-daemon-token")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(stream) = IpcStream::connect(&socket).await {
                break stream;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("daemon startup timed out");
    assert!(matches!(
        send_rpc_result(&mut client, 1, ClientMessage::Ping).await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert_eq!(
        send_rpc(
            &mut client,
            2,
            ClientMessage::Authenticate {
                token: "test-daemon-token".into()
            }
        )
        .await,
        ResponsePayload::Ok
    );
    let ResponsePayload::WorkspaceCreated(ws) = send_rpc(
        &mut client,
        3,
        ClientMessage::CreateWorkspace {
            name: "credential-test".into(),
            root_dir: dir.path().into(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected workspace");
    };
    let marker = dir.path().join("result");
    let command = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"if test "${DAEDALUS_AUTH_TOKEN+x}" = x; then echo present; else echo absent; fi > "$1""#
            .into(),
        "sh".into(),
        marker.to_str().unwrap().into(),
    ];
    send_rpc(
        &mut client,
        4,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(command),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&marker)
                && !text.is_empty()
            {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("pane did not write marker");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(daemon.id().unwrap() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(10), daemon.wait())
        .await
        .expect("daemon should shut down after SIGTERM")
        .unwrap();
    assert!(status.success(), "daemon exited with {status}");
    assert_eq!(result.trim(), "absent");
}
