#[cfg(unix)]
use super::{create_ws, run_git, send_rpc_result, start_unix_test_daemon};
use super::{send_rpc, test_supervisor};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, PaneRole, ResponsePayload};
#[cfg(unix)]
use daedalus_proto::{ServerEvent, ServerMessage, read_frame};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[cfg(unix)]
async fn wait_for_command_finished(
    stream: &mut IpcStream,
    expected_code: i32,
) -> (Option<String>, i32, bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(ServerMessage::Event(ServerEvent::CommandFinished {
                command,
                exit_code,
                has_failure_trace,
                ..
            })) = read_frame::<_, ServerMessage>(stream).await.unwrap()
                && exit_code == expected_code
            {
                return (command, exit_code, has_failure_trace);
            }
        }
    })
    .await
    .expect("timed out waiting for CommandFinished")
}

#[cfg(unix)]
#[tokio::test]
async fn bash_osc133_captures_failure_trace_and_survives_client_reconnect() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // Keep command replies separate from pane events. A short command can finish before
    // the input acknowledgement, while send_rpc discards subscription events.
    let mut c1 = IpcStream::connect(&sock).await.unwrap();
    let ws = match send_rpc(
        &mut c1,
        1,
        ClientMessage::CreateWorkspace {
            name: "demo".to_string(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let pane = match send_rpc(
        &mut c1,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: None,
            shell: Some("/bin/bash".to_string()),
            cols: 120,
            rows: 30,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    let mut events = IpcStream::connect(&sock).await.unwrap();
    send_rpc(
        &mut events,
        3,
        ClientMessage::Subscribe {
            pane_ids: Some(vec![pane.id]),
            project_setup_events: false,
        },
    )
    .await;

    // The shell sends its working directory from the first prompt hook.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let response = send_rpc(&mut c1, 3, ClientMessage::ListWorkspaces).await;
            if matches!(response, ResponsePayload::Workspaces(workspaces)
                if workspaces.iter().flat_map(|workspace| &workspace.panes)
                    .any(|candidate| candidate.id == pane.id && candidate.cwd.is_some()))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Bash shell integration did not reach its first prompt");

    // Run passing command
    send_rpc(
        &mut c1,
        4,
        ClientMessage::SendInput {
            pane_id: pane.id,
            data: b"echo hello_ok\n".to_vec(),
        },
    )
    .await;
    let (_, code, has_trace) = wait_for_command_finished(&mut events, 0).await;
    assert_eq!(code, 0);
    assert!(!has_trace);

    // Run failing command with ANSI red text
    send_rpc(
        &mut c1,
        5,
        ClientMessage::SendInput {
            pane_id: pane.id,
            data: b"sh -c 'printf \"\\033[31mFAIL_MARKER\\033[0m\\n\"; exit 42'\n".to_vec(),
        },
    )
    .await;
    let (_, code, has_trace) = wait_for_command_finished(&mut events, 42).await;
    assert_eq!(code, 42);
    assert!(has_trace);

    // Disconnect client 1 and reconnect with client 2
    drop(events);
    drop(c1);
    let mut c2 = IpcStream::connect(&sock).await.unwrap();

    let trace = match send_rpc(
        &mut c2,
        10,
        ClientMessage::GetFailureTrace { pane_id: pane.id },
    )
    .await
    {
        ResponsePayload::FailureTrace(Some(t)) => t,
        other => panic!("expected failure trace, got: {other:?}"),
    };
    assert_eq!(trace.exit_code, 42);
    assert!(
        trace.output.contains("FAIL_MARKER"),
        "trace output missing FAIL_MARKER: {:?}",
        trace.output
    );
    assert!(!trace.output.contains("\x1b[31m"));

    // Clean close
    send_rpc(
        &mut c2,
        11,
        ClientMessage::CloseWorkspace {
            id: ws.id,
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

#[cfg(unix)]
#[tokio::test]
async fn zsh_osc133_captures_failure_trace_when_zsh_installed() {
    let zsh_path = match std::process::Command::new("which").arg("zsh").output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => return, // zsh not installed on host; skip gracefully
    };

    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "zsh-demo".to_string(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let pane = match send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: None,
            shell: Some(zsh_path),
            cols: 120,
            rows: 30,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    send_rpc(
        &mut client,
        3,
        ClientMessage::Subscribe {
            pane_ids: Some(vec![pane.id]),
            project_setup_events: false,
        },
    )
    .await;

    tokio::time::sleep(Duration::from_millis(300)).await;

    send_rpc(
        &mut client,
        4,
        ClientMessage::SendInput {
            pane_id: pane.id,
            data: b"sh -c 'echo ZSH_FAIL_MARKER; exit 17'\n".to_vec(),
        },
    )
    .await;
    let (_, code, has_trace) = wait_for_command_finished(&mut client, 17).await;
    assert_eq!(code, 17);
    assert!(has_trace);

    let trace = match send_rpc(
        &mut client,
        5,
        ClientMessage::GetFailureTrace { pane_id: pane.id },
    )
    .await
    {
        ResponsePayload::FailureTrace(Some(t)) => t,
        other => panic!("expected failure trace, got: {other:?}"),
    };
    assert_eq!(trace.exit_code, 17);
    assert!(trace.output.contains("ZSH_FAIL_MARKER"));

    send_rpc(
        &mut client,
        6,
        ClientMessage::CloseWorkspace {
            id: ws.id,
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

#[cfg(unix)]
#[tokio::test]
async fn get_scrollback_returns_lines_scrolled_above_viewport() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "scrollback-demo".to_string(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let pane = match send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(vec![
                "sh".to_string(),
                "-c".to_string(),
                "for i in 1 2 3 4 5 6 7 8 9 10; do echo LINE_$i; done; sleep 2".to_string(),
            ]),
            shell: None,
            cols: 80,
            rows: 4,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    let rows_to_text = |rows: &[daedalus_proto::GridRow]| -> Vec<String> {
        rows.iter()
            .map(|r| {
                r.cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    };

    let snap = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = match send_rpc(
                &mut client,
                3,
                ClientMessage::GetSnapshot { pane_id: pane.id },
            )
            .await
            {
                ResponsePayload::Snapshot(s) => s,
                other => panic!("unexpected: {other:?}"),
            };
            let text = rows_to_text(&snap.rows_data).join("\n");
            if text.contains("LINE_10") {
                return snap;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for LINE_10 in snapshot");

    assert!(
        snap.scrollback_len >= 6,
        "expected scrollback_len >= 6, got {}",
        snap.scrollback_len
    );

    // Query with offset_from_bottom: 6, count: 4 (because echo LINE_10 emits a trailing newline
    // that leaves row 3 blank, total_scrollback is 7 and offset 6 covers LINE_2..LINE_5;
    // querying at offset_from_bottom = total_scrollback covers LINE_1..LINE_4).
    let (total_scrollback, rows_at_6) = match send_rpc(
        &mut client,
        4,
        ClientMessage::GetScrollback {
            pane_id: pane.id,
            offset_from_bottom: 6,
            count: 4,
        },
    )
    .await
    {
        ResponsePayload::ScrollbackRows {
            pane_id,
            total_scrollback,
            rows,
            ..
        } => {
            assert_eq!(pane_id, pane.id);
            (total_scrollback, rows)
        }
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(total_scrollback, 7);
    let text_at_6 = rows_to_text(&rows_at_6);
    assert_eq!(text_at_6, vec!["LINE_2", "LINE_3", "LINE_4", "LINE_5"]);

    let (_, top_rows) = match send_rpc(
        &mut client,
        5,
        ClientMessage::GetScrollback {
            pane_id: pane.id,
            offset_from_bottom: total_scrollback,
            count: 4,
        },
    )
    .await
    {
        ResponsePayload::ScrollbackRows {
            pane_id,
            total_scrollback,
            rows,
            ..
        } => {
            assert_eq!(pane_id, pane.id);
            (total_scrollback, rows)
        }
        other => panic!("unexpected: {other:?}"),
    };
    let top_text = rows_to_text(&top_rows);
    assert_eq!(top_text, vec!["LINE_1", "LINE_2", "LINE_3", "LINE_4"]);

    match send_rpc(
        &mut client,
        6,
        ClientMessage::SearchPane {
            pane_id: pane.id,
            query: "line_".to_string(),
            case_sensitive: false,
        },
    )
    .await
    {
        ResponsePayload::SearchMatches {
            pane_id,
            total_scrollback: search_scrollback,
            matches,
        } => {
            assert_eq!(pane_id, pane.id);
            assert_eq!(search_scrollback, 7);
            assert_eq!(matches.len(), 10);
            assert_eq!(matches[0].start_col, 0);
            assert_eq!(matches[0].end_col, 5);
        }
        other => panic!("unexpected: {other:?}"),
    }

    match send_rpc(
        &mut client,
        7,
        ClientMessage::SearchPane {
            pane_id: pane.id,
            query: "line_".to_string(),
            case_sensitive: true,
        },
    )
    .await
    {
        ResponsePayload::SearchMatches { matches, .. } => {
            assert!(
                matches.is_empty(),
                "case-sensitive lowercase should not match"
            );
        }
        other => panic!("unexpected: {other:?}"),
    }

    match send_rpc(
        &mut client,
        8,
        ClientMessage::SearchPane {
            pane_id: pane.id,
            query: "LINE_2".to_string(),
            case_sensitive: true,
        },
    )
    .await
    {
        ResponsePayload::SearchMatches {
            total_scrollback: search_scrollback,
            matches,
            ..
        } => {
            assert_eq!(matches.len(), 1);
            assert!(
                matches[0].abs_row < search_scrollback as u64,
                "LINE_2 match should be in scrollback above viewport: {matches:?}"
            );
        }
        other => panic!("unexpected: {other:?}"),
    }

    send_rpc(
        &mut client,
        9,
        ClientMessage::CloseWorkspace {
            id: ws.id,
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

#[cfg(unix)]
#[tokio::test]
async fn fish_osc133_captures_failure_trace_when_fish_installed() {
    let fish_path = match std::process::Command::new("which").arg("fish").output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => return, // fish not installed on host; skip gracefully
    };

    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "fish-demo".to_string(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let pane = match send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: None,
            shell: Some(fish_path),
            cols: 120,
            rows: 30,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    send_rpc(
        &mut client,
        3,
        ClientMessage::Subscribe {
            pane_ids: Some(vec![pane.id]),
            project_setup_events: false,
        },
    )
    .await;

    tokio::time::sleep(Duration::from_millis(300)).await;

    send_rpc(
        &mut client,
        4,
        ClientMessage::SendInput {
            pane_id: pane.id,
            data: b"sh -c 'echo FISH_FAIL_MARKER; exit 19'\n".to_vec(),
        },
    )
    .await;
    let (_, code, has_trace) = wait_for_command_finished(&mut client, 19).await;
    assert_eq!(code, 19);
    assert!(has_trace);

    let trace = match send_rpc(
        &mut client,
        5,
        ClientMessage::GetFailureTrace { pane_id: pane.id },
    )
    .await
    {
        ResponsePayload::FailureTrace(Some(t)) => t,
        other => panic!("expected failure trace, got: {other:?}"),
    };
    assert_eq!(trace.exit_code, 19);
    assert!(trace.output.contains("FISH_FAIL_MARKER"));

    send_rpc(
        &mut client,
        6,
        ClientMessage::CloseWorkspace {
            id: ws.id,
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

#[cfg(unix)]
#[tokio::test]
async fn get_failure_trace_includes_git_branch_and_diff_stat_for_dirty_repo() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let repo_dir = dir.path().join("dirty-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();

    run_git(&repo_dir, &["init", "-b", "main"]);
    std::fs::write(repo_dir.join("README.md"), "# initial\n").unwrap();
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
    // Make repo dirty with both modified tracked file and untracked file
    std::fs::write(repo_dir.join("README.md"), "# initial\nmodified line\n").unwrap();
    std::fs::write(repo_dir.join("notes.txt"), "untracked\n").unwrap();

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ws = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "dirty-repo".to_string(),
            root_dir: repo_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };

    let pane = match send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: None,
            shell: Some("/bin/bash".to_string()),
            cols: 120,
            rows: 30,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected: {other:?}"),
    };

    send_rpc(
        &mut client,
        3,
        ClientMessage::Subscribe {
            pane_ids: Some(vec![pane.id]),
            project_setup_events: false,
        },
    )
    .await;

    tokio::time::sleep(Duration::from_millis(300)).await;

    send_rpc(
        &mut client,
        4,
        ClientMessage::SendInput {
            pane_id: pane.id,
            data: b"sh -c 'echo FAIL_GIT_CTX; exit 23'\n".to_vec(),
        },
    )
    .await;
    let (_, code, has_trace) = wait_for_command_finished(&mut client, 23).await;
    assert_eq!(code, 23);
    assert!(has_trace);

    let trace = match send_rpc(
        &mut client,
        5,
        ClientMessage::GetFailureTrace { pane_id: pane.id },
    )
    .await
    {
        ResponsePayload::FailureTrace(Some(t)) => t,
        other => panic!("expected failure trace, got: {other:?}"),
    };
    assert_eq!(trace.exit_code, 23);
    assert_eq!(trace.git_branch.as_deref(), Some("main"));
    let diff_stat = trace
        .git_diff_stat
        .expect("dirty repo failure trace should include git_diff_stat");
    assert!(diff_stat.contains("README.md"));
    assert!(diff_stat.contains("notes.txt"));

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_png_preview_round_trip() {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("images");
    std::fs::create_dir(&project).unwrap();
    image::RgbaImage::from_pixel(2, 1, image::Rgba([13, 21, 34, 255]))
        .save(project.join("sample.png"))
        .unwrap();
    let (sock, shutdown, handle) = start_unix_test_daemon(&dir).await;
    let mut client = IpcStream::connect(&sock).await.unwrap();
    let workspace = create_ws(&mut client, 1, "screenshots", &project).await;
    let request = |path: &str| ClientMessage::PreviewImage {
        workspace_id: workspace.id,
        path: path.into(),
    };
    let ResponsePayload::ImagePreview(preview) =
        send_rpc(&mut client, 2, request("./sample.png")).await
    else {
        panic!("expected thumbnail")
    };
    assert!(preview.valid());
    assert_eq!(preview.rgba, [13, 21, 34, 255].repeat(2));
    assert!(
        send_rpc_result(&mut client, 3, request("../sample.png"))
            .await
            .is_err()
    );
    assert!(
        send_rpc_result(&mut client, 4, request("missing.png"))
            .await
            .is_err()
    );
    let _ = shutdown.send(());
    handle.await.unwrap();
}

#[tokio::test]
async fn shared_terminal_close_matches_existing_rpc_and_updates_workspace_state() {
    use daedalus_proto::actions::{ActionRequest, ActionResult, VERSION};

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daedalusd.sock");
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    assert!(matches!(
        send_rpc(&mut client, 1, ClientMessage::Ping).await,
        ResponsePayload::Pong(info) if info.action_api_version == Some(VERSION)
    ));
    let workspace_id = match send_rpc(
        &mut client,
        2,
        ClientMessage::CreateWorkspace {
            name: "Parity".into(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::from([("DAEDALUS_TEST_SECRET".into(), "opaque".into())]),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(workspace) => workspace.id,
        other => panic!("unexpected create response: {other:?}"),
    };
    let state = ClientMessage::ExecuteAction(ActionRequest::WorkspaceState { workspace_id });
    for (mode, use_shared) in [false, true].into_iter().enumerate() {
        let id = 3 + mode as u64 * 4;
        let pane = match send_rpc(
            &mut client,
            id,
            ClientMessage::SpawnPane {
                workspace_id,
                role: PaneRole::Agent,
                command: None,
                shell: None,
                cols: 80,
                rows: 24,
                env: HashMap::new(),
            },
        )
        .await
        {
            ResponsePayload::PaneSpawned(pane) => pane.id,
            other => panic!("unexpected spawn response: {other:?}"),
        };
        let response = send_rpc(&mut client, id + 1, state.clone()).await;
        assert!(matches!(
            &response,
            ResponsePayload::Action(ActionResult::WorkspaceState { pane_ids, .. }) if pane_ids == &[pane]
        ));
        assert!(!serde_json::to_string(&response).unwrap().contains("opaque"));
        let close = if use_shared {
            ClientMessage::ExecuteAction(ActionRequest::ClosePane { pane_id: pane })
        } else {
            ClientMessage::ClosePane { pane_id: pane }
        };
        let response = send_rpc(&mut client, id + 2, close).await;
        if use_shared {
            assert_eq!(
                response,
                ResponsePayload::Action(ActionResult::PaneClosed { pane_id: pane })
            );
        } else {
            assert_eq!(response, ResponsePayload::Ok);
        }
        assert!(matches!(
            send_rpc(&mut client, id + 3, state.clone()).await,
            ResponsePayload::Action(ActionResult::WorkspaceState { pane_ids, .. }) if pane_ids.is_empty()
        ));
    }
    let _ = shutdown.send(());
    server_task.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn program_status_wakes_background_watchers_and_survives_reconnection() {
    use daedalus_proto::{ProgramState, ProgramStatus};
    let dir = TempDir::new().unwrap();
    let (sock, shutdown, server) = start_unix_test_daemon(&dir).await;
    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ws = create_ws(&mut client, 1, "reports", dir.path()).await;
    let script = r#"
        read -r start
        printf '\033]7501;state=blocked:kind=permission:msg=dG91Y2ggcHduZWQ=\007'
        printf '\033]7501;state=blocked\033\\'
        read -r next
        [ "$next" = resume ] || exit 1
        printf '\033]7501;state=working\007'
        read -r end
        printf '\033]7501;state=done\007'
    "#;
    let ResponsePayload::PaneSpawned(pane) = send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Service,
            command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected service pane")
    };
    let mut watcher = IpcStream::connect(&sock).await.unwrap();
    assert_eq!(
        send_rpc(&mut watcher, 1, ClientMessage::WatchWorkspaceMembership).await,
        ResponsePayload::Ok
    );

    for (revision, input, state) in [
        (1, "start", ProgramState::Blocked),
        (2, "resume", ProgramState::Working),
        (3, "finish", ProgramState::Done),
    ] {
        send_rpc(
            &mut client,
            revision + 2,
            ClientMessage::SendInput {
                pane_id: pane.id,
                data: format!("{input}\n").into_bytes(),
            },
        )
        .await;
        super::next_event_until(&mut watcher, "missing program update", |event| {
            matches!(event, ServerEvent::WorkspaceMembershipChanged)
        })
        .await;
        let mut reconnected = IpcStream::connect(&sock).await.unwrap();
        let ResponsePayload::Workspaces(workspaces) =
            send_rpc(&mut reconnected, 1, ClientMessage::ListWorkspaces).await
        else {
            panic!("expected workspaces")
        };
        let summary = workspaces
            .iter()
            .flat_map(|w| &w.panes)
            .find(|p| p.id == pane.id)
            .unwrap();
        assert_eq!(
            summary.program_status,
            Some(ProgramStatus { state, revision })
        );
        assert_eq!(summary.agent_state, None);
    }
    assert!(!dir.path().join("pwned").exists());
    let _ = shutdown.send(());
    server.await.unwrap();
}
