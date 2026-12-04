use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    AgentState, ClientMessage, PaneRole, ProtoError, Request, ResponsePayload, ServerEvent,
    ServerMessage, StatusLevel, read_frame, write_frame,
};
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::{IsolationMode, Supervisor};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

fn record_framed_action(scenario: &str, action: &str) {
    let Some(directory) = std::env::var_os("DAEDALUS_TYPED_PARITY_DIR") else {
        return;
    };
    let file = Path::new(&directory).join(format!("{}.tsv", scenario.replace("::", "-")));
    let mut trace = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)
        .unwrap();
    std::io::Write::write_all(&mut trace, format!("{scenario}\t{action}\n").as_bytes()).unwrap();
}

fn test_supervisor() -> Supervisor {
    #[cfg(windows)]
    {
        Supervisor::with_mode(IsolationMode::WindowsProcessTree)
    }
    #[cfg(not(windows))]
    {
        Supervisor::with_mode(IsolationMode::PgidFallback)
    }
}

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

#[tokio::test]
async fn workbench_configuration_survives_reconnect_and_rejects_a_stale_write() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let state_path = dir.path().join("state.json");
    let mut workspace_id = None;
    for restart in [false, true] {
        let server = DaemonServer::bind_with_options(
            sock.clone(),
            runtime.clone(),
            None,
            Some(state_path.clone()),
            test_supervisor(),
        )
        .await
        .unwrap();
        let (shutdown, done) = oneshot::channel();
        let task = tokio::spawn(server.serve(async {
            let _ = done.await;
        }));
        let mut client = IpcStream::connect(&sock).await.unwrap();
        assert!(matches!(
            send_rpc(&mut client, 5, ClientMessage::Ping).await,
            ResponsePayload::Pong(daedalus_proto::PongInfo {
                persistence_health: Some(daedalus_proto::PersistenceHealth::Durable),
                ..
            })
        ));
        let id = match workspace_id {
            Some(id) => id,
            None => match send_rpc(
                &mut client,
                1,
                ClientMessage::CreateManualWorkspace {
                    name: "Workbench".into(),
                    root_dir: dir.path().to_path_buf(),
                },
            )
            .await
            {
                ResponsePayload::WorkspaceCreated(workspace) => workspace.id,
                response => panic!("unexpected response: {response:?}"),
            },
        };
        workspace_id = Some(id);
        let state = match send_rpc(
            &mut client,
            2,
            ClientMessage::GetWorkbench { workspace_id: id },
        )
        .await
        {
            ResponsePayload::Workbench(state) => state,
            response => panic!("unexpected response: {response:?}"),
        };
        if restart {
            assert_eq!(state.revision, 1);
            assert_eq!(state.document.name, "Shared workbench");
        } else {
            let mut stale_client = IpcStream::connect(&sock).await.unwrap();
            let mut document = state.document;
            document.name = "Shared workbench".into();
            let update = ClientMessage::UpdateWorkbench {
                workspace_id: id,
                revision: state.revision,
                document,
                layout_only: false,
                edit: None,
            };
            assert!(
                matches!(send_rpc(&mut client, 3, update.clone()).await, ResponsePayload::Workbench(state) if state.revision == 1)
            );
            assert!(
                matches!(send_rpc(&mut stale_client, 1, update).await, ResponsePayload::WorkbenchConflict(state) if state.revision == 1)
            );
        }
        drop(client);
        shutdown.send(()).unwrap();
        task.await.unwrap().unwrap();
    }
}

fn sleep_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "sleep 10".to_string(),
        ]
    }
    #[cfg(windows)]
    {
        vec![
            "ping.exe".to_string(),
            "-n".to_string(),
            "11".to_string(),
            "127.0.0.1".to_string(),
        ]
    }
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

async fn send_rpc_result(
    stream: &mut IpcStream,
    id: u64,
    payload: ClientMessage,
) -> Result<ResponsePayload, ProtoError> {
    write_frame(stream, &Request { id, payload }).await.unwrap();
    loop {
        match read_frame::<_, ServerMessage>(stream)
            .await
            .unwrap()
            .unwrap()
        {
            ServerMessage::Response { id: rid, result } if rid == id => return result,
            ServerMessage::Event(_) => continue,
            other => panic!("unexpected server message: {other:?}"),
        }
    }
}

async fn send_rpc(stream: &mut IpcStream, id: u64, payload: ClientMessage) -> ResponsePayload {
    send_rpc_result(stream, id, payload).await.unwrap()
}

#[tokio::test]
async fn imported_broken_default_command_falls_back_to_shell_once() {
    use daedalus_proto::workbench::WorkspaceImportSource;

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server.serve(async {
        let _ = shutdown_rx.await;
    }));
    let mut first = IpcStream::connect(&socket).await.unwrap();
    let mut second = IpcStream::connect(&socket).await.unwrap();
    let ResponsePayload::WorkspaceCreationPreview(preview) = send_rpc(
        &mut first,
        1,
        ClientMessage::PreviewWorkspaceCreation {
            root_dir: dir.path().into(),
            source: WorkspaceImportSource::Text(
                "version = 1\nname = 'Broken setup'\n[[assignments]]\nid = 'broken-agent'\n\
                 name = 'Agent'\nrole = 'agent'\nargv = ['absent-agent-82f52']\n"
                    .into(),
            ),
            linked: false,
        },
    )
    .await
    else {
        panic!("expected a workspace preview");
    };
    let ResponsePayload::WorkbenchCreated(workspace) = send_rpc(
        &mut first,
        2,
        ClientMessage::ApplyWorkspaceCreation { preview },
    )
    .await
    else {
        panic!("expected an imported workspace");
    };
    let ensure = |role| ClientMessage::EnsureDefaultPane {
        workspace_id: workspace.id,
        role,
        command: None,
        cols: 80,
        rows: 24,
    };
    let (left, right) = tokio::join!(
        send_rpc_result(&mut first, 3, ensure(PaneRole::Agent)),
        send_rpc_result(&mut second, 1, ensure(PaneRole::Agent)),
    );
    match (left, right) {
        (
            Ok(ResponsePayload::PaneSpawned(spawned)),
            Ok(ResponsePayload::DefaultPaneExisting(Some(existing))),
        )
        | (
            Ok(ResponsePayload::DefaultPaneExisting(Some(existing))),
            Ok(ResponsePayload::PaneSpawned(spawned)),
        ) => {
            assert_eq!(spawned.id, existing.id);
            assert_eq!(spawned.launch_preset.as_deref(), Some("shell"));
            assert!(
                spawned
                    .default_shell_fallback
                    .as_deref()
                    .is_some_and(|error| !error.is_empty())
            );
            assert!(existing.default_shell_fallback.is_none());
        }
        replies => panic!("expected one shell spawn and one existing pane: {replies:?}"),
    }
    for (id, role) in [(4, PaneRole::Service), (5, PaneRole::Runner)] {
        assert!(matches!(
            send_rpc(&mut first, id, ensure(role)).await,
            ResponsePayload::PaneSpawned(_)
        ));
    }
    drop(first);
    drop(second);
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn interrupted_default_initialization_resumes_from_another_client() {
    use ResponsePayload::{DefaultPaneExisting, PaneSpawned, WorkspaceCreated, Workspaces};
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server.serve(async {
        let _ = shutdown_rx.await;
    }));
    let mut first = IpcStream::connect(&socket).await.unwrap();
    let WorkspaceCreated(ws) = send_rpc(
        &mut first,
        1,
        ClientMessage::CreateWorkspace {
            name: "partial".into(),
            root_dir: dir.path().into(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected a workspace")
    };
    let ensure = |role, command| ClientMessage::EnsureDefaultPane {
        workspace_id: ws.id,
        role,
        command: Some(command),
        cols: 80,
        rows: 24,
    };
    let PaneSpawned(agent) =
        send_rpc(&mut first, 2, ensure(PaneRole::Agent, sleep_command())).await
    else {
        panic!("expected a new agent")
    };
    drop(first);

    let mut second = IpcStream::connect(&socket).await.unwrap();
    let Workspaces(partial) = send_rpc(&mut second, 1, ClientMessage::ListWorkspaces).await else {
        panic!("expected workspace list")
    };
    assert!(partial[0].needs_default_panes());
    assert_eq!(partial[0].panes.len(), 1);
    assert!(
        matches!(send_rpc(&mut second, 2, ensure(PaneRole::Agent, sleep_command())).await, DefaultPaneExisting(Some(p)) if p.id == agent.id)
    );
    let PaneSpawned(service) = send_rpc(
        &mut second,
        3,
        ensure(PaneRole::Service, vec!["absent-service-82f52".into()]),
    )
    .await
    else {
        panic!("expected a fallback service pane");
    };
    assert!(service.default_shell_fallback.is_some());
    assert!(matches!(
        send_rpc(&mut second, 4, ensure(PaneRole::Service, sleep_command())).await,
        DefaultPaneExisting(Some(pane)) if pane.id == service.id
    ));
    assert!(matches!(
        send_rpc(&mut second, 5, ensure(PaneRole::Runner, sleep_command())).await,
        PaneSpawned(_)
    ));
    let Workspaces(done) = send_rpc(&mut second, 6, ClientMessage::ListWorkspaces).await else {
        panic!("expected workspace list")
    };
    assert_eq!(done[0].panes.len(), 3);
    assert!(!done[0].needs_default_panes());
    let replace = |old_pane_id, command| ClientMessage::ReplaceAgentPane {
        workspace_id: ws.id,
        old_pane_id,
        command: Some(command),
        cols: 40,
        rows: 8,
    };
    assert!(matches!(
        send_rpc_result(&mut second, 7, replace(None, sleep_command())).await,
        Err(ProtoError::InvalidRequest(_))
    ));
    assert!(matches!(
        send_rpc_result(
            &mut second,
            8,
            replace(Some(agent.id), vec!["absent-agent-82f52".into()])
        )
        .await,
        Err(ProtoError::SpawnFailed(_))
    ));
    let PaneSpawned(replacement) =
        send_rpc(&mut second, 9, replace(Some(agent.id), sleep_command())).await
    else {
        panic!("expected replacement agent")
    };
    assert_ne!(agent.id, replacement.id);
    assert!(
        matches!(send_rpc_result(&mut second, 10, ClientMessage::GetSnapshot { pane_id: agent.id }).await,
        Err(ProtoError::PaneNotFound(id)) if id == agent.id)
    );
    let Workspaces(updated) = send_rpc(&mut second, 11, ClientMessage::ListWorkspaces).await else {
        panic!("expected workspace list")
    };
    assert_eq!(updated[0].panes.len(), 3);
    assert!(
        updated[0]
            .panes
            .iter()
            .any(|pane| pane.id == replacement.id)
    );
    drop(second);
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}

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
async fn terminal_paste_uses_the_current_pty_mode_over_legacy_and_v2() {
    use ResponsePayload::{Ok, PaneSpawned, WorkspaceCreated};
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest};

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, shutdown_rx) = oneshot::channel::<()>();
    let daemon = tokio::spawn(server.serve(async {
        let _ = shutdown_rx.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let WorkspaceCreated(workspace) = send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "terminal-paste".into(),
            root_dir: dir.path().to_owned(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected workspace");
    };
    let PaneSpawned(pane) = send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: workspace.id,
            role: PaneRole::Agent,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "stty raw -echo; printf '\\033[?2004h'; dd bs=1 count=15 of=wrapped 2>/dev/null; \
                 printf '\\033[?2004l'; dd bs=1 count=3 of=plain 2>/dev/null; \
                 printf '\\033[?2004h'; dd bs=1 count=15 of=typed-wrapped 2>/dev/null; \
                 printf '\\033[?2004l'; dd bs=1 count=3 of=typed-plain 2>/dev/null"
                    .into(),
            ]),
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

    let wrapped = &b"\x1b[200~a\nb\x1b[201~"[..];
    let plain = &b"a b"[..];
    for (enabled, path, expected, typed) in [
        (true, "wrapped", wrapped, false),
        (false, "plain", plain, false),
        (true, "typed-wrapped", wrapped, true),
        (false, "typed-plain", plain, true),
    ] {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = send_rpc(
                    &mut client,
                    3,
                    ClientMessage::GetSnapshot { pane_id: pane.id },
                )
                .await;
                let ResponsePayload::Snapshot(snapshot) = response else {
                    panic!("expected grid snapshot");
                };
                if snapshot.terminal_modes.bracketed_paste == enabled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("terminal paste mode did not update");
        let input = "a\x1b[201~\nb";
        let request = if typed {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: Some(uuid::Uuid::new_v4()),
                session_id: None,
                request: ActionRequest::TerminalPaste {
                    pane_id: pane.id,
                    text: input.into(),
                },
            }))
        } else {
            ClientMessage::Paste {
                pane_id: pane.id,
                data: input.as_bytes().to_vec(),
            }
        };
        let reply = send_rpc(&mut client, 4, request).await;
        if typed {
            assert!(matches!(reply, ResponsePayload::ActionV2(reply) if reply.result == Ok.into()));
        } else {
            assert_eq!(reply, Ok);
        }
        let path = dir.path().join(path);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if std::fs::read(&path).is_ok_and(|bytes| bytes == expected) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("unexpected bytes in {path:?}: {:?}", std::fs::read(&path)));
    }
    let _ = shutdown.send(());
    daemon.await.unwrap().unwrap();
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
        },
    )
    .await;
    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

fn run_git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("git command should execute");
    assert!(
        output.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn graceful_shutdown_finishes_legacy_worktree_registration() {
    check_shutdown_during_worktree_registration(|repo_dir| {
        ClientMessage::CreateWorktreeWorkspace {
            repo_dir,
            branch: "draining".into(),
            create_branch: true,
            env: HashMap::new(),
        }
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn graceful_shutdown_finishes_typed_worktree_registration() {
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions};
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest, BranchIntent};

    check_shutdown_during_worktree_registration(|repo_dir| {
        ClientMessage::ExecuteActionV2(Box::new(ActionCall {
            request_id: Some(uuid::Uuid::new_v4()),
            session_id: None,
            request: ActionRequest::CreateWorktree {
                repo_dir,
                branch: "draining".into(),
                intent: BranchIntent::Create,
                options: PaneProvisionOptions {
                    agent: DefaultAgent::Shell,
                    cols: 80,
                    rows: 24,
                    launch_project_commands: false,
                },
            },
        }))
    })
    .await;
}

#[cfg(unix)]
async fn check_shutdown_during_worktree_registration(
    create: impl FnOnce(PathBuf) -> ClientMessage,
) {
    use daedalusd::persistence::StateStore;
    use std::os::unix::fs::PermissionsExt;
    use tokio::time::{sleep, timeout};

    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init", "-b", "main"]);
    run_git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial commit",
        ],
    );
    let started = dir.path().join("checkout-started");
    let release = dir.path().join("checkout-release");
    let hooks = dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    for (key, path) in [
        ("core.hooksPath", &hooks),
        ("daedalus.checkoutStarted", &started),
        ("daedalus.checkoutRelease", &release),
    ] {
        run_git(&repo, &["config", key, path.to_str().unwrap()]);
    }
    let hook = hooks.join("post-checkout");
    std::fs::write(
        &hook,
        r#"#!/bin/sh
set -eu
started=$(git config --get daedalus.checkoutStarted)
release=$(git config --get daedalus.checkoutRelease)
: > "$started"
while [ ! -f "$release" ]; do
    sleep 0.02
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o700)).unwrap();

    let sock = dir.path().join("daemon.sock");
    let state_path = dir.path().join("state.json");
    let server = DaemonServer::bind_with_options(
        sock.clone(),
        dir.path().join("runtime"),
        None,
        Some(state_path.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    let worktrees = dir.path().join("worktrees");
    server.set_worktrees_dir(worktrees.clone());
    let (shutdown, shutdown_rx) = oneshot::channel::<()>();
    let (shutdown_seen, seen) = oneshot::channel();
    let mut serving = tokio::spawn(server.serve(async move {
        let _ = shutdown_rx.await;
        let _ = shutdown_seen.send(());
    }));

    let deadline = Duration::from_secs(3);
    let mut client = timeout(deadline, IpcStream::connect(&sock))
        .await
        .unwrap()
        .unwrap();
    timeout(
        deadline,
        write_frame(
            &mut client,
            &Request {
                id: 1,
                payload: create(repo.clone()),
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    timeout(deadline, async {
        while !started.is_file() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the admitted request should reach Git's post-checkout hook");
    timeout(
        deadline,
        write_frame(
            &mut client,
            &Request {
                id: 2,
                payload: ClientMessage::CreateWorkspace {
                    name: "queued after Git".into(),
                    root_dir: repo,
                    env: HashMap::new(),
                },
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();

    shutdown.send(()).unwrap();
    timeout(deadline, seen).await.unwrap().unwrap();
    let before_release = timeout(Duration::from_millis(200), &mut serving).await;
    std::fs::write(&release, "").unwrap();
    assert!(
        before_release.is_err(),
        "shutdown should wait for the admitted worktree request"
    );
    timeout(Duration::from_secs(15), serving)
        .await
        .expect("shutdown should finish after the checkout hook is released")
        .unwrap()
        .unwrap();
    let state = StateStore::new(state_path).load().unwrap();
    let [workspace] = state.workspaces.as_slice() else {
        panic!("only the admitted worktree should be registered");
    };
    assert!(
        workspace
            .root_dir
            .canonicalize()
            .unwrap()
            .starts_with(worktrees.canonicalize().unwrap())
    );
    run_git(
        &workspace.root_dir,
        &["show-ref", "--verify", "refs/heads/draining"],
    );
}

#[cfg(unix)]
#[tokio::test]
async fn graceful_shutdown_persists_a_close_after_compose_teardown() {
    use daedalusd::persistence::StateStore;
    use std::os::unix::fs::PermissionsExt;
    use tokio::time::{sleep, timeout};

    let dir = TempDir::new().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("compose.yaml"), "services: {}\n").unwrap();
    let docker = dir.path().join("docker");
    std::fs::write(
        &docker,
        r#"#!/bin/sh
set -eu
test "$*" = "compose -p shutdown-test down"
: > "$DAEDALUS_TEST_TEARDOWN_DIR/started"
while [ ! -f "$DAEDALUS_TEST_TEARDOWN_DIR/release" ]; do
    sleep 0.02
done
: > "$DAEDALUS_TEST_TEARDOWN_DIR/completed"
"#,
    )
    .unwrap();
    std::fs::set_permissions(docker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    let socket = dir.path().join("daemon.sock");
    let state_path = dir.path().join("state.json");
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .arg("--socket")
        .arg(&socket)
        .arg("--events-socket")
        .arg(dir.path().join("events.sock"))
        .arg("--runtime-dir")
        .arg(dir.path().join("runtime"))
        .arg("--state-file")
        .arg(&state_path)
        .env("PATH", path)
        .env("DAEDALUS_TEST_TEARDOWN_DIR", dir.path())
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .env_remove("DAEDALUS_HUMAN_TOKEN")
        .env_remove("DAEDALUS_AUTOMATION_TOKEN")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Duration::from_secs(5);
    let mut client = timeout(deadline, async {
        loop {
            if let Ok(stream) = IpcStream::connect(&socket).await {
                break stream;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("daemon startup timed out");
    let ResponsePayload::WorkspaceCreated(created) = timeout(
        deadline,
        send_rpc(
            &mut client,
            1,
            ClientMessage::CreateWorkspace {
                name: "shutdown-test".into(),
                root_dir: workspace.clone(),
                env: HashMap::new(),
            },
        ),
    )
    .await
    .unwrap() else {
        panic!("expected workspace");
    };
    assert_eq!(
        created.compose_project_name.as_deref(),
        Some("shutdown-test")
    );
    let store = StateStore::new(state_path);
    assert_eq!(store.load().unwrap().workspaces[0].id, created.id);

    // Keep an idle connection so EOF confirms that shutdown has stopped intake.
    let mut idle = timeout(deadline, IpcStream::connect(&socket))
        .await
        .unwrap()
        .unwrap();
    timeout(deadline, send_rpc(&mut idle, 1, ClientMessage::Ping))
        .await
        .unwrap();
    timeout(
        deadline,
        write_frame(
            &mut client,
            &Request {
                id: 2,
                payload: ClientMessage::CloseWorkspace {
                    id: created.id,
                    compose_down: true,
                    remove_worktree: false,
                    force_remove_worktree: false,
                },
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    timeout(deadline, async {
        while !dir.path().join("started").is_file() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("workspace close should reach the fake Compose teardown");

    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(daemon.id().unwrap() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let idle_result = timeout(deadline, read_frame::<_, ServerMessage>(&mut idle)).await;
    let before_release = timeout(Duration::from_millis(200), daemon.wait()).await;
    std::fs::write(dir.path().join("release"), "").unwrap();
    assert!(
        matches!(idle_result, Ok(Ok(None))),
        "idle peer should disconnect"
    );
    assert!(before_release.is_err(), "shutdown should wait for teardown");
    let status = timeout(deadline, daemon.wait())
        .await
        .expect("daemon should finish after Compose teardown is released")
        .unwrap();
    assert!(status.success(), "daemon exited with {status}");
    assert!(dir.path().join("completed").is_file());
    assert!(workspace.is_dir());
    assert!(
        store.load().unwrap().workspaces.is_empty(),
        "a successful Compose teardown should durably close the workspace"
    );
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
        },
    )
    .await;

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn external_status_ingests_via_ndjson_socket_and_rpc() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let events_sock = dir.path().join("events.sock");
    let runtime = dir.path().join("runtime");
    let ws_dir = dir.path().join("project");
    std::fs::create_dir_all(&ws_dir).unwrap();

    std::fs::write(
        ws_dir.join(".daedalus.toml"),
        r#"[[status_providers]]
id = "ci"
statuses = ["build", "test"]
[[sidebar_widgets]]
title = "Checks"
provider = "ci"
statuses = ["build", "test"]
"#,
    )
    .unwrap();

    let server = DaemonServer::bind_with_events_socket(
        sock.clone(),
        runtime,
        Some(events_sock.clone()),
        test_supervisor(),
    )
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
            name: "project".to_string(),
            root_dir: ws_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected response: {other:?}"),
    };

    // Subscribe on a dedicated listener stream so send_rpc on `client` cannot swallow events
    let mut sub_client = IpcStream::connect(&sock).await.unwrap();
    send_rpc(
        &mut sub_client,
        2,
        ClientMessage::Subscribe {
            pane_ids: None,
            project_setup_events: false,
        },
    )
    .await;

    // Malformed records and oversized lines must not prevent a later status on the same connection.
    let mut hook_stream = IpcStream::connect(&events_sock).await.unwrap();
    let mut records = Vec::from(&b"\xff\n \ninvalid json\n"[..]);
    for event in [
        serde_json::json!({"label": "missing source"}),
        serde_json::json!({"source": "missing label"}),
        serde_json::json!({"kind": "clear"}),
        serde_json::json!({"kind": "agent_state"}),
        serde_json::json!({"kind": "agent_state", "state": "invalid"}),
        serde_json::json!({"kind": "unsupported"}),
        serde_json::json!({"source": "oversized", "root_dir": ws_dir, "label": "x".repeat(72_000)}),
    ] {
        records.extend(serde_json::to_vec(&event).unwrap());
        records.push(b'\n');
    }
    // EOF terminates this final record without a trailing newline.
    records.extend(
        serde_json::to_vec(&serde_json::json!({
            "source": "phrourion",
            "root_dir": ws_dir,
            "level": "warn",
            "label": "3 dirty",
            "detail": "2 modified, 1 untracked"
        }))
        .unwrap(),
    );
    hook_stream.write_all(&records).await.unwrap();
    hook_stream.shutdown().await.unwrap();
    drop(hook_stream);

    // 2. Send PublishExternalStatus RPC for cassandra
    send_rpc(
        &mut client,
        3,
        ClientMessage::PublishExternalStatus {
            workspace_id: Some(ws.id),
            root_dir: None,
            source: "cassandra".to_string(),
            level: StatusLevel::Error,
            label: "retry 3/5".to_string(),
            detail: Some("rate limited".to_string()),
        },
    )
    .await;

    // Assert both ExternalStatusUpdated events arrive on the subscribed client
    let mut seen_sources = HashMap::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while seen_sources.len() < 2 {
            match read_frame::<_, ServerMessage>(&mut sub_client)
                .await
                .unwrap()
            {
                Some(ServerMessage::Event(ServerEvent::ExternalStatusUpdated {
                    workspace_id,
                    status,
                })) if workspace_id == ws.id => {
                    seen_sources.insert(status.source.clone(), status);
                }
                Some(ServerMessage::Event(_)) => continue,
                other => panic!("unexpected message while waiting for status events: {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for ExternalStatusUpdated events");

    let phrourion = seen_sources.get("phrourion").unwrap();
    assert_eq!(phrourion.level, StatusLevel::Warn);
    assert_eq!(phrourion.label, "3 dirty");
    assert_eq!(phrourion.detail.as_deref(), Some("2 modified, 1 untracked"));

    let cassandra = seen_sources.get("cassandra").unwrap();
    assert_eq!(cassandra.level, StatusLevel::Error);
    assert_eq!(cassandra.label, "retry 3/5");
    assert_eq!(cassandra.detail.as_deref(), Some("rate limited"));

    // Assert both appear in ListWorkspaces
    let workspaces = match send_rpc(&mut client, 4, ClientMessage::ListWorkspaces).await {
        ResponsePayload::Workspaces(list) => list,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].external_statuses.len(), 2);
    assert!(
        workspaces[0]
            .external_statuses
            .iter()
            .any(|s| s.source == "phrourion" && s.label == "3 dirty")
    );
    assert!(
        workspaces[0]
            .external_statuses
            .iter()
            .any(|s| s.source == "cassandra" && s.label == "retry 3/5")
    );

    let manifest = workspaces[0].manifest.as_ref().unwrap();
    assert_eq!(manifest.status_providers[0].id, "ci");
    assert_eq!(manifest.sidebar_widgets[0].statuses, ["build", "test"]);
    for (request_id, source) in [(5, "ci.build"), (6, "ci.test")] {
        send_rpc(
            &mut client,
            request_id,
            ClientMessage::PublishExternalStatus {
                workspace_id: Some(ws.id),
                root_dir: None,
                source: source.into(),
                level: StatusLevel::Ok,
                label: "Passed".into(),
                detail: None,
            },
        )
        .await;
    }
    send_rpc(
        &mut client,
        7,
        ClientMessage::ClearExternalStatus {
            workspace_id: Some(ws.id),
            root_dir: None,
            source: "ci.test".into(),
        },
    )
    .await;
    let ResponsePayload::Workspaces(updated) =
        send_rpc(&mut client, 8, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected a workspace list after clearing one channel");
    };
    let statuses = &updated[0].external_statuses;
    assert_eq!(statuses.len(), 3);
    assert!(statuses.iter().any(|status| status.source == "ci.build"));
    assert!(!statuses.iter().any(|status| status.source == "ci.test"));

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
    #[cfg(unix)]
    assert!(
        !events_sock.exists(),
        "events.sock should be removed on daemon shutdown"
    );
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
async fn project_manifest_loads_commands_merges_env_reserves_extra_ports_and_tolerates_malformed_toml()
 {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let valid_dir = dir.path().join("valid-proj");
    std::fs::create_dir_all(&valid_dir).unwrap();
    std::fs::write(valid_dir.join(".env"), "PORT=16000\n").unwrap();
    std::fs::write(
        valid_dir.join(".daedalus.toml"),
        r#"
[agent]
preset = "codex"
command = ["codex", "--full-auto"]

[service]
command = ["docker", "compose", "up"]

[runner]
command = ["cargo", "test", "--workspace"]

[ports]
extra = [16080]

[env]
MANIFEST_ONLY = "from_toml"
CALLER_OVERRIDES = "from_toml"
"#,
    )
    .unwrap();

    let malformed_dir = dir.path().join("malformed-proj");
    std::fs::create_dir_all(&malformed_dir).unwrap();
    std::fs::write(malformed_dir.join(".daedalus.toml"), "[agent\nbroken =").unwrap();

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
    let ws0 = match send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "valid-0".to_string(),
            root_dir: valid_dir.clone(),
            env: HashMap::from([("CALLER_OVERRIDES".to_string(), "from_caller".to_string())]),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    let manifest = ws0.manifest.expect("manifest should be returned");
    assert_eq!(manifest.agent_preset.as_deref(), Some("codex"));
    assert_eq!(
        manifest.agent_command,
        Some(vec!["codex".to_string(), "--full-auto".to_string()])
    );
    assert_eq!(
        manifest.service_command,
        Some(vec![
            "docker".to_string(),
            "compose".to_string(),
            "up".to_string()
        ])
    );
    assert_eq!(
        manifest.runner_command,
        Some(vec![
            "cargo".to_string(),
            "test".to_string(),
            "--workspace".to_string()
        ])
    );
    assert_eq!(
        ws0.injected_env.get("MANIFEST_ONLY").map(String::as_str),
        Some("from_toml")
    );
    assert_eq!(
        ws0.injected_env.get("CALLER_OVERRIDES").map(String::as_str),
        Some("from_caller")
    );

    // Block port 16180 (16080 + 100) so slot 1 must bump past 100 to 200 because of extra_ports.
    let blocker = std::net::TcpListener::bind(("127.0.0.1", 16180))
        .expect("port 16180 must be free before blocking");
    let ws1 = match send_rpc(
        &mut client,
        2,
        ClientMessage::CreateWorkspace {
            name: "valid-1".to_string(),
            root_dir: valid_dir,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    drop(blocker);
    assert_eq!(ws1.slot_index, 1);
    assert_eq!(ws1.port_offset, 200);
    assert_eq!(
        ws1.injected_env.get("PORT").map(String::as_str),
        Some("16200")
    );

    // Malformed .daedalus.toml must fall back cleanly to manifest: None.
    let ws_bad = match send_rpc(
        &mut client,
        3,
        ClientMessage::CreateWorkspace {
            name: "malformed".to_string(),
            root_dir: malformed_dir,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ws_bad.manifest, None);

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
        },
    )
    .await;
    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn set_agent_state_and_hook_events_broadcast_and_clear_status() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let events_sock = dir.path().join("events.sock");
    let runtime = dir.path().join("runtime");
    let ws_dir = dir.path().join("agent-proj");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let server = DaemonServer::bind_with_events_socket(
        sock.clone(),
        runtime,
        Some(events_sock.clone()),
        test_supervisor(),
    )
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
            name: "agent-ws".to_string(),
            root_dir: ws_dir.clone(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected response: {other:?}"),
    };

    let agent_pane = match send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Agent,
            command: Some(sleep_command()),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(agent_pane.agent_state, Some(AgentState::Idle));

    let runner_pane = match send_rpc(
        &mut client,
        3,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(sleep_command()),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(runner_pane.agent_state, None);

    // Explicitly setting state on a non-Agent pane must fail cleanly.
    let non_agent_err = send_rpc_result(
        &mut client,
        4,
        ClientMessage::SetAgentState {
            pane_id: Some(runner_pane.id),
            workspace_id: None,
            root_dir: None,
            state: AgentState::Thinking,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(non_agent_err, ProtoError::InvalidRequest(_)));

    let mut sub_client = IpcStream::connect(&sock).await.unwrap();
    send_rpc(
        &mut sub_client,
        10,
        ClientMessage::Subscribe {
            pane_ids: None,
            project_setup_events: false,
        },
    )
    .await;

    // 1. SetAgentState RPC targeting workspace_id
    let resp = send_rpc(
        &mut client,
        5,
        ClientMessage::SetAgentState {
            pane_id: None,
            workspace_id: Some(ws.id),
            root_dir: None,
            state: AgentState::WaitingForApproval,
        },
    )
    .await;
    assert_eq!(resp, ResponsePayload::Ok);

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(ServerMessage::Event(ServerEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            })) = read_frame::<_, ServerMessage>(&mut sub_client)
                .await
                .unwrap()
                && workspace_id == ws.id
                && pane_id == agent_pane.id
                && state == AgentState::WaitingForApproval
            {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for AgentStateChanged from RPC");

    // 2. events.sock agent_state + status + clear_status ingestion
    let mut hook_stream = IpcStream::connect(&events_sock).await.unwrap();
    let payload = format!(
        "{}\n{}\n{}\n",
        serde_json::json!({
            "kind": "agent_state",
            "root_dir": ws_dir,
            "state": "thinking"
        }),
        serde_json::json!({
            "kind": "status",
            "root_dir": ws_dir,
            "source": "phrourion",
            "level": "warn",
            "label": "2 dirty"
        }),
        serde_json::json!({
            "kind": "clear_status",
            "workspace_id": ws.id,
            "source": "phrourion"
        }),
    );
    hook_stream.write_all(payload.as_bytes()).await.unwrap();
    hook_stream.shutdown().await.unwrap();
    drop(hook_stream);

    let mut saw_thinking = false;
    let mut saw_status_set = false;
    let mut saw_status_cleared = false;
    tokio::time::timeout(Duration::from_secs(3), async {
        while !(saw_thinking && saw_status_set && saw_status_cleared) {
            match read_frame::<_, ServerMessage>(&mut sub_client)
                .await
                .unwrap()
            {
                Some(ServerMessage::Event(ServerEvent::AgentStateChanged {
                    workspace_id,
                    pane_id,
                    state: AgentState::Thinking,
                })) if workspace_id == ws.id && pane_id == agent_pane.id => {
                    saw_thinking = true;
                }
                Some(ServerMessage::Event(ServerEvent::ExternalStatusUpdated {
                    workspace_id,
                    status,
                })) if workspace_id == ws.id && status.source == "phrourion" => {
                    if status.label == "2 dirty" {
                        saw_status_set = true;
                    } else if status.label.is_empty() {
                        saw_status_cleared = true;
                    }
                }
                Some(ServerMessage::Event(_)) => continue,
                other => panic!("unexpected message: {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for hook events");

    let listed = match send_rpc(&mut client, 6, ClientMessage::ListWorkspaces).await {
        ResponsePayload::Workspaces(list) => list,
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(listed.len(), 1);
    assert!(listed[0].external_statuses.is_empty());
    let listed_agent = listed[0]
        .panes
        .iter()
        .find(|p| p.id == agent_pane.id)
        .unwrap();
    assert_eq!(listed_agent.agent_state, Some(AgentState::Thinking));

    // 3. ClearExternalStatus RPC removes published status and broadcasts ExternalStatusUpdated
    send_rpc(
        &mut client,
        7,
        ClientMessage::PublishExternalStatus {
            workspace_id: Some(ws.id),
            root_dir: None,
            source: "cassandra".to_string(),
            level: StatusLevel::Error,
            label: "rate limited".to_string(),
            detail: None,
        },
    )
    .await;
    let clear_resp = send_rpc(
        &mut client,
        8,
        ClientMessage::ClearExternalStatus {
            workspace_id: None,
            root_dir: Some(ws_dir.clone()),
            source: "cassandra".to_string(),
        },
    )
    .await;
    assert_eq!(clear_resp, ResponsePayload::Ok);

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(ServerMessage::Event(ServerEvent::ExternalStatusUpdated {
                workspace_id,
                status,
            })) = read_frame::<_, ServerMessage>(&mut sub_client)
                .await
                .unwrap()
                && workspace_id == ws.id
                && status.source == "cassandra"
                && status.label.is_empty()
            {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for ClearExternalStatus broadcast");

    let listed_after_clear = match send_rpc(&mut client, 9, ClientMessage::ListWorkspaces).await {
        ResponsePayload::Workspaces(list) => list,
        other => panic!("unexpected response: {other:?}"),
    };
    assert!(listed_after_clear[0].external_statuses.is_empty());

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
        },
    )
    .await;
    assert!(repo_dir.is_dir());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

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

fn interactive_shell_for_action_test() -> Vec<String> {
    #[cfg(unix)]
    {
        vec!["/bin/sh".to_string()]
    }
    #[cfg(windows)]
    {
        vec!["cmd.exe".to_string(), "/Q".to_string()]
    }
}

#[tokio::test]
async fn run_workspace_action_sends_command_to_target_pane() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::write(
        ws_dir.join(".daedalus.toml"),
        r#"
[[actions]]
id = "runner-echo"
label = "Runner Echo"
target = "runner"
command = "echo RUNNER_ACTION_OK"

[[actions]]
id = "agent-prompt"
label = "Agent Prompt"
target = "agent"
command = "AGENT_ACTION_OK"

[[actions]]
id = "service-cmd"
label = "Service Cmd"
target = "service"
command = "echo SVC_ACTION_OK"
"#,
    )
    .unwrap();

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
            name: "actions-ws".to_string(),
            root_dir: ws_dir,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("unexpected response: {other:?}"),
    };
    let manifest = ws.manifest.expect("manifest should be loaded");
    assert_eq!(manifest.actions.len(), 3);

    // Unknown action returns InvalidRequest
    let unknown_err = send_rpc_result(
        &mut client,
        2,
        ClientMessage::RunWorkspaceAction {
            workspace_id: ws.id,
            action_id: "missing-action".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(unknown_err, ProtoError::InvalidRequest(_)));

    // Missing target pane returns InvalidRequest
    let missing_pane_err = send_rpc_result(
        &mut client,
        3,
        ClientMessage::RunWorkspaceAction {
            workspace_id: ws.id,
            action_id: "service-cmd".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(missing_pane_err, ProtoError::InvalidRequest(_)));

    #[cfg(unix)]
    let exit = ["/bin/sh", "-c", "exit 0"];
    #[cfg(windows)]
    let exit = ["cmd.exe", "/C", "exit"];
    let ResponsePayload::PaneSpawned(exited_runner) = send_rpc(
        &mut client,
        20,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(exit.into_iter().map(String::from).collect()),
            shell: None,
            cols: 120,
            rows: 20,
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected runner to spawn");
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ResponsePayload::Workspaces(workspaces) =
                send_rpc(&mut client, 21, ClientMessage::ListWorkspaces).await
            else {
                panic!("expected workspace list");
            };
            if workspaces[0].panes.iter().any(|pane| {
                pane.id == exited_runner.id
                    && matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. })
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("runner should remain listed after exiting");
    assert!(matches!(
        send_rpc_result(
            &mut client,
            22,
            ClientMessage::RunWorkspaceAction {
                workspace_id: ws.id,
                action_id: "runner-echo".into(),
            },
        )
        .await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("no live runner")
    ));

    let runner_pane = match send_rpc(
        &mut client,
        4,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Runner,
            command: Some(interactive_shell_for_action_test()),
            shell: None,
            cols: 120,
            rows: 20,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("unexpected response: {other:?}"),
    };

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        send_rpc(
            &mut client,
            5,
            ClientMessage::RunWorkspaceAction {
                workspace_id: ws.id,
                action_id: "runner-echo".to_string(),
            },
        )
        .await,
        ResponsePayload::Ok
    );

    let runner_text = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = match send_rpc(
                &mut client,
                6,
                ClientMessage::GetSnapshot {
                    pane_id: runner_pane.id,
                },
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
            if text.lines().any(|line| line.trim() == "RUNNER_ACTION_OK") {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for RUNNER_ACTION_OK in runner pane snapshot");
    assert!(runner_text.contains("RUNNER_ACTION_OK"));

    #[cfg(unix)]
    {
        let agent_pane = match send_rpc(
            &mut client,
            7,
            ClientMessage::SpawnPane {
                workspace_id: ws.id,
                role: PaneRole::Agent,
                command: Some(vec![
                    "/bin/sh".to_string(),
                    "-c".to_string(),
                    "stty raw -echo; printf '\\033[?2004h'; dd bs=1 count=28 of=action-wrapped 2>/dev/null; \
                     printf '\\033[?2004l'; dd bs=1 count=16 of=action-plain 2>/dev/null".to_string(),
                ]),
                shell: None,
                cols: 120,
                rows: 20,
                env: HashMap::new(),
            },
        )
        .await
        {
            ResponsePayload::PaneSpawned(p) => p,
            other => panic!("unexpected response: {other:?}"),
        };

        for (enabled, file, expected) in [
            (
                true,
                "action-wrapped",
                &b"\x1b[200~AGENT_ACTION_OK\x1b[201~\r"[..],
            ),
            (false, "action-plain", &b"AGENT_ACTION_OK\r"[..]),
        ] {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let ResponsePayload::Snapshot(snapshot) = send_rpc(
                        &mut client,
                        8,
                        ClientMessage::GetSnapshot {
                            pane_id: agent_pane.id,
                        },
                    )
                    .await
                    else {
                        panic!("expected agent snapshot");
                    };
                    if snapshot.terminal_modes.bracketed_paste == enabled {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("agent did not switch paste mode");
            assert_eq!(
                send_rpc(
                    &mut client,
                    9,
                    ClientMessage::RunWorkspaceAction {
                        workspace_id: ws.id,
                        action_id: "agent-prompt".into(),
                    },
                )
                .await,
                ResponsePayload::Ok
            );
            let file = ws.root_dir.join(file);
            tokio::time::timeout(Duration::from_secs(5), async {
                while !std::fs::read(&file).is_ok_and(|data| data == expected) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("unexpected action bytes: {:?}", std::fs::read(&file)));
        }
    }

    send_rpc(
        &mut client,
        10,
        ClientMessage::CloseWorkspace {
            id: ws.id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
        },
    )
    .await;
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

async fn start_unix_test_daemon(
    dir: &TempDir,
) -> (PathBuf, oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let sock = dir.path().join("daedalusd.sock");
    let server = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });
    (sock, shutdown_tx, handle)
}

async fn create_ws(
    client: &mut IpcStream,
    id: u64,
    name: &str,
    root: &Path,
) -> daedalus_proto::WorkspaceInfo {
    match send_rpc(
        client,
        id,
        ClientMessage::CreateWorkspace {
            name: name.to_string(),
            root_dir: root.to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("expected WorkspaceCreated, got {other:?}"),
    }
}

async fn close_ws(client: &mut IpcStream, id: u64, ws: daedalus_proto::WorkspaceId) {
    let resp = send_rpc(
        client,
        id,
        ClientMessage::CloseWorkspace {
            id: ws,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
        },
    )
    .await;
    assert_eq!(resp, ResponsePayload::Ok);
}

#[tokio::test]
async fn ping_reports_project_capabilities_and_home() {
    let dir = TempDir::new().unwrap();
    let (sock, shutdown_tx, handle) = start_unix_test_daemon(&dir).await;
    let mut client = IpcStream::connect(&sock).await.unwrap();
    match send_rpc(&mut client, 1, ClientMessage::Ping).await {
        ResponsePayload::Pong(daedalus_proto::PongInfo {
            recent_projects_supported,
            project_setup_supported,
            persistence_health,
            home_dir,
            ..
        }) => {
            assert!(recent_projects_supported);
            assert!(project_setup_supported);
            assert_eq!(
                persistence_health,
                Some(daedalus_proto::PersistenceHealth::NotConfigured)
            );
            assert_eq!(home_dir, std::env::home_dir());
        }
        other => panic!("expected Pong, got {other:?}"),
    }
    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

#[tokio::test]
async fn recent_projects_round_trip() {
    let dir = TempDir::new().unwrap();
    let proj = dir.path().join("recent-proj");
    std::fs::create_dir_all(&proj).unwrap();
    let (sock, shutdown_tx, handle) = start_unix_test_daemon(&dir).await;
    let mut client = IpcStream::connect(&sock).await.unwrap();

    let ws = create_ws(&mut client, 1, "recent-proj", &proj).await;
    close_ws(&mut client, 2, ws.id).await;
    let ResponsePayload::RecentProjects(list) =
        send_rpc(&mut client, 3, ClientMessage::ListRecentProjects).await
    else {
        panic!("expected RecentProjects")
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].root_dir, proj);
    assert!(!list[0].has_setup);

    let ws2 = create_ws(&mut client, 4, "recent-proj", &proj).await;
    let resp = send_rpc(
        &mut client,
        5,
        ClientMessage::SetProjectSetup {
            workspace_id: ws2.id,
            assignments: vec![daedalus_proto::Assignment {
                id: "a1".into(),
                name: "agent".into(),
                role: PaneRole::Agent,
                argv: sleep_command(),
            }],
            expected: None,
        },
    )
    .await;
    assert_eq!(resp, ResponsePayload::Ok);
    close_ws(&mut client, 6, ws2.id).await;
    let ResponsePayload::RecentProjects(list) =
        send_rpc(&mut client, 7, ClientMessage::ListRecentProjects).await
    else {
        panic!("expected RecentProjects")
    };
    assert_eq!(list.len(), 1);
    assert!(list[0].has_setup);

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

#[tokio::test]
async fn project_setup_events_only_reach_opted_in_clients() {
    let dir = TempDir::new().unwrap();
    let proj = dir.path().join("setup-events");
    std::fs::create_dir_all(&proj).unwrap();
    let (sock, shutdown_tx, handle) = start_unix_test_daemon(&dir).await;
    let mut sender = IpcStream::connect(&sock).await.unwrap();
    let ws = create_ws(&mut sender, 1, "setup-events", &proj).await;
    let pane = match send_rpc(
        &mut sender,
        2,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Agent,
            command: Some(sleep_command()),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::PaneSpawned(p) => p,
        other => panic!("expected PaneSpawned, got {other:?}"),
    };

    // opted in (pane-scoped), old-style global, pane-scoped without opt-in
    let mut opted_in = IpcStream::connect(&sock).await.unwrap();
    let mut global_old = IpcStream::connect(&sock).await.unwrap();
    let mut scoped_old = IpcStream::connect(&sock).await.unwrap();
    for (client, id, pane_ids, opt) in [
        (&mut opted_in, 10, Some(vec![pane.id]), true),
        (&mut global_old, 11, None, false),
        (&mut scoped_old, 12, Some(vec![pane.id]), false),
    ] {
        send_rpc(
            client,
            id,
            ClientMessage::Subscribe {
                pane_ids,
                project_setup_events: opt,
            },
        )
        .await;
    }

    let assignments = vec![daedalus_proto::Assignment {
        id: "a1".into(),
        name: "agent".into(),
        role: PaneRole::Agent,
        argv: sleep_command(),
    }];
    let resp = send_rpc(
        &mut sender,
        3,
        ClientMessage::SetProjectSetup {
            workspace_id: ws.id,
            assignments: assignments.clone(),
            expected: None,
        },
    )
    .await;
    assert_eq!(resp, ResponsePayload::Ok);

    // Pane output (a shell banner on Windows) may arrive first; skip it.
    let msg = next_event_until(
        &mut opted_in,
        "opted-in client got no setup event",
        |event| matches!(event, ServerEvent::ProjectSetupChanged { .. }),
    )
    .await;
    assert_eq!(
        msg,
        ServerEvent::ProjectSetupChanged {
            root_dir: proj.clone(),
            assignments,
        }
    );

    let resp = send_rpc(
        &mut sender,
        4,
        ClientMessage::SetAgentState {
            pane_id: Some(pane.id),
            workspace_id: None,
            root_dir: None,
            // A state no output can produce: on Windows the ping output already reads as
            // Thinking, and setting an unchanged state emits no event.
            state: AgentState::Error,
        },
    )
    .await;
    assert_eq!(resp, ResponsePayload::Ok);

    for client in [&mut global_old, &mut scoped_old] {
        // The setup event was broadcast before this agent-state event, so a client that
        // did not opt in must reach the agent-state event without ever seeing it.
        next_event_until(client, "subscribed client got no pane event", |event| {
            assert!(
                !matches!(event, ServerEvent::ProjectSetupChanged { .. }),
                "non-opted-in client must not see ProjectSetupChanged, got {event:?}"
            );
            matches!(
                event,
                ServerEvent::AgentStateChanged {
                    state: AgentState::Error,
                    ..
                }
            )
        })
        .await;
    }

    let _ = shutdown_tx.send(());
    handle.await.unwrap();
}

/// Reads events until `wanted` accepts one, within three seconds overall. Responses and
/// events `wanted` rejects (such as pane output) are skipped.
async fn next_event_until(
    client: &mut IpcStream,
    timeout_message: &str,
    mut wanted: impl FnMut(&ServerEvent) -> bool,
) -> ServerEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let msg = tokio::time::timeout_at(deadline, read_frame::<_, ServerMessage>(client))
            .await
            .expect(timeout_message)
            .unwrap()
            .unwrap();
        if let ServerMessage::Event(event) = msg
            && wanted(&event)
        {
            return event;
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn manifest_wrapped_agents_keep_identity_across_clients() {
    let dir = TempDir::new().unwrap();
    let wrapper = dir.path().join("agent-wrapper");
    let codex = dir.path().join("codex");
    for executable in [&wrapper, &codex] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(executable, "#!/bin/sh\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(
        dir.path().join(".daedalus.toml"),
        "[agent]\npreset = 'Claude'\ncommand = ['./agent-wrapper', 'project agent']\n",
    )
    .unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server.serve(async {
        let _ = rx.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let ResponsePayload::WorkspaceCreated(workspace) = send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "Agent test".into(),
            root_dir: dir.path().into(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected a workspace");
    };
    let ResponsePayload::PaneSpawned(manifest_agent) = send_rpc(
        &mut client,
        2,
        ClientMessage::EnsureDefaultPane {
            workspace_id: workspace.id,
            role: PaneRole::Agent,
            command: workspace.manifest.unwrap().agent_command,
            cols: 80,
            rows: 24,
        },
    )
    .await
    else {
        panic!("expected the manifest agent");
    };
    assert_eq!(manifest_agent.launch_preset.as_deref(), Some("claude"));

    let mut fresh_client = IpcStream::connect(&socket).await.unwrap();
    let ResponsePayload::Workspaces(workspaces) =
        send_rpc(&mut fresh_client, 1, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected a fresh workspace list");
    };
    let existing = workspaces[0]
        .panes
        .iter()
        .find(|pane| pane.id == manifest_agent.id)
        .unwrap();
    assert_eq!(existing.launch_preset.as_deref(), Some("claude"));

    for (index, (command, expected)) in [
        (Some(vec!["./codex".into()]), Some("codex")),
        (
            Some(vec!["./agent-wrapper".into(), "different argv".into()]),
            None,
        ),
        (None, Some("shell")),
    ]
    .into_iter()
    .enumerate()
    {
        let ResponsePayload::PaneSpawned(pane) = send_rpc(
            &mut client,
            (index + 3) as u64,
            ClientMessage::SpawnPane {
                workspace_id: workspace.id,
                role: PaneRole::Agent,
                command,
                cols: 80,
                rows: 24,
                shell: None,
                env: HashMap::new(),
            },
        )
        .await
        else {
            panic!("expected agent pane");
        };
        assert_eq!(pane.launch_preset.as_deref(), expected);
    }
    drop(client);
    drop(fresh_client);
    let _ = shutdown.send(());
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn cargo_widget_snapshots_survive_reconnect_and_process_exit() {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname='widget_fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(server.serve(async {
        let _ = rx.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let ResponsePayload::WorkspaceCreated(ws) = send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "cargo".into(),
            root_dir: project.clone(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected workspace")
    };
    for (command, source, expected) in [
        ("test", "#[test] fn first(){assert!(true);}", "Passed"),
        ("check", "fn unused() {}", "Passed"),
        ("check", "pub fn broken()->u32 { false }", "Failed"),
    ] {
        std::fs::write(project.join("src/lib.rs"), source).unwrap();
        let ResponsePayload::PaneSpawned(pane) = send_rpc(
            &mut client,
            2,
            ClientMessage::SpawnPane {
                workspace_id: ws.id,
                role: PaneRole::Runner,
                command: Some(vec![
                    "cargo".into(),
                    command.into(),
                    "--workspace".into(),
                    "--offline".into(),
                ]),
                cols: 100,
                rows: 24,
                shell: None,
                env: HashMap::from([(
                    "CARGO_TARGET_DIR".into(),
                    project.join("target").to_string_lossy().into_owned(),
                )]),
            },
        )
        .await
        else {
            panic!("expected runner")
        };
        let preset = match command {
            "test" => daedalus_proto::CARGO_TEST_PRESET,
            "check" => daedalus_proto::CARGO_CHECK_PRESET,
            _ => unreachable!(),
        };
        assert_eq!(pane.launch_preset.as_deref(), Some(preset));
        let mut fresh_client = IpcStream::connect(&socket).await.unwrap();
        for connection in [&mut client, &mut fresh_client] {
            let ResponsePayload::Workspaces(workspaces) =
                send_rpc(connection, 3, ClientMessage::ListWorkspaces).await
            else {
                panic!("expected workspace list")
            };
            let refreshed = workspaces
                .iter()
                .find(|workspace| workspace.id == ws.id)
                .and_then(|workspace| workspace.panes.iter().find(|p| p.id == pane.id))
                .expect("runner appears in both workspace lists");
            assert_eq!(refreshed.launch_preset.as_deref(), Some(preset));
        }
        client = fresh_client;
        let insight = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let ResponsePayload::Snapshot(s) = send_rpc(
                    &mut client,
                    3,
                    ClientMessage::GetSnapshot { pane_id: pane.id },
                )
                .await
                else {
                    panic!("expected snapshot")
                };
                if let Some(i) = s.insight
                    && matches!(i.phase.as_str(), "Failed" | "Passed" | "Stopped")
                {
                    break i;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(insight.phase, expected, "{insight:?}");
        if command == "test" {
            assert_eq!(insight.passed, 1);
        } else if expected == "Failed" {
            assert!(insight.diagnostic.unwrap().contains("E0308"));
        } else {
            assert_eq!(insight.warnings, 1);
        }
    }
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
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
async fn opted_in_client_reconciles_workspace_and_pane_membership() {
    async fn expect_membership(stream: &mut IpcStream) {
        let event = tokio::time::timeout(
            Duration::from_secs(5),
            read_frame::<_, ServerMessage>(stream),
        )
        .await
        .expect("membership event did not arrive")
        .unwrap()
        .unwrap();
        assert_eq!(
            event,
            ServerMessage::Event(ServerEvent::WorkspaceMembershipChanged)
        );
    }

    async fn legacy_request(
        stream: &mut IpcStream,
        id: u64,
        payload: ClientMessage,
    ) -> ResponsePayload {
        write_frame(stream, &Request { id, payload }).await.unwrap();
        let Some(ServerMessage::Response {
            id: reply_id,
            result,
        }) = read_frame(stream).await.unwrap()
        else {
            panic!("legacy connection received an event it did not opt into");
        };
        assert_eq!(reply_id, id);
        result.unwrap()
    }

    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daemon.sock");
    let daemon = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (stop, done) = oneshot::channel();
    let daemon = tokio::spawn(daemon.serve(async {
        let _ = done.await;
    }));
    let mut watcher = IpcStream::connect(&sock).await.unwrap();
    let mut legacy = IpcStream::connect(&sock).await.unwrap();

    assert!(matches!(
        send_rpc(&mut watcher, 1, ClientMessage::Ping).await,
        ResponsePayload::Pong(daedalus_proto::PongInfo {
            workspace_membership_supported: true,
            ..
        })
    ));
    assert_eq!(
        send_rpc(&mut watcher, 2, ClientMessage::WatchWorkspaceMembership).await,
        ResponsePayload::Ok
    );
    assert_eq!(
        legacy_request(
            &mut legacy,
            1,
            ClientMessage::Subscribe {
                pane_ids: Some(vec![]),
                project_setup_events: false,
            }
        )
        .await,
        ResponsePayload::Ok
    );
    let ResponsePayload::WorkspaceCreated(workspace) = legacy_request(
        &mut legacy,
        2,
        ClientMessage::CreateManualWorkspace {
            name: "Membership".into(),
            root_dir: dir.path().to_path_buf(),
        },
    )
    .await
    else {
        panic!("expected workspace");
    };
    expect_membership(&mut watcher).await;
    let ResponsePayload::PaneSpawned(first) = legacy_request(
        &mut legacy,
        3,
        ClientMessage::SpawnPane {
            workspace_id: workspace.id,
            role: PaneRole::Agent,
            command: Some(sleep_command()),
            shell: None,
            cols: 80,
            rows: 24,
            env: Default::default(),
        },
    )
    .await
    else {
        panic!("expected pane");
    };
    expect_membership(&mut watcher).await;
    assert!(
        matches!(send_rpc(&mut watcher, 3, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(list) if list[0].panes[0].id == first.id)
    );
    let ResponsePayload::PaneSpawned(second) = legacy_request(
        &mut legacy,
        4,
        ClientMessage::ReplaceAgentPane {
            workspace_id: workspace.id,
            old_pane_id: Some(first.id),
            command: Some(sleep_command()),
            cols: 80,
            rows: 24,
        },
    )
    .await
    else {
        panic!("expected replacement");
    };
    expect_membership(&mut watcher).await;
    assert!(
        matches!(send_rpc(&mut watcher, 4, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(list) if list[0].panes.len() == 1 && list[0].panes[0].id == second.id)
    );
    assert_eq!(
        legacy_request(
            &mut legacy,
            5,
            ClientMessage::ClosePane { pane_id: second.id }
        )
        .await,
        ResponsePayload::Ok
    );
    expect_membership(&mut watcher).await;
    assert!(
        matches!(send_rpc(&mut watcher, 5, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(list) if list[0].panes.is_empty())
    );
    assert_eq!(
        legacy_request(
            &mut legacy,
            6,
            ClientMessage::CloseWorkspace {
                id: workspace.id,
                compose_down: false,
                remove_worktree: false,
                force_remove_worktree: false,
            }
        )
        .await,
        ResponsePayload::Ok
    );
    expect_membership(&mut watcher).await;
    assert!(
        matches!(send_rpc(&mut watcher, 6, ClientMessage::ListWorkspaces).await,
        ResponsePayload::Workspaces(list) if list.is_empty())
    );

    write_frame(
        &mut legacy,
        &Request {
            id: 7,
            payload: ClientMessage::Ping,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        read_frame::<_, ServerMessage>(&mut legacy).await.unwrap(),
        Some(ServerMessage::Response {
            id: 7,
            result: Ok(ResponsePayload::Pong(_))
        })
    ));
    drop(watcher);
    drop(legacy);
    stop.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn workbench_watch_tracks_only_the_selected_workspace_and_rejects_invalid_widget_requests() {
    use daedalus_proto::WorkspaceId;
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetDisplay, WidgetField, WorkspaceDocument,
    };

    let root = TempDir::new().unwrap();
    let socket = root.path().join("daemon.sock");
    let daemon = DaemonServer::bind_with_supervisor(
        socket.clone(),
        root.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (stop, stopped) = oneshot::channel();
    let daemon = tokio::spawn(daemon.serve(async {
        let _ = stopped.await;
    }));

    let exercise = async {
        let mut watcher = IpcStream::connect(&socket).await.unwrap();
        let mut writer = IpcStream::connect(&socket).await.unwrap();
        let missing = WorkspaceId::new();
        assert_eq!(
            send_rpc_result(
                &mut watcher,
                1,
                ClientMessage::WatchWorkbench {
                    workspace_id: missing
                }
            )
            .await,
            Err(ProtoError::WorkspaceNotFound(missing)),
        );

        let mut workspaces = Vec::new();
        for (request_id, name) in [(2, "First"), (3, "Second")] {
            let ResponsePayload::WorkspaceCreated(info) = send_rpc(
                &mut writer,
                request_id,
                ClientMessage::CreateManualWorkspace {
                    root_dir: root.path().to_path_buf(),
                    name: name.into(),
                },
            )
            .await
            else {
                panic!("expected a workspace")
            };
            workspaces.push((info.id, name));
        }

        for (revision, watched_idx) in [(0, 0), (1, 1)] {
            let (watched, _) = workspaces[watched_idx];
            assert!(matches!(
                send_rpc(&mut watcher, 2, ClientMessage::WatchWorkbench { workspace_id: watched }).await,
                ResponsePayload::Workbench(state) if state.revision == revision
            ));
            for (workspace_id, name) in [workspaces[1 - watched_idx], workspaces[watched_idx]] {
                let update = ClientMessage::UpdateWorkbench {
                    workspace_id,
                    revision,
                    document: WorkspaceDocument::new(name.into()),
                    layout_only: false,
                    edit: None,
                };
                assert!(matches!(
                    send_rpc(&mut writer, 4, update).await,
                    ResponsePayload::Workbench(state) if state.revision == revision + 1
                ));
            }
            // The two committed events share one broadcast stream. The watched event
            // confirms the forwarder has already processed the other workspace's event.
            assert_eq!(
                next_event_until(&mut watcher, "workbench invalidation", |event| {
                    matches!(event, ServerEvent::WorkbenchChanged { .. })
                })
                .await,
                ServerEvent::WorkbenchChanged {
                    workspace_id: watched,
                    revision: revision + 1
                },
            );
        }

        let workspace_id = workspaces[0].0;
        let invalid = [
            ClientMessage::PreviewWidget {
                workspace_id,
                name: "Invalid preview".into(),
                definition: WidgetDefinition {
                    display: WidgetDisplay {
                        summary: vec![WidgetField {
                            source: "missing".into(),
                            field: "label".into(),
                            label: None,
                        }],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            ClientMessage::GetWidgetResults {
                workspace_id,
                refresh: Some("missing".into()),
            },
            ClientMessage::InvokeWidgetAction {
                workspace_id,
                widget: "missing".into(),
                action: "logs".into(),
            },
        ];
        for request in invalid {
            assert!(matches!(
                send_rpc_result(&mut watcher, 3, request).await,
                Err(ProtoError::InvalidRequest(message)) if message.contains("missing")
            ));
        }
        assert_eq!(
            send_rpc(
                &mut watcher,
                4,
                ClientMessage::GetWidgetResults {
                    workspace_id,
                    refresh: None
                }
            )
            .await,
            ResponsePayload::WidgetResults(vec![]),
        );
    };
    tokio::time::timeout(Duration::from_secs(10), exercise)
        .await
        .expect("workbench IPC stalled");

    stop.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn rejected_snapshot_reports_temporary_workspace_changes() {
    for bytes in [b"bad json".as_slice(), br#"{"version":999}"#] {
        let dir = TempDir::new().unwrap();
        let sock = dir.path().join("test.sock");
        let state = dir.path().join("state.json");
        std::fs::write(&state, bytes).unwrap();
        let server = DaemonServer::bind_with_options(
            sock.clone(),
            dir.path().join("runtime"),
            None,
            Some(state.clone()),
            test_supervisor(),
        )
        .await
        .unwrap();
        let (shutdown, done) = oneshot::channel();
        let task = tokio::spawn(server.serve(async {
            let _ = done.await;
        }));
        let mut client = IpcStream::connect(&sock).await.unwrap();
        assert!(matches!(
            send_rpc(
                &mut client,
                1,
                ClientMessage::CreateManualWorkspace {
                    name: "temporary".into(),
                    root_dir: dir.path().to_owned()
                }
            )
            .await,
            ResponsePayload::WorkspaceCreated(_)
        ));
        let mut reconnect = IpcStream::connect(&sock).await.unwrap();
        let pong = send_rpc(&mut reconnect, 1, ClientMessage::Ping).await;
        assert_eq!(std::fs::read(state).unwrap(), bytes);
        assert!(matches!(
            pong,
            ResponsePayload::Pong(daedalus_proto::PongInfo {
                persistence_health: Some(
                    daedalus_proto::PersistenceHealth::TemporarySnapshotRejected
                ),
                ..
            })
        ));
        shutdown.send(()).unwrap();
        task.await.unwrap().unwrap();
    }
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

#[tokio::test]
async fn v2_reconnect_reconciles_the_workspace_before_retrying_an_accepted_request() {
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
    use uuid::Uuid;

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daedalusd.sock");
    let mut server = DaemonServer::bind_with_options(
        socket.clone(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
    )
    .await
    .unwrap();
    server
        .configure_action_credentials(None, Some("automation-fixture".into()))
        .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut first = IpcStream::connect(&socket).await.unwrap();
    let auth = ClientMessage::Authenticate {
        token: "automation-fixture".into(),
    };
    assert_eq!(
        send_rpc(&mut first, 1, auth.clone()).await,
        ResponsePayload::Ok
    );
    let start = match send_rpc(
        &mut first,
        2,
        ClientMessage::ReadActionEventsV2 { after: None },
    )
    .await
    {
        ResponsePayload::ActionEventsV2(page) => page.cursor,
        other => panic!("unexpected action event response: {other:?}"),
    };
    let mutation = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: ActionRequest::CreateWorkspaceOnly {
            name: "Recovered".into(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::from([("FIXTURE_VALUE".into(), "private-value".into())]),
        },
    }));
    write_frame(
        &mut first,
        &Request {
            id: 3,
            payload: mutation.clone(),
        },
    )
    .await
    .unwrap();
    drop(first);

    let mut reconnect = IpcStream::connect(&socket).await.unwrap();
    assert_eq!(send_rpc(&mut reconnect, 1, auth).await, ResponsePayload::Ok);
    let mut next_id = 2;
    let workspace_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = send_rpc(&mut reconnect, next_id, ClientMessage::ListWorkspaces).await;
            next_id += 1;
            if let ResponsePayload::Workspaces(items) = response
                && let [created] = &items[..]
            {
                break created.id;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("accepted mutation should complete after disconnect");

    let retry = send_rpc(&mut reconnect, next_id, mutation).await;
    assert!(matches!(&retry, ResponsePayload::ActionV2(reply)
        if matches!(&reply.result, ActionValue::Rpc(value)
            if matches!(value.as_ref(), ResponsePayload::WorkspaceCreated(info)
                if info.id == workspace_id && info.injected_env.is_empty()))));
    let events = send_rpc(
        &mut reconnect,
        next_id + 1,
        ClientMessage::ReadActionEventsV2 { after: Some(start) },
    )
    .await;
    let ResponsePayload::ActionEventsV2(events) = events else {
        panic!("expected v2 events");
    };
    let created: Vec<_> = events
        .events
        .iter()
        .filter(|event| event.action == "workspace.create")
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].workspace_id, Some(workspace_id));
    assert_eq!(
        created[0].origin,
        daedalus_proto::actions::ActionOrigin::AutomationAuthenticated
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private-value")
    );
    shutdown.send(()).unwrap();
    server_task.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn v2_workspace_and_terminal_actions_observe_the_same_pty() {
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions};
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest as Action, ActionValue};
    use uuid::Uuid;

    let directory = TempDir::new().unwrap();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    image::save_buffer(
        project.join("preview.png"),
        &[16, 32, 64, 255],
        1,
        1,
        image::ColorType::Rgba8,
    )
    .unwrap();
    let socket = directory.path().join("daemon.sock");
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let session_id = Uuid::new_v4();
    let mut id = 0;
    let mut call = async |action: Action| {
        id += 1;
        let action_id = action.id();
        let request_id = action.mutates().then(Uuid::new_v4);
        let reply = send_rpc(
            &mut client,
            id,
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id,
                session_id: Some(session_id),
                request: action,
            })),
        )
        .await;
        match reply {
            ResponsePayload::ActionV2(reply) => {
                record_framed_action(
                    "v2_workspace_and_terminal_actions_observe_the_same_pty",
                    action_id,
                );
                reply.result
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    };
    assert!(matches!(
        call(Action::InspectSession {}).await,
        ActionValue::Session(info) if info.session_id == session_id
    ));
    let options = PaneProvisionOptions {
        agent: DefaultAgent::Shell,
        cols: 80,
        rows: 24,
        launch_project_commands: false,
    };
    let ActionValue::Provisioned(created) = call(Action::CreateWorkspace {
        name: "Terminal parity".into(),
        root_dir: project.clone(),
        options,
        env: None,
    })
    .await
    else {
        panic!("expected provisioned workspace")
    };
    let workspace_id = created.workspace_id;
    assert_eq!(created.outcomes.len(), 3);
    assert!(
        matches!(call(Action::WorkspaceList {}).await, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::Workspaces(workspaces)
            if workspaces.len() == 1 && workspaces[0].id == workspace_id))
    );
    assert!(
        matches!(call(Action::InspectWorkspace { workspace_id }).await, ActionValue::Workspace(state)
        if state.workbench_revision == 0 && state.workspace.panes.len() == 3)
    );
    assert!(
        matches!(call(Action::InspectSetup { root_dir: project.clone(), executables: vec!["sh".into()] })
        .await, ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::SetupInspection(_)))
    );
    assert!(
        matches!(call(Action::PreviewImage { workspace_id, path: "preview.png".into() })
        .await, ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::ImagePreview(image)
            if image.valid() && image.rgba == [16, 32, 64, 255]))
    );

    let ActionValue::Rpc(spawned) = call(Action::SpawnPane {
        workspace_id,
        role: PaneRole::Runner,
        command: None,
        shell: Some("/bin/sh".into()),
        cols: 80,
        rows: 24,
        env: Default::default(),
    })
    .await
    else {
        panic!("expected spawned pane")
    };
    let ResponsePayload::PaneSpawned(pane) = *spawned else {
        panic!("expected live Runner pane")
    };
    let pane_id = pane.id;
    assert!(
        matches!(call(Action::TakeResizeOwnership { pane_id }).await,
        ActionValue::ResizeOwner { owner: Some(owner) } if owner == session_id)
    );
    let resize = Action::TerminalResize {
        pane_id,
        cols: 101,
        rows: 31,
    };
    let mut observer = IpcStream::connect(&socket).await.unwrap();
    assert!(matches!(
        send_rpc_result(
            &mut observer,
            1,
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: Some(Uuid::new_v4()),
                request: resize.clone(),
            })),
        )
        .await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("resize ownership")
    ));
    let ActionValue::Terminal(initial) = call(Action::TerminalUpdates {
        pane_id,
        after: None,
    })
    .await
    else {
        panic!("expected initial terminal grid")
    };
    let initial = initial.snapshot.unwrap();
    assert_eq!((initial.cols, initial.rows), (80, 24));
    let earlier = initial.seq;
    assert_eq!(call(resize).await, ActionValue::from(ResponsePayload::Ok));
    assert_eq!(
        call(Action::TerminalInput {
            pane_id,
            text: "printf '%s\\n' 'daedalus-'parity".into(),
            submit: true,
        })
        .await,
        ActionValue::from(ResponsePayload::Ok)
    );

    let snapshot = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let ActionValue::Rpc(reply) = call(Action::TerminalSnapshot { pane_id }).await else {
                panic!("expected grid snapshot")
            };
            let ResponsePayload::Snapshot(snapshot) = *reply else {
                panic!("expected full grid")
            };
            if snapshot.rows_data.iter().any(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    == "daedalus-parity"
            }) {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the same PTY should execute the input");
    assert_eq!((snapshot.cols, snapshot.rows), (101, 31));
    assert!(snapshot.seq > earlier);
    assert!(
        matches!(call(Action::TerminalUpdates { pane_id, after: Some(earlier) }).await,
        ActionValue::Terminal(update) if update.resize_owner == Some(session_id)
            && (update.snapshot.is_some() || !update.deltas.is_empty()))
    );
    assert!(
        matches!(call(Action::SearchPane { pane_id, query: "daedalus-parity".into(), case_sensitive: true }).await,
        ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::SearchMatches { matches, .. }
            if matches.len() == 1))
    );
    assert_eq!(
        call(Action::ClosePane { pane_id }).await,
        ActionValue::from(ResponsePayload::Ok)
    );
    assert_eq!(
        call(Action::CloseWorkspace {
            workspace_id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
        })
        .await,
        ActionValue::from(ResponsePayload::Ok)
    );
    assert!(
        matches!(call(Action::RecentProjects {}).await, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::RecentProjects(projects)
            if projects.iter().any(|entry| entry.root_dir.canonicalize().ok() == project.canonicalize().ok())))
    );
    shutdown.send(()).unwrap();
    server_task.await.unwrap().unwrap();
}

#[path = "daemon_integration/typed_workbench.rs"]
mod typed_workbench;

#[tokio::test]
async fn client_local_ipc_routes_privately_and_reconciles_disconnect() {
    use daedalus_proto::actions_v2::client_local::{
        ClientCommand, ClientReply, Completion, DocumentKind, Output, Receipt, Status,
    };
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
    use uuid::Uuid;

    async fn execute(stream: &mut IpcStream, call: ActionCall) -> Result<ActionValue, ProtoError> {
        let action_id = call.request.id();
        match send_rpc_result(stream, 7, ClientMessage::ExecuteActionV2(Box::new(call))).await? {
            ResponsePayload::ActionV2(reply) => {
                record_framed_action(
                    "client_local_ipc_routes_privately_and_reconciles_disconnect",
                    action_id,
                );
                Ok(reply.result)
            }
            reply => panic!("Unexpected reply: {reply:?}"),
        }
    }

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut requester = IpcStream::connect(&socket).await.unwrap();
    let mut desktop = IpcStream::connect(&socket).await.unwrap();
    let mut other = IpcStream::connect(&socket).await.unwrap();
    let session_id = Uuid::new_v4();
    for (client, id) in [(&mut desktop, session_id), (&mut other, Uuid::new_v4())] {
        assert_eq!(
            send_rpc(
                client,
                1,
                ClientMessage::RegisterDesktopClient { session_id: id }
            )
            .await,
            ResponsePayload::Ok
        );
    }
    assert!(
        send_rpc_result(
            &mut requester,
            1,
            ClientMessage::RegisterDesktopClient { session_id }
        )
        .await
        .is_err()
    );
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(session_id),
        request: ActionRequest::PickOpen {
            kind: DocumentKind::Workspace,
        },
    };
    let ActionValue::ClientReceipt(receipt) = execute(&mut requester, call.clone()).await.unwrap()
    else {
        panic!("receipt")
    };
    assert_eq!(
        execute(&mut requester, call.clone()).await.unwrap(),
        ActionValue::ClientReceipt(receipt.clone())
    );
    assert!(
        execute(
            &mut requester,
            ActionCall {
                request: ActionRequest::ClipboardWriteText {
                    text: "another payload".into()
                },
                ..call.clone()
            }
        )
        .await
        .is_err()
    );
    assert!(
        execute(
            &mut requester,
            ActionCall {
                request_id: Some(Uuid::new_v4()),
                request: ActionRequest::ClipboardWriteText {
                    text: "é".repeat(131_073)
                },
                ..call.clone()
            }
        )
        .await
        .is_err()
    );
    let poll = ClientMessage::LocalClient(ClientCommand::Poll);
    assert_eq!(
        send_rpc(&mut other, 2, poll.clone()).await,
        ResponsePayload::LocalClient(ClientReply::Prompt(None))
    );
    let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
        send_rpc(&mut desktop, 2, poll.clone()).await
    else {
        panic!("prompt")
    };
    let status = |receipt| ActionCall {
        request_id: None,
        session_id: None,
        request: ActionRequest::ClientRequestStatus { receipt },
    };
    assert!(
        execute(&mut requester, status(Receipt(call.request_id.unwrap())))
            .await
            .is_err()
    );
    assert!(
        execute(&mut requester, status(Receipt(prompt.approval_id)))
            .await
            .is_err()
    );
    assert_eq!(
        execute(&mut requester, status(receipt.clone()))
            .await
            .unwrap(),
        ActionValue::ClientStatus(Status::Pending)
    );
    let approval_id = prompt.approval_id;
    let begin = ClientMessage::LocalClient(ClientCommand::Begin { approval_id });
    let finish = ClientMessage::LocalClient(ClientCommand::Finish {
        approval_id,
        outcome: Completion::Completed(Output::SelectedFile {
            basename: "private.toml".into(),
            text: "private-text".into(),
        }),
    });
    assert!(send_rpc_result(&mut other, 3, begin.clone()).await.is_err());
    assert!(
        send_rpc_result(&mut desktop, 3, finish.clone())
            .await
            .is_err()
    );
    send_rpc(&mut desktop, 4, begin).await;
    assert_eq!(
        execute(&mut requester, status(receipt.clone()))
            .await
            .unwrap(),
        ActionValue::ClientStatus(Status::Running)
    );
    assert!(
        send_rpc_result(&mut other, 4, finish.clone())
            .await
            .is_err()
    );
    drop(desktop);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if execute(&mut requester, status(receipt.clone()))
                .await
                .unwrap()
                == ActionValue::ClientStatus(Status::Indeterminate)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        execute(&mut requester, call).await.unwrap(),
        ActionValue::ClientReceipt(receipt)
    );
    let mut replacement = IpcStream::connect(&socket).await.unwrap();
    send_rpc(
        &mut replacement,
        1,
        ClientMessage::RegisterDesktopClient { session_id },
    )
    .await;
    assert_eq!(
        send_rpc(&mut replacement, 2, poll).await,
        ResponsePayload::LocalClient(ClientReply::Prompt(None))
    );
    assert!(send_rpc_result(&mut replacement, 3, finish).await.is_err());

    let editor_path = dir.path().join("preview.txt");
    std::fs::write(&editor_path, "first line\nsecond line\n").unwrap();
    for request in [
        ActionRequest::PickSave {
            kind: DocumentKind::Workspace,
            basename: "workspace.toml".into(),
            text: "version = 1\nname = 'Saved workspace'\n".into(),
        },
        ActionRequest::OpenEditor {
            path: editor_path,
            line: Some(2),
            column: Some(3),
        },
        ActionRequest::OpenUrl {
            url: "https://example.invalid/review".into(),
        },
    ] {
        let call = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: Some(session_id),
            request: request.clone(),
        };
        let ActionValue::ClientReceipt(receipt) = execute(&mut requester, call).await.unwrap()
        else {
            panic!("expected a receipt for {}", request.id());
        };
        let poll = ClientMessage::LocalClient(ClientCommand::Poll);
        assert_eq!(
            send_rpc(&mut other, 5, poll.clone()).await,
            ResponsePayload::LocalClient(ClientReply::Prompt(None))
        );
        let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
            send_rpc(&mut replacement, 5, poll).await
        else {
            panic!("expected a desktop prompt for {}", request.id());
        };
        assert_eq!(prompt.request, request);
        let approval_id = prompt.approval_id;
        send_rpc(
            &mut replacement,
            6,
            ClientMessage::LocalClient(ClientCommand::Begin { approval_id }),
        )
        .await;
        send_rpc(
            &mut replacement,
            7,
            ClientMessage::LocalClient(ClientCommand::Finish {
                approval_id,
                outcome: Completion::Completed(Output::Done),
            }),
        )
        .await;
        assert_eq!(
            execute(&mut requester, status(receipt)).await.unwrap(),
            ActionValue::ClientStatus(Status::Completed(Output::Done))
        );
    }
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}
