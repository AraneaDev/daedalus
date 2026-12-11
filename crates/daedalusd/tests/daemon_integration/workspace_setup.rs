use super::{
    create_ws, next_event_until, send_rpc, send_rpc_result, sleep_command, start_unix_test_daemon,
    test_supervisor,
};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    AgentState, ClientMessage, PaneRole, ProtoError, ResponsePayload, ServerEvent,
};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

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
            remove_clean_team_worktrees: false,
        },
    )
    .await;
    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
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
            remove_clean_team_worktrees: false,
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
