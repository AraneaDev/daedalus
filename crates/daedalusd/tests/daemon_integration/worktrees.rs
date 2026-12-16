use super::{run_git, send_rpc, send_rpc_result, sleep_command, test_supervisor};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, PaneRole, ProtoError, ResponsePayload};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[tokio::test]
async fn worktree_exact_target_rpc_checks_review_before_registering_headless_workspace() {
    use daedalus_proto::{WorktreeTarget, actions_v2::BranchIntent};
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let repo_dir = dir.path().join("app");
    std::fs::create_dir(&repo_dir).unwrap();
    run_git(&repo_dir, &["init", "-b", "main"]);
    run_git(
        &repo_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let server = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await
    });
    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ResponsePayload::Pong(info) = send_rpc(&mut client, 1, ClientMessage::Ping).await else {
        panic!("expected ping response")
    };
    assert!(info.worktree_target_supported);
    let path = dir.path().join("my trees/checkout");
    let target = WorktreeTarget {
        base: Some("main".into()),
        path: Some(path.clone()),
        parent: None,
        intent: BranchIntent::Create,
    };
    let ResponsePayload::WorktreePreviewV2(preview) = send_rpc(
        &mut client,
        2,
        ClientMessage::PreviewWorktreeV2 {
            repo_dir: repo_dir.clone(),
            branch: "topic".into(),
            target: target.clone(),
        },
    )
    .await
    else {
        panic!("expected preview")
    };
    let create = |preview| ClientMessage::CreatePreviewedWorktreeV2 {
        repo_dir: repo_dir.clone(),
        branch: "topic".into(),
        target: target.clone(),
        preview,
        options: None,
        env: HashMap::from([("TEST_WORKTREE".into(), "selected".into())]),
    };
    let mut stale = preview.clone();
    stale.commit.clear();
    assert!(matches!(
        send_rpc_result(&mut client, 3, create(stale)).await,
        Err(ProtoError::InvalidRequest(_))
    ));
    assert!(!path.parent().unwrap().exists());
    let ResponsePayload::WorktreeProvisioned(result) =
        send_rpc(&mut client, 4, create(preview)).await
    else {
        panic!("expected creation result")
    };
    assert!(result.outcomes.is_empty());
    let ResponsePayload::Workspaces(workspaces) =
        send_rpc(&mut client, 5, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace list")
    };
    assert_eq!(workspaces.len(), 1);
    let workspace = &workspaces[0];
    assert_eq!(workspace.id, result.workspace_id);
    assert_eq!(workspace.injected_env["TEST_WORKTREE"], "selected");
    assert_eq!(
        workspace.root_dir.canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    assert!(workspace.panes.is_empty());
    let _ = shutdown_tx.send(());
    handle.await.unwrap().unwrap();
}

fn echo_worktree_env_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "echo PORT=$PORT PROJ=$COMPOSE_PROJECT_NAME DB=$DATABASE_URL; sleep 2".to_string(),
        ]
    }
    #[cfg(windows)]
    {
        vec![
            "cmd.exe".to_string(),
            "/C".to_string(),
            "echo".to_string(),
            "PORT=%PORT%".to_string(),
            "PROJ=%COMPOSE_PROJECT_NAME%".to_string(),
            "DB=%DATABASE_URL%".to_string(),
            "&".to_string(),
            "ping".to_string(),
            "-n".to_string(),
            "4".to_string(),
            "127.0.0.1".to_string(),
        ]
    }
}

#[tokio::test]
async fn create_worktree_workspace_isolates_ports_and_injects_env() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let worktrees_dir = dir.path().join("worktrees");
    let repo_dir = dir.path().join("app");
    std::fs::create_dir_all(&repo_dir).unwrap();

    run_git(&repo_dir, &["init", "-b", "main"]);
    std::fs::write(
        repo_dir.join("docker-compose.yml"),
        "services:\n  web:\n    image: node:20\n    ports:\n      - \"3000:3000\"\n",
    )
    .unwrap();
    std::fs::write(
        repo_dir.join(".env"),
        "PORT=3000\nDATABASE_URL=postgres://localhost:5432/app\n",
    )
    .unwrap();
    run_git(&repo_dir, &["add", "docker-compose.yml", ".env"]);
    run_git(
        &repo_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "initial commit",
        ],
    );

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    server.set_worktrees_dir(worktrees_dir);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&sock).await.unwrap();

    // Open primary workspace (slot 0, port_offset 0)
    let primary_ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "app".to_string(),
            root_dir: repo_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(primary_ws.slot_index, 0);
    assert_eq!(primary_ws.port_offset, 0);
    assert_eq!(primary_ws.git_branch.as_deref(), Some("main"));

    // Create worktree workspace for branch feat/billing (slot 1, offset >= 100)
    let wt_ws = match send_rpc(
        &mut client,
        2,
        ClientMessage::CreateWorktreeWorkspace {
            repo_dir: repo_dir.clone(),
            branch: "feat/billing".to_string(),
            create_branch: true,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(wt_ws.slot_index, 1);
    assert!(
        wt_ws.port_offset >= 100,
        "expected port_offset >= 100, got {}",
        wt_ws.port_offset
    );
    assert_eq!(wt_ws.git_branch.as_deref(), Some("feat/billing"));
    let expected_compose_project = wt_ws
        .compose_project_name
        .clone()
        .expect("compose_project_name should be set");
    let expected_port = 3000 + wt_ws.port_offset;
    let expected_db_port = 5432 + wt_ws.port_offset;

    let worktrees = match send_rpc(
        &mut client,
        3,
        ClientMessage::DiscoverWorktrees {
            repo_dir: repo_dir.clone(),
        },
    )
    .await
    {
        ResponsePayload::Worktrees(wts) => wts,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(worktrees.len(), 2);

    let override_path = wt_ws
        .root_dir
        .join(".daedalus")
        .join(format!("compose.{}.override.yml", wt_ws.id));
    assert!(
        override_path.is_file(),
        "expected compose.override.yml at {}",
        override_path.display()
    );
    let override_contents = std::fs::read_to_string(&override_path).unwrap();
    assert!(
        override_contents.contains("!override"),
        "expected !override in compose.override.yml:\n{override_contents}"
    );
    assert!(
        override_contents.contains(&format!("{expected_port}:3000")),
        "expected remapped port {expected_port}:3000 in compose.override.yml:\n{override_contents}"
    );

    // Spawn a pane inside the worktree and verify it observes remapped PORT and COMPOSE_PROJECT_NAME
    let pane = match send_rpc(
        &mut client,
        4,
        ClientMessage::SpawnPane {
            workspace_id: wt_ws.id,
            role: PaneRole::Service,
            command: Some(echo_worktree_env_command()),
            shell: None,
            cols: 160,
            rows: 12,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected response: {other:?}"),
    };

    let expected_line = format!(
        "PORT={expected_port} PROJ={expected_compose_project} DB=postgres://localhost:{expected_db_port}/app"
    );
    let snap_text = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = match send_rpc(
                &mut client,
                5,
                ClientMessage::GetSnapshot { pane_id: pane.id },
            )
            .await
            {
                ResponsePayload::Snapshot(s) => s,
                other => panic!("unexpected response: {other:?}"),
            };
            let text: String = snap
                .rows_data
                .iter()
                .map(|r| {
                    r.cells
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains(&expected_line) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for remapped env in worktree pane");
    assert!(snap_text.contains(&expected_line));

    send_rpc(
        &mut client,
        6,
        ClientMessage::CloseWorkspace {
            id: wt_ws.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    send_rpc(
        &mut client,
        7,
        ClientMessage::CloseWorkspace {
            id: primary_ws.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await;

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn close_workspace_removes_linked_worktree_and_refuses_primary_checkout() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let worktrees_dir = dir.path().join("worktrees");
    let repo_dir = dir.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();

    run_git(&repo_dir, &["init", "-b", "main"]);
    std::fs::write(repo_dir.join("README.md"), "# repo\n").unwrap();
    run_git(&repo_dir, &["add", "README.md"]);
    run_git(
        &repo_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "init",
        ],
    );

    let state_path = dir.path().join("state.json");
    let start = async || {
        let server = DaemonServer::bind_with_options(
            sock.clone(),
            runtime.clone(),
            None,
            Some(state_path.clone()),
            test_supervisor(),
        )
        .await
        .unwrap();
        server.set_worktrees_dir(worktrees_dir.clone());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let srv_handle = tokio::spawn(async move {
            server
                .serve(async {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });
        let client = IpcStream::connect(&sock).await.unwrap();
        (shutdown_tx, srv_handle, client)
    };
    let (shutdown_tx, srv_handle, mut client) = start().await;

    let primary_ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "primary".to_string(),
            root_dir: repo_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let wt_ws = match send_rpc(
        &mut client,
        2,
        ClientMessage::CreateWorktreeWorkspace {
            repo_dir: repo_dir.clone(),
            branch: "feat/cleanup".to_string(),
            create_branch: true,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    assert!(wt_ws.root_dir.is_dir());
    assert!(
        wt_ws
            .git_status
            .expect("worktree git_status should be populated")
            .is_worktree
    );

    // Refusing to remove primary repo checkout must keep workspace and directory intact
    let primary_err = send_rpc_result(
        &mut client,
        3,
        ClientMessage::CloseWorkspace {
            id: primary_ws.id,
            compose_down: false,
            remove_worktree: true,
            force_remove_worktree: true,
            remove_clean_team_worktrees: false,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(primary_err, ProtoError::InvalidRequest(_)));
    assert!(repo_dir.is_dir());

    let target = wt_ws.root_dir.to_str().unwrap();
    let ResponsePayload::PaneSpawned(pane) = send_rpc(
        &mut client,
        40,
        ClientMessage::SpawnPane {
            workspace_id: wt_ws.id,
            role: PaneRole::Runner,
            command: Some(sleep_command()),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected pane");
    };
    run_git(&repo_dir, &["worktree", "lock", target]);
    let locked = send_rpc_result(
        &mut client,
        41,
        ClientMessage::CloseWorkspace {
            id: wt_ws.id,
            compose_down: false,
            remove_worktree: true,
            force_remove_worktree: true,
            remove_clean_team_worktrees: false,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(locked, ProtoError::InvalidRequest(msg) if msg.contains("locked")));
    assert!(matches!(
        send_rpc(
            &mut client,
            42,
            ClientMessage::GetSnapshot { pane_id: pane.id }
        )
        .await,
        ResponsePayload::Snapshot(_)
    ));
    run_git(&repo_dir, &["worktree", "unlock", target]);

    // Dirty linked worktree without force must fail and preserve the workspace
    std::fs::write(wt_ws.root_dir.join("dirty.txt"), "unsaved\n").unwrap();
    let dirty_err = send_rpc_result(
        &mut client,
        4,
        ClientMessage::CloseWorkspace {
            id: wt_ws.id,
            compose_down: false,
            remove_worktree: true,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(dirty_err, ProtoError::InvalidRequest(_)));
    assert!(wt_ws.root_dir.is_dir());

    // A clean initialized submodule passes the dirty/locked checks, but Git requires
    // --force for removal. The failed close must keep a retryable workspace record.
    std::fs::remove_file(wt_ws.root_dir.join("dirty.txt")).unwrap();
    run_git(
        &wt_ws.root_dir,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            repo_dir.to_str().unwrap(),
            "nested",
        ],
    );
    run_git(
        &wt_ws.root_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "add submodule",
        ],
    );
    let late = send_rpc_result(
        &mut client,
        43,
        ClientMessage::CloseWorkspace {
            id: wt_ws.id,
            compose_down: false,
            remove_worktree: true,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(late, ProtoError::Internal(msg) if msg.contains("git worktree remove failed"))
    );
    let ResponsePayload::Workspaces(after_failure) =
        send_rpc(&mut client, 44, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace list");
    };
    let retained = after_failure.iter().find(|ws| ws.id == wt_ws.id).unwrap();
    assert!(retained.panes.is_empty());
    assert!(retained.needs_default_panes());
    assert_eq!(retained.slot_index, wt_ws.slot_index);
    for (id, role) in [(45, PaneRole::Agent), (46, PaneRole::Runner)] {
        let resumed = send_rpc(
            &mut client,
            id,
            ClientMessage::EnsureDefaultPane {
                workspace_id: wt_ws.id,
                role,
                command: Some(sleep_command()),
                cols: 80,
                rows: 24,
            },
        )
        .await;
        if role == PaneRole::Runner {
            assert!(matches!(resumed, ResponsePayload::PaneSpawned(_)));
        } else {
            assert!(matches!(
                resumed,
                ResponsePayload::DefaultPaneExisting(None)
            ));
        }
    }

    drop(client);
    shutdown_tx.send(()).unwrap();
    srv_handle.await.unwrap();
    let (shutdown_tx, srv_handle, mut client) = start().await;

    // With force = true, linked worktree is removed cleanly
    let ok = send_rpc(
        &mut client,
        5,
        ClientMessage::CloseWorkspace {
            id: wt_ws.id,
            compose_down: false,
            remove_worktree: true,
            force_remove_worktree: true,
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    assert_eq!(ok, ResponsePayload::Ok);
    assert!(!wt_ws.root_dir.exists());

    let remaining_wts = match send_rpc(
        &mut client,
        6,
        ClientMessage::DiscoverWorktrees {
            repo_dir: repo_dir.clone(),
        },
    )
    .await
    {
        ResponsePayload::Worktrees(wts) => wts,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(remaining_wts.len(), 1);
    assert!(remaining_wts[0].is_primary);

    // Clean close of primary workspace without remove_worktree succeeds
    send_rpc(
        &mut client,
        7,
        ClientMessage::CloseWorkspace {
            id: primary_ws.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    assert!(repo_dir.is_dir());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn failed_compose_teardown_preserves_worktree_for_retry() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let checkout = dir.path().join("checkout");
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init"]);
    std::fs::write(repo.join("compose.yaml"), "services: {}\n").unwrap();
    run_git(&repo, &["add", "compose.yaml"]);
    run_git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "initial",
        ],
    );
    run_git(
        &repo,
        &["worktree", "add", "--detach", checkout.to_str().unwrap()],
    );
    let docker = dir.path().join("docker");
    std::fs::write(
        &docker,
        r#"#!/bin/sh
test "$*" = "compose -p retry down" || exit 2
test -n "$ALLOW_TEARDOWN" || { echo "workspace environment missing" >&2; exit 3; }
test "${COMPOSE_FILE%%:*}" = "$(pwd)/compose.yaml" && test -f "${COMPOSE_FILE##*:}" ||
    { echo "workspace Compose files missing" >&2; exit 4; }
test -f "$ALLOW_TEARDOWN" || { echo "service unavailable" >&2; exit 1; }
"#,
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let marker = dir.path().join("allow");
    let socket = dir.path().join("daemon.sock");
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .arg("--socket")
        .arg(&socket)
        .arg("--events-socket")
        .arg(dir.path().join("events.sock"))
        .arg("--runtime-dir")
        .arg(dir.path().join("runtime"))
        .arg("--state-file")
        .arg(dir.path().join("state.json"))
        .env("PATH", path)
        .env_remove("ALLOW_TEARDOWN")
        .env_remove("COMPOSE_FILE")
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
    let ResponsePayload::WorkspaceCreated(ws) = send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "retry".into(),
            root_dir: checkout.clone(),
            env: HashMap::from([("ALLOW_TEARDOWN".into(), marker.to_str().unwrap().into())]),
        },
    )
    .await
    else {
        panic!("expected workspace")
    };
    send_rpc(
        &mut client,
        2,
        ClientMessage::EnsureDefaultPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(sleep_command()),
            cols: 80,
            rows: 24,
        },
    )
    .await;
    let close = ClientMessage::CloseWorkspace {
        id: ws.id,
        compose_down: true,
        remove_worktree: true,
        force_remove_worktree: true,
        remove_clean_team_worktrees: false,
    };
    let ResponsePayload::ActionEventsV2(start) = send_rpc(
        &mut client,
        13,
        ClientMessage::ReadActionEventsV2 { after: None },
    )
    .await
    else {
        panic!("expected event watermark");
    };
    let error = send_rpc_result(&mut client, 3, close.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("service unavailable"), "{error}");
    assert!(error.contains("panes stopped"), "{error}");
    assert!(checkout.join("compose.yaml").is_file());
    let ResponsePayload::Workspaces(list) =
        send_rpc(&mut client, 4, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspaces")
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, ws.id);
    assert_eq!(list[0].compose_project_name, ws.compose_project_name);
    assert!(list[0].panes.is_empty());
    let ResponsePayload::ActionEventsV2(events) = send_rpc(
        &mut client,
        14,
        ClientMessage::ReadActionEventsV2 {
            after: Some(start.cursor),
        },
    )
    .await
    else {
        panic!("expected action events");
    };
    let closes: Vec<_> = events
        .events
        .iter()
        .filter(|event| event.action == "workspace.close" && event.workspace_id == Some(ws.id))
        .collect();
    assert_eq!(
        closes.len(),
        1,
        "partial pane removal must produce one action event"
    );
    std::fs::write(marker, "").unwrap();
    assert_eq!(send_rpc(&mut client, 5, close).await, ResponsePayload::Ok);
    assert!(!checkout.exists());
    assert_eq!(
        send_rpc(&mut client, 6, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(vec![])
    );
    daemon.kill().await.unwrap();
}
