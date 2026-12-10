use super::{send_rpc, test_supervisor};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, PaneRole, ResponsePayload};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[cfg(unix)]
#[tokio::test]
async fn daemon_rejects_a_state_file_that_overlaps_an_ipc_endpoint() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let storage = dir.path().join("storage");
    std::fs::create_dir(&storage).unwrap();
    std::fs::set_permissions(&storage, std::fs::Permissions::from_mode(0o750)).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&storage, &alias).unwrap();
    let state = storage.join("state.json");
    for (socket, events) in [
        (state.clone(), None),
        (dir.path().join("rpc.sock"), Some(alias.join("state.json"))),
        (dir.path().join("not-created/../storage/state.json"), None),
    ] {
        let error = DaemonServer::bind_with_options(
            socket.clone(),
            dir.path().join("runtime"),
            events,
            Some(state.clone()),
            test_supervisor(),
        )
        .await
        .err()
        .expect("overlapping paths must fail before binding");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::InvalidInput,
            "unexpected error for socket path {}: {error}",
            socket.display()
        );
        assert!(!state.exists());
        assert!(!socket.exists());
        assert_eq!(
            std::fs::metadata(&storage).unwrap().permissions().mode() & 0o777,
            0o750
        );
    }
}

#[tokio::test]
async fn daemon_preserves_state_at_a_generated_shell_asset_path() {
    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");
    let state = runtime.join("shell/bash-init.sh");
    let snapshot = br#"{"version":1,"workspaces":[]}"#;
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    std::fs::write(&state, snapshot).unwrap();
    let error = DaemonServer::bind_with_options(
        dir.path().join("daemon.sock"),
        runtime,
        None,
        Some(state.clone()),
        test_supervisor(),
    )
    .await
    .err()
    .expect("overlapping shell assets must fail before writing");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(std::fs::read(&state).unwrap(), snapshot);
}

fn echo_restored_env_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "echo RESTORED=$RESTORED_ENV; sleep 2".to_string(),
        ]
    }
    #[cfg(windows)]
    {
        vec![
            "cmd.exe".to_string(),
            "/C".to_string(),
            "echo".to_string(),
            "RESTORED=%RESTORED_ENV%".to_string(),
            "&".to_string(),
            "ping".to_string(),
            "-n".to_string(),
            "4".to_string(),
            "127.0.0.1".to_string(),
        ]
    }
}

#[tokio::test]
async fn persistence_restores_dormant_workspaces_across_daemon_restart_and_skips_deleted_dirs() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let state_path = dir.path().join("state").join("state.json");

    let keep_dir = dir.path().join("keep");
    let gone_dir = dir.path().join("gone");
    std::fs::create_dir_all(&keep_dir).unwrap();
    std::fs::create_dir_all(&gone_dir).unwrap();
    std::fs::write(
        keep_dir.join(".daedalus.toml"),
        "[agent]\npreset = \"agy\"\n[env]\nRESTORED_ENV = \"from_manifest\"\n",
    )
    .unwrap();

    // Daemon 1: create two workspaces and shut down cleanly.
    let server1 = DaemonServer::bind_with_options(
        sock.clone(),
        runtime.clone(),
        None,
        Some(state_path.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown1_tx, shutdown1_rx) = oneshot::channel::<()>();
    let srv1_handle = tokio::spawn(async move {
        let _ = server1
            .serve(async {
                let _ = shutdown1_rx.await;
            })
            .await;
    });

    let mut c1 = IpcStream::connect(&sock).await.unwrap();
    let ws_keep = match send_rpc(
        &mut c1,
        1,
        ClientMessage::CreateWorkspace {
            name: "keep".to_string(),
            root_dir: keep_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    let _ws_gone = match send_rpc(
        &mut c1,
        2,
        ClientMessage::CreateWorkspace {
            name: "gone".to_string(),
            root_dir: gone_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    drop(c1);

    let raw_state = std::fs::read_to_string(&state_path).unwrap();
    assert!(!raw_state.contains("from_manifest"));

    let _ = shutdown1_tx.send(());
    srv1_handle.await.unwrap();

    // Remove gone_dir before starting daemon 2.
    std::fs::remove_dir_all(&gone_dir).unwrap();

    let server2 = DaemonServer::bind_with_options(
        sock.clone(),
        runtime,
        None,
        Some(state_path.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown2_tx, shutdown2_rx) = oneshot::channel::<()>();
    let srv2_handle = tokio::spawn(async move {
        let _ = server2
            .serve(async {
                let _ = shutdown2_rx.await;
            })
            .await;
    });

    let mut c2 = IpcStream::connect(&sock).await.unwrap();
    let listed = match send_rpc(&mut c2, 1, ClientMessage::ListWorkspaces).await {
        ResponsePayload::Workspaces(list) => list,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, ws_keep.id);
    assert!(
        listed[0].panes.is_empty(),
        "restored workspace must be dormant"
    );
    assert_eq!(
        listed[0]
            .manifest
            .as_ref()
            .and_then(|m| m.agent_preset.as_deref()),
        Some("agy")
    );
    assert_eq!(
        listed[0]
            .injected_env
            .get("RESTORED_ENV")
            .map(String::as_str),
        Some("from_manifest")
    );

    // Restored dormant workspace can lazily spawn panes observing refreshed manifest env.
    let pane = match send_rpc(
        &mut c2,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws_keep.id,
            role: PaneRole::Runner,
            command: Some(echo_restored_env_command()),
            shell: None,
            cols: 80,
            rows: 8,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    let saw_env = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap =
                match send_rpc(&mut c2, 3, ClientMessage::GetSnapshot { pane_id: pane.id }).await {
                    ResponsePayload::Snapshot(s) => s,
                    other => panic!("unexpected: {other:?}"),
                };
            let text: String = snap
                .rows_data
                .iter()
                .map(|r| r.cells.iter().map(|c| c.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains("RESTORED=from_manifest") {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for restored workspace env in PTY");
    assert!(saw_env);

    send_rpc(
        &mut c2,
        4,
        ClientMessage::CloseWorkspace {
            id: ws_keep.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    let _ = shutdown2_tx.send(());
    srv2_handle.await.unwrap();

    let final_state = std::fs::read_to_string(&state_path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&final_state).unwrap();
    assert_eq!(parsed["workspaces"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn relative_workspace_root_survives_restart_from_a_different_directory() {
    let dir = TempDir::new().unwrap();
    let mut original = None;
    for (index, preset) in ["codex", "claude"].iter().enumerate() {
        let cwd = dir.path().join(preset);
        std::fs::create_dir(&cwd).unwrap();
        std::fs::write(
            cwd.join(".daedalus.toml"),
            format!("[agent]\npreset = '{preset}'\n"),
        )
        .unwrap();
        let socket = dir.path().join(format!("daemon-{index}.sock"));
        let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
            .current_dir(&cwd)
            .arg("--socket")
            .arg(&socket)
            .arg("--runtime-dir")
            .arg(dir.path().join("runtime"))
            .arg("--events-socket")
            .arg(dir.path().join(format!("events-{index}.sock")))
            .arg("--state-file")
            .arg(dir.path().join("state.json"))
            .env_remove("DAEDALUS_AUTH_TOKEN")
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
        if index == 0 {
            let ResponsePayload::WorkspaceCreated(ws) = send_rpc(
                &mut client,
                1,
                ClientMessage::CreateWorkspace {
                    name: "relative".into(),
                    root_dir: ".".into(),
                    env: HashMap::new(),
                },
            )
            .await
            else {
                panic!("expected created workspace")
            };
            assert!(ws.root_dir.is_absolute());
            original = Some(ws.id);
        } else {
            let ResponsePayload::Workspaces(list) =
                send_rpc(&mut client, 1, ClientMessage::ListWorkspaces).await
            else {
                panic!("expected restored workspace");
            };
            assert_eq!(list.len(), 1);
            assert_eq!(Some(list[0].id), original);
            assert_eq!(
                list[0].manifest.as_ref().unwrap().agent_preset.as_deref(),
                Some("codex")
            );
        }
        drop(client);
        daemon.kill().await.unwrap();
    }
}
