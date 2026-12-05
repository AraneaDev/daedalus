use super::{send_rpc, send_rpc_result, sleep_command, test_supervisor};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    AgentState, ClientMessage, PaneRole, ProtoError, ResponsePayload, ServerEvent, ServerMessage,
    StatusLevel, read_frame,
};
use daedalusd::server::DaemonServer;
use std::collections::HashMap;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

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
