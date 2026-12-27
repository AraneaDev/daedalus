//! Handshake and setup routing against a fake daemon. Every wait is bounded.

use super::rpc::RpcConnection;
use super::test_support::ipc_pair;
use super::{
    AssignmentLaunch, BridgeConfig, UiCommand, UiEvent, UiEventSink, handle_command,
    initialize_session, session_loop, setup,
};
use crate::agent_preset::AgentPreset;
use crate::assignments::{self, Assignment};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, RecentProject, Request, ResponsePayload, ServerEvent,
    ServerMessage, WorkspaceId, read_frame, write_frame,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const WAIT: Duration = Duration::from_secs(5);

struct ChannelSink(mpsc::UnboundedSender<UiEvent>);
impl UiEventSink for ChannelSink {
    fn emit(&self, event: UiEvent) {
        let _ = self.0.send(event);
    }
}

fn pong(supported: bool) -> ResponsePayload {
    ResponsePayload::Pong(daedalus_proto::PongInfo {
        version: "test".into(),
        vt_backend: "vt".into(),
        isolation_mode: "none".into(),
        inspect_setup_supported: true,
        recent_projects_supported: supported,
        project_setup_supported: supported,
        image_preview_supported: supported,
        paste_supported: supported,
        default_pane_fallback_supported: supported,
        persistence_health: supported.then_some(daedalus_proto::PersistenceHealth::Durable),
        home_dir: supported.then(|| PathBuf::from("/home/test")),
        ..Default::default()
    })
}

#[tokio::test]
async fn launch_hint_only_fills_missing_agent_metadata_for_older_daemons() {
    let (client, _server) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(client, sink.clone());
    let pane = daedalus_proto::PaneSummary {
        assignment_id: None,
        id: daedalus_proto::PaneId::new(),
        workspace_id: WorkspaceId::new(),
        role: PaneRole::Agent,
        status: daedalus_proto::PaneStatus::Idle,
        cols: 80,
        rows: 24,
        cwd: None,
        last_exit_code: None,
        has_failure_trace: false,
        pinned: false,
        program_status: None,
        agent_state: None,
        tab_activity: None,
        launch_preset: None,
        default_shell_fallback: None,
        session_name: None,
    };
    for (supported, reported, expected) in [
        (false, None, Some("claude")),
        (false, Some("codex"), Some("codex")),
        (true, None, None),
        (true, Some("codex"), Some("codex")),
    ] {
        conn.capabilities.agent_launch_metadata_supported = supported;
        let mut summary = pane.clone();
        summary.launch_preset = reported.map(str::to_owned);
        super::workspace::emit_spawned_pane(
            &conn,
            &sink,
            summary,
            Some(AgentPreset::Claude),
            super::PaneSelection::Unspecified,
        );
        let UiEvent::PaneSpawned {
            summary,
            select_tab,
        } = events.try_recv().unwrap()
        else {
            panic!("expected pane registration");
        };
        assert_eq!(select_tab, super::PaneSelection::Unspecified);
        assert_eq!(summary.launch_preset.as_deref(), expected);
    }
    conn.close().await;
}

fn recent() -> RecentProject {
    RecentProject {
        name: "demo".into(),
        root_dir: PathBuf::from("/work/demo"),
        last_used: 7,
        has_setup: true,
    }
}

fn assignment(name: &str) -> Assignment {
    Assignment {
        id: "a".into(),
        name: name.into(),
        role: PaneRole::Runner,
        argv: vec!["true".into()],
    }
}

#[derive(serde::Serialize)]
enum PongFrame<'a, P> {
    Response {
        id: u64,
        result: Result<&'a P, daedalus_proto::ProtoError>,
    },
}

/// Answers requests like a daemon would and reports each request it received.
fn fake_daemon<P: serde::Serialize + Send + Sync + 'static>(
    mut stream: IpcStream,
    pong: P,
) -> (
    tokio::task::JoinHandle<()>,
    mpsc::UnboundedReceiver<ClientMessage>,
    mpsc::UnboundedSender<ServerEvent>,
) {
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<ServerEvent>();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                request = read_frame::<_, Request>(&mut stream) => {
                    let Ok(Some(request)) = request else { return };
                    if request.payload == ClientMessage::Ping {
                        let _ = seen_tx.send(request.payload);
                        let reply = PongFrame::Response { id: request.id, result: Ok(&pong) };
                        if write_frame(&mut stream, &reply).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    let result = match &request.payload {
                        ClientMessage::PreviewImage {path, ..} if path == "sample.png" => ResponsePayload::ImagePreview(daedalus_proto::rpc::ImagePreview{width:1,height:1,rgba:vec![0,0,0,255]}),
                        ClientMessage::ListWorkspaces => ResponsePayload::Workspaces(vec![]),
                        ClientMessage::ListRecentProjects => {
                            ResponsePayload::RecentProjects(vec![recent()])
                        }
                        _ => ResponsePayload::Ok,
                    };
                    let _ = seen_tx.send(request.payload);
                    let reply = ServerMessage::Response { id: request.id, result: Ok(result) };
                    if write_frame(&mut stream, &reply).await.is_err() {
                        return;
                    }
                }
                Some(event) = event_rx.recv() => {
                    if write_frame(&mut stream, &ServerMessage::Event(event)).await.is_err() {
                        return;
                    }
                }
            }
        }
    });
    (task, seen_rx, event_tx)
}

fn config() -> BridgeConfig {
    BridgeConfig {
        socket_path: PathBuf::from("unused"),
        auth_token: None,
        initial_dir: PathBuf::from("/"),
        bootstrap_explicit_dir: false,
        default_agent: AgentPreset::default(),
        auto_spawn_daemon: false,
    }
}

async fn handshake<P: serde::Serialize + Send + Sync + 'static>(
    pong: P,
) -> (
    RpcConnection,
    mpsc::UnboundedReceiver<UiEvent>,
    Vec<UiEvent>,
    tokio::task::JoinHandle<()>,
    mpsc::UnboundedReceiver<ClientMessage>,
    mpsc::UnboundedSender<ServerEvent>,
) {
    let (client, server) = ipc_pair().await;
    let (task, seen, events) = fake_daemon(server, pong);
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    let mut conn = RpcConnection::new(client, Arc::clone(&sink));
    let (session, _keep) = watch::channel(None);
    let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
    let mut bootstrapped = false;
    tokio::time::timeout(
        WAIT,
        initialize_session(
            &mut conn,
            &config(),
            &sink,
            &mut bootstrapped,
            &session,
            cmd_tx,
        ),
    )
    .await
    .expect("handshake timed out")
    .expect("handshake failed");
    let mut emitted = Vec::new();
    while let Ok(event) = ui_rx.try_recv() {
        emitted.push(event);
    }
    (conn, ui_rx, emitted, task, seen, events)
}

#[tokio::test]
async fn phase_12_host_protocol_change_before_activation_blocks_session() {
    let (client, server) = ipc_pair().await;
    let mut response = pong(true);
    let ResponsePayload::Pong(ref mut info) = response else {
        unreachable!()
    };
    info.action_api_version = Some(99);
    let (_task, mut seen, _events) = fake_daemon(server, response);
    let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    let mut conn = RpcConnection::new(client, Arc::clone(&sink));
    let (session, keep) = watch::channel(None);
    let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
    let mut bootstrapped = false;
    let result = tokio::time::timeout(
        WAIT,
        initialize_session(
            &mut conn,
            &config(),
            &sink,
            &mut bootstrapped,
            &session,
            cmd_tx,
        ),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    assert!(keep.borrow().is_none());
    assert_eq!(drain(&mut seen), vec![ClientMessage::Ping]);
}

fn drain(seen: &mut mpsc::UnboundedReceiver<ClientMessage>) -> Vec<ClientMessage> {
    let mut all = Vec::new();
    while let Ok(message) = seen.try_recv() {
        all.push(message);
    }
    all
}

#[tokio::test]
async fn resolving_import_conflicts_requires_the_negotiated_daemon_capability() {
    for supported in [false, true] {
        let mut legacy_pong = serde_json::json!({
            "Pong": {
                "version": "legacy",
                "vt_backend": "vt",
                "isolation_mode": "none",
                "workbench_supported": true
            }
        });
        if supported {
            legacy_pong["Pong"]["resolved_import_preview_supported"] = serde_json::json!(true);
        }
        let (conn, _, emitted, task, mut seen, _) = handshake(legacy_pong).await;
        assert!(
            emitted
                .iter()
                .any(|event| matches!(event, UiEvent::WorkbenchCapability(true)))
        );
        assert!(drain(&mut seen).contains(&ClientMessage::Ping));

        let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
        let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
        let workspace_id = WorkspaceId::new();
        let operation = super::WorkbenchOperation::ImportPreview(uuid::Uuid::new_v4());
        let request = ClientMessage::ResolveWorkspaceImport {
            workspace_id,
            revision: 1,
            incoming: daedalus_proto::workbench::WorkspaceDocument::new("Imported".into()),
            linked: false,
            resolutions: Default::default(),
        };
        tokio::time::timeout(
            WAIT,
            handle_command(
                &conn,
                &sink,
                UiCommand::Workbench {
                    workspace_id,
                    operation: operation.clone(),
                    request: Box::new(request.clone()),
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let UiEvent::Workbench {
            operation: received,
            response,
            ..
        } = ui_rx.try_recv().unwrap()
        else {
            panic!("expected import reply");
        };
        assert_eq!(received, operation);
        if supported {
            assert_eq!(*response, Ok(ResponsePayload::Ok));
            assert_eq!(seen.try_recv().unwrap(), request);
        } else {
            assert!(matches!(*response, Err(message) if message.contains("Upgrade the daemon")));
            assert!(seen.try_recv().is_err());
        }
        conn.close().await;
        task.abort();
    }
}

#[tokio::test]
async fn old_daemon_gets_no_new_requests() {
    let (conn, _ui, emitted, task, mut seen, _events) = handshake(pong(false)).await;
    assert!(!conn.capabilities.default_pane_fallback_supported);

    assert!(emitted.iter().any(|event| matches!(
        event,
        UiEvent::DaemonCapabilities {
            persistence_health: None,
            home_dir: None,
            project_setups: false,
            recent_projects: false,
            agent_board: false,
        }
    )));
    assert!(
        !emitted
            .iter()
            .any(|event| matches!(event, UiEvent::RecentProjectsLoaded(_)))
    );

    let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    // An invalid entry fails local validation, so nothing is written to disk either.
    tokio::time::timeout(
        WAIT,
        setup::apply(
            &conn,
            &sink,
            WorkspaceId::new(),
            vec![assignment("")],
            vec![],
            Default::default(),
            0,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let workspace_id = WorkspaceId::new();
    tokio::time::timeout(
        WAIT,
        handle_command(
            &conn,
            &sink,
            UiCommand::Workbench {
                workspace_id,
                operation: super::WorkbenchOperation::Read,
                request: Box::new(ClientMessage::GetWidgetResults {
                    workspace_id,
                    refresh: None,
                }),
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let requests = drain(&mut seen);
    assert!(requests.iter().any(|message| matches!(
        message,
        ClientMessage::Subscribe {
            project_setup_events: false,
            ..
        }
    )));
    assert!(!requests.iter().any(|message| matches!(
        message,
        ClientMessage::ListRecentProjects
            | ClientMessage::SetProjectSetup { .. }
            | ClientMessage::WatchWorkspaceMembership
            | ClientMessage::GetWidgetResults { .. }
    )));
    conn.close().await;
    task.abort();
}

#[tokio::test]
async fn handshake_publishes_capabilities_before_terminal_readiness() {
    let (conn, _ui, emitted, task, mut seen, _events) = handshake(pong(true)).await;
    assert!(conn.capabilities.default_pane_fallback_supported);
    let order: Vec<&str> = emitted
        .iter()
        .filter_map(|event| match event {
            UiEvent::DaemonCapabilities {
                persistence_health,
                home_dir,
                project_setups,
                recent_projects,
                agent_board: _,
            } => {
                assert_eq!(
                    home_dir.as_deref(),
                    Some(std::path::Path::new("/home/test"))
                );
                assert_eq!(
                    *persistence_health,
                    Some(daedalus_proto::PersistenceHealth::Durable)
                );
                assert!(*project_setups);
                assert!(*recent_projects);
                Some("capabilities")
            }
            UiEvent::RecentProjectsLoaded(_) => Some("recent"),
            UiEvent::WorkspacesLoaded(_) => Some("workspaces"),
            UiEvent::Connected => Some("connected"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["capabilities", "workspaces", "connected"]);
    assert!(drain(&mut seen).iter().any(|message| matches!(
        message,
        ClientMessage::Subscribe {
            project_setup_events: true,
            ..
        }
    )));
    conn.close().await;
    task.abort();
}

#[tokio::test]
async fn apply_stores_setup_on_daemon_when_supported() {
    let (conn, _ui, _emitted, task, mut seen, _events) = handshake(pong(true)).await;
    drain(&mut seen);
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    let workspace_id = WorkspaceId::new();
    let entries = vec![assignment("check")];
    tokio::time::timeout(
        WAIT,
        setup::apply(
            &conn,
            &sink,
            workspace_id,
            entries.clone(),
            vec![],
            Default::default(),
            0,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let sent = drain(&mut seen);
    assert!(sent.iter().any(|message| matches!(
        message,
        ClientMessage::SetProjectSetup { workspace_id: id, assignments: stored, .. }
            if *id == workspace_id && *stored == entries
    )));
    assert!(matches!(
        ui_rx.try_recv(),
        Ok(UiEvent::SetupApplied { error: None, .. })
    ));
    assert!(assignments::load(workspace_id).unwrap().is_empty());
    conn.close().await;
    task.abort();
}

#[tokio::test]
async fn project_setup_change_event_is_forwarded() {
    let (conn, mut ui, _emitted, task, _seen, events) = handshake(pong(true)).await;
    events
        .send(ServerEvent::ProjectSetupChanged {
            root_dir: PathBuf::from("/work/demo"),
            assignments: vec![assignment("check")],
        })
        .unwrap();
    let event = tokio::time::timeout(WAIT, ui.recv())
        .await
        .unwrap()
        .unwrap();
    match event {
        UiEvent::ProjectSetupChanged {
            root_dir,
            assignments,
        } => {
            assert_eq!(root_dir, PathBuf::from("/work/demo"));
            assert_eq!(assignments, vec![assignment("check")]);
        }
        other => panic!("unexpected event {other:?}"),
    }
    conn.close().await;
    task.abort();
}

#[tokio::test]
async fn invalid_setup_on_new_daemon_is_rejected_locally() {
    let (conn, _ui, _emitted, task, mut seen, _events) = handshake(pong(true)).await;
    drain(&mut seen);
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    let workspace_id = WorkspaceId::new();
    let invalid = vec![assignment("")];

    tokio::time::timeout(
        WAIT,
        setup::apply(
            &conn,
            &sink,
            workspace_id,
            invalid.clone(),
            vec![],
            Default::default(),
            0,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(
        ui_rx.try_recv(),
        Ok(UiEvent::SetupApplied { error: Some(_), .. })
    ));
    tokio::time::timeout(
        WAIT,
        handle_command(
            &conn,
            &sink,
            UiCommand::SaveProjectSetup {
                workspace_id,
                assignments: invalid,
                request_id: 42,
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(
        ui_rx.try_recv(),
        Ok(UiEvent::ProjectSetupMigrationFinished {
            request_id: 42,
            result: Err(_),
            ..
        })
    ));
    assert!(
        !drain(&mut seen)
            .iter()
            .any(|message| matches!(message, ClientMessage::SetProjectSetup { .. }))
    );
    conn.close().await;
    task.abort();
}

#[tokio::test]
async fn image_preview_keeps_terminal_input_moving_and_checks_capability_and_reply() {
    use tokio::net::TcpListener;
    for supported in [false, true] {
        tokio::time::timeout(WAIT, async {
            let (mut conn, _, _, daemon, mut seen, _events) = handshake(pong(supported)).await;
            conn.capabilities.recent_projects_supported = false;
            conn.capabilities.workbench_supported = false;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = PathBuf::from(format!("tcp://{}", listener.local_addr().unwrap()));
            let (tx, mut ui) = mpsc::unbounded_channel();
            let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
            let (commands, mut incoming) = mpsc::unbounded_channel();
            let bridge = tokio::spawn(async move {
                session_loop(&mut conn, &sink, &mut incoming, &endpoint, Some("fixture"), Vec::new()).await;
                conn.close().await;
            });
            let workspace_id = WorkspaceId::new();
            let pane_id = PaneId::new();
            for (path, valid) in [("sample.png", true), ("bad.png", false)] {
                let token = uuid::Uuid::new_v4();
                commands
                    .send(UiCommand::PreviewImage {
                        workspace_id,
                        pane_id,
                        token,
                        path: path.into(),
                    })
                    .unwrap();
                if supported {
                    let (mut peer, _) = listener.accept().await.unwrap();
                    let Request { id, payload } = read_frame(&mut peer).await.unwrap().unwrap();
                    assert_eq!(payload, ClientMessage::Authenticate { token: "fixture".into() });
                    write_frame(&mut peer, &ServerMessage::Response { id, result: Ok(ResponsePayload::Ok) })
                        .await.unwrap();
                    let Request { id, payload } = read_frame(&mut peer).await.unwrap().unwrap();
                    assert_eq!(payload, ClientMessage::PreviewImage { workspace_id, path: path.into() });

                    commands.send(UiCommand::SendInput { pane_id, data: b"typing".to_vec() }).unwrap();
                    while !matches!(seen.recv().await.unwrap(), ClientMessage::SendInput { pane_id: target, data } if target == pane_id && data == b"typing") {}

                    let image = daedalus_proto::rpc::ImagePreview {
                        width: 1,
                        height: 1,
                        rgba: if valid { vec![0, 0, 0, 255] } else { vec![] },
                    };
                    write_frame(&mut peer, &ServerMessage::Response { id, result: Ok(ResponsePayload::ImagePreview(image)) })
                        .await.unwrap();
                }
                let UiEvent::ImagePreview { pane_id: target, token: received, result } = ui.recv().await.unwrap() else {
                    panic!("expected image preview response");
                };
                assert_eq!((target, received), (pane_id, token));
                assert_eq!(result.is_ok(), supported && valid);
            }
            commands.send(UiCommand::Shutdown).unwrap();
            bridge.await.unwrap();
            daemon.abort();
        }).await.unwrap();
    }
}

#[tokio::test]
async fn saved_non_runner_launch_negotiates_reviewed_assignment_or_legacy_spawn() {
    use daedalus_proto::actions_v2::ActionRequest;

    for advertised in [true, false] {
        let (client, server) = ipc_pair().await;
        let (task, mut seen, _) = fake_daemon(server, pong(false));
        let sink: Arc<dyn UiEventSink> = Arc::new(super::test_support::NoopSink);
        let mut conn = RpcConnection::new(client, Arc::clone(&sink));
        if advertised {
            conn.capabilities.action_v2_ids = vec!["setup.launch_assignment".into()];
        }
        let workspace_id = WorkspaceId::new();
        let entry = Assignment {
            role: PaneRole::Service,
            ..assignment("Named service")
        };
        let result = tokio::time::timeout(
            WAIT,
            setup::launch_assignment(
                &conn,
                &sink,
                workspace_id,
                entry.clone(),
                AssignmentLaunch::ReviewedAssignment,
                (80, 24),
                0,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(result.is_err());
        let request = seen.try_recv().unwrap();
        if advertised {
            let ClientMessage::ExecuteActionV2(call) = request else {
                panic!("expected a typed saved-assignment launch");
            };
            assert!(call.request_id.is_some());
            assert_eq!(
                call.request,
                ActionRequest::LaunchAssignment {
                    workspace_id,
                    expected: entry,
                    cols: 80,
                    rows: 24,
                }
            );
        } else {
            assert!(matches!(request, ClientMessage::SpawnPane {
                workspace_id: target, role: PaneRole::Service, command: Some(argv), cols: 80, rows: 24, ..
            } if target == workspace_id && argv == entry.argv));
        }
        assert!(seen.try_recv().is_err());
        task.abort();
    }
}

#[tokio::test]
async fn saved_runner_launch_negotiates_identity_without_changing_ad_hoc_launch() {
    for (supported, guarded, launch, expected) in [
        (true, false, AssignmentLaunch::SavedRunner, Some(false)),
        (true, true, AssignmentLaunch::ReviewedRunner, Some(true)),
        (true, false, AssignmentLaunch::ReviewedRunner, None),
        (true, false, AssignmentLaunch::Direct, None),
        (false, false, AssignmentLaunch::SavedRunner, None),
    ] {
        let (client, server) = ipc_pair().await;
        let (task, mut seen, _) = fake_daemon(server, pong(false));
        let (ui_tx, _) = mpsc::unbounded_channel();
        let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
        let mut conn = RpcConnection::new(client, Arc::clone(&sink));
        conn.capabilities.runner_assignment_supported = supported;
        conn.capabilities.guarded_runner_assignment_supported = guarded;
        let workspace_id = WorkspaceId::new();
        let entry = assignment("Runner");
        let result = tokio::time::timeout(
            WAIT,
            setup::launch_assignment(
                &conn,
                &sink,
                workspace_id,
                entry.clone(),
                launch,
                (80, 24),
                0,
                None,
            ),
        )
        .await
        .unwrap();
        // The fake daemon records the request and returns a generic Ok.
        assert!(result.is_err());
        let request = seen.try_recv().unwrap();
        if let Some(checked) = expected {
            assert!(matches!(request, ClientMessage::LaunchRunnerAssignment {
                workspace_id: id, assignment_id, expected, cols: 80, rows: 24,
            } if id == workspace_id && assignment_id == entry.id && expected == checked.then_some(entry)));
        } else {
            assert!(matches!(request, ClientMessage::SpawnPane {
                workspace_id: id, role: PaneRole::Runner, command: Some(argv), cols: 80, rows: 24, ..
            } if id == workspace_id && argv == entry.argv));
        }
        task.abort();
    }
}

#[tokio::test]
async fn saved_shell_preset_uses_default_shell_while_literal_command_keeps_argv() {
    let (client, server) = ipc_pair().await;
    let (task, mut seen, _) = fake_daemon(server, pong(false));
    let (ui_tx, _) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(ui_tx));
    let conn = RpcConnection::new(client, Arc::clone(&sink));
    let workspace_id = WorkspaceId::new();
    for id in ["manifest-agent", "manifest-agent-command", "setup-agent"] {
        let entry = Assignment {
            id: id.into(),
            name: "Shell".into(),
            role: PaneRole::Agent,
            argv: vec!["shell".into()],
        };
        assert!(
            setup::launch_assignment(
                &conn,
                &sink,
                workspace_id,
                entry.clone(),
                AssignmentLaunch::Direct,
                (80, 24),
                0,
                None,
            )
            .await
            .is_err()
        );
        let expected = (id != "manifest-agent").then_some(entry.argv);
        assert!(
            matches!(seen.try_recv().unwrap(), ClientMessage::SpawnPane {
            workspace_id: owner, role: PaneRole::Agent, command, ..
        } if owner == workspace_id && command == expected)
        );
    }
    task.abort();
}

#[tokio::test]
async fn native_create_only_sends_the_typed_workspace_payload() {
    use daedalus_proto::actions_v2::ActionRequest;

    let (client, mut peer) = ipc_pair().await;
    let sink = Arc::new(super::test_support::NoopSink);
    let mut conn = RpcConnection::new(client, sink);
    conn.capabilities
        .action_v2_ids
        .push("workspace.create".into());
    let name = "Unprovisioned project".to_owned();
    let root_dir = PathBuf::from("/projects/unprovisioned");
    let env = Default::default();
    let request = ClientMessage::CreateWorkspace {
        name: name.clone(),
        root_dir: root_dir.clone(),
        env,
    };
    tokio::time::timeout(WAIT, async {
        tokio::join!(conn.call(request), async {
            let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = frame.payload else {
                panic!("expected workspace.create, got {:?}", frame.payload);
            };
            assert!(call.session_id.is_some());
            assert!(call.request_id.is_some());
            assert_eq!(
                call.request,
                ActionRequest::CreateWorkspaceOnly {
                    name,
                    root_dir,
                    env: Default::default(),
                }
            );
            super::test_support::action_reply(&mut peer, frame.id, ResponsePayload::Ok.into())
                .await;
        })
        .0
        .unwrap()
    })
    .await
    .unwrap();
    conn.close().await;
}

#[tokio::test]
async fn native_failure_details_read_the_selected_runner_with_a_typed_request() {
    use daedalus_proto::FailureTrace;
    use daedalus_proto::actions_v2::ActionRequest;

    use daedalus_proto::transport::IpcListener;

    let (client, _primary_peer) = ipc_pair().await;
    let mut conn = RpcConnection::new(client, Arc::new(super::test_support::NoopSink));
    let mut listener = IpcListener::bind(std::path::Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let endpoint = listener.local_endpoint();
    conn.capabilities
        .action_v2_ids
        .push("terminal.failure_trace".into());
    let pane_id = PaneId::new();
    let ticket = uuid::Uuid::new_v4();
    let trace = FailureTrace {
        pane_id,
        command: Some("npm test".into()),
        exit_code: 9,
        cwd: None,
        output: "test failure details".into(),
        captured_at_ms: 7,
        git_branch: None,
        git_diff_stat: None,
        runner_assignment: None,
    };

    let mut inspections = super::inspection::Lane::default();
    assert!(inspections.dispatch(
        &UiCommand::InspectFailureTrace { pane_id, ticket },
        &conn,
        &endpoint,
        None,
    ));
    let event = tokio::time::timeout(WAIT, async {
        let (event, ()) = tokio::join!(inspections.complete(), async {
            let mut peer = listener.accept().await.unwrap();
            let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = frame.payload else {
                panic!("expected terminal.failure_trace, got {:?}", frame.payload);
            };
            assert!(call.request_id.is_none());
            assert_eq!(call.session_id, Some(conn.session_id));
            assert_eq!(call.request, ActionRequest::FailureTrace { pane_id });
            super::test_support::action_reply(
                &mut peer,
                frame.id,
                ResponsePayload::FailureTrace(Some(trace.clone())).into(),
            )
            .await;
        },);
        event
    })
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(
        event,
        UiEvent::RunnerFailureTrace { pane_id: target, ticket: received, result }
            if target == pane_id && received == ticket && *result == Ok(Some(trace))
    ));
    conn.close().await;
}

#[tokio::test]
async fn ime_commits_use_typed_terminal_input_and_preserve_byte_fallbacks() {
    use daedalus_proto::actions_v2::ActionRequest;

    let pane_id = PaneId::new();
    let text = "日本語".to_owned();
    let oversized = "é".repeat(4097);
    let encoding = vec![0x1b, b'[', b'A'];
    let modern = vec!["terminal.input".into(), "terminal.send_bytes".into()];
    for (capabilities, command, typed, legacy) in [
        (
            modern.clone(),
            UiCommand::SendTerminalText {
                pane_id,
                text: text.clone(),
            },
            Some(ActionRequest::TerminalInput {
                pane_id,
                text: text.clone(),
                submit: false,
            }),
            None,
        ),
        (
            vec![],
            UiCommand::SendTerminalText {
                pane_id,
                text: text.clone(),
            },
            None,
            Some(ClientMessage::SendInput {
                pane_id,
                data: text.into_bytes(),
            }),
        ),
        (
            modern.clone(),
            UiCommand::SendTerminalText {
                pane_id,
                text: oversized.clone(),
            },
            Some(ActionRequest::TerminalBytes {
                pane_id,
                data: oversized.into_bytes(),
            }),
            None,
        ),
        (
            modern,
            UiCommand::SendInput {
                pane_id,
                data: encoding.clone(),
            },
            Some(ActionRequest::TerminalBytes {
                pane_id,
                data: encoding,
            }),
            None,
        ),
    ] {
        let (client, mut peer) = ipc_pair().await;
        let sink: Arc<dyn UiEventSink> = Arc::new(super::test_support::NoopSink);
        let mut conn = RpcConnection::new(client, Arc::clone(&sink));
        conn.capabilities.action_v2_ids = capabilities;
        tokio::time::timeout(WAIT, async {
            let (result, ()) = tokio::join!(handle_command(&conn, &sink, command), async {
                let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
                if let Some(expected) = typed {
                    let ClientMessage::ExecuteActionV2(call) = frame.payload else {
                        panic!("expected a typed terminal request, got {:?}", frame.payload);
                    };
                    assert!(call.request_id.is_some());
                    assert_eq!(call.request, expected);
                    super::test_support::action_reply(
                        &mut peer,
                        frame.id,
                        ResponsePayload::Ok.into(),
                    )
                    .await;
                } else {
                    assert_eq!(Some(frame.payload), legacy);
                    write_frame(
                        &mut peer,
                        &ServerMessage::Response {
                            id: frame.id,
                            result: Ok(ResponsePayload::Ok),
                        },
                    )
                    .await
                    .unwrap();
                }
            },);
            result.unwrap();
        })
        .await
        .unwrap();
        conn.close().await;
    }
}

#[tokio::test]
async fn bounded_scrollback_reaches_the_same_oldest_rows_on_current_and_older_daemons() {
    use daedalus_proto::GridRow;
    use daedalus_proto::actions_v2::ActionRequest;

    for (typed, bounded) in [(true, true), (true, false), (false, false)] {
        let (client, _peer) = ipc_pair().await;
        let sink = Arc::new(super::test_support::NoopSink);
        let mut conn = RpcConnection::new(client, sink);
        if typed {
            conn.capabilities
                .action_v2_ids
                .push("terminal.scrollback".into());
        }
        conn.capabilities.bounded_scrollback_offsets_supported = bounded;
        let pane_id = PaneId::new();
        let expected_page = bounded.then_some(daedalus_proto::HistoryPageBounds {
            offset_from_bottom: 244,
            oldest_offset: 244,
            older_offset: 244,
            newer_offset: 0,
        });
        let reply = |first, count| ResponsePayload::ScrollbackRows {
            pane_id,
            total_scrollback: 100,
            page: expected_page,
            rows: (0..count)
                .map(|row_index| GridRow {
                    images: Vec::new(),
                    row_index,
                    abs_row: first + u64::from(row_index),
                    wraps: false,
                    wrap_column: None,
                    links: Vec::new(),
                    cells: Vec::new(),
                })
                .collect(),
        };
        let read = super::terminal_reads::Read::prepare(
            &UiCommand::RequestScrollback {
                pane_id,
                generation: 42,
                offset_from_bottom: 244,
                count: 256,
                live_rows: 400,
            },
            &conn,
        )
        .unwrap();
        let payload = if bounded {
            let ClientMessage::ExecuteActionV2(call) = &read.request else {
                panic!("expected typed scrollback");
            };
            assert_eq!(
                call.request,
                ActionRequest::TerminalScrollback {
                    pane_id,
                    offset_from_bottom: 244,
                    count: 256,
                }
            );
            reply(0, 256)
        } else {
            assert!(matches!(read.request, ClientMessage::GetScrollback {
                pane_id: id,
                offset_from_bottom: 100,
                count: 400,
            } if id == pane_id));
            reply(0, 400)
        };
        let UiEvent::ScrollbackLoaded {
            pane_id: actual,
            generation,
            total_scrollback,
            page,
            rows,
        } = read.reply(payload)
        else {
            panic!("expected the bounded page");
        };
        assert_eq!((actual, generation, total_scrollback), (pane_id, 42, 100));
        assert_eq!(page, expected_page);
        assert_eq!(rows.len(), 256);
        assert_eq!((rows[0].abs_row, rows[255].abs_row), (0, 255));
        conn.close().await;
    }
}

#[tokio::test]
async fn native_anchored_scrollback_preserves_the_absolute_row_and_request_ticket() {
    use daedalus_proto::actions_v2::ActionRequest;

    let (client, _peer) = ipc_pair().await;
    let mut conn = RpcConnection::new(client, Arc::new(super::test_support::NoopSink));
    conn.capabilities
        .action_v2_ids
        .push("terminal.scrollback_at".into());
    let pane_id = PaneId::new();
    let read = super::terminal_reads::Read::prepare(
        &UiCommand::RequestScrollbackAt {
            pane_id,
            ticket: 73,
            abs_row: 103,
            history_generation: 4,
            count: 40,
        },
        &conn,
    )
    .unwrap();

    let ClientMessage::ExecuteActionV2(call) = &read.request else {
        panic!("expected a typed anchored scrollback read");
    };
    assert_eq!(call.session_id, Some(conn.session_id));
    assert!(call.request_id.is_none());
    assert_eq!(
        call.request,
        ActionRequest::TerminalScrollbackAt {
            pane_id,
            abs_row: 103,
            history_generation: 4,
            count: 40,
        }
    );
    let bounds = daedalus_proto::HistoryPageBounds {
        offset_from_bottom: 87,
        oldest_offset: 150,
        older_offset: 127,
        newer_offset: 47,
    };
    assert!(matches!(
        read.reply(ResponsePayload::ScrollbackAt {
            pane_id,
            history_generation: 4,
            total_scrollback: 150,
            offset_from_bottom: Some(87),
            page: Some(bounds),
            rows: Vec::new(),
        }),
        UiEvent::ScrollbackAt { pane_id: actual, ticket: 73, result: Ok(page) }
            if actual == pane_id
                && (page.history_generation, page.total_scrollback, page.offset_from_bottom)
                    == (4, 150, Some(87))
                && page.page == Some(bounds)
    ));
    conn.close().await;
}

#[tokio::test]
async fn recovery_rejected_resume_refreshes_without_automatic_retry() {
    use daedalus_proto::actions_v2::{
        ActionReply, ActionRequest, ActionValue, EventCursor, RecoveryState,
    };
    let (stream, mut peer) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
    let workspace_id = WorkspaceId::new();
    let request = ActionRequest::RecoveryOpen {
        workspace_id,
        pane_id: PaneId::new(),
        resume: true,
        cols: 80,
        rows: 24,
    };
    let cmd = UiCommand::Recovery {
        request: Box::new(request.clone()),
        session: 3,
        navigation: 8,
    };
    handle_command(&conn, &sink, cmd.clone()).await.unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(UiEvent::Recovery { result: Err(_), .. })
    ));
    conn.capabilities.action_v2_ids = [
        "recovery.list",
        "recovery.open",
        "recovery.discard",
        "recovery.history",
        "recovery.clear",
    ]
    .map(str::to_string)
    .to_vec();
    let server = async {
        for expected in [request, ActionRequest::RecoveryList { workspace_id }] {
            let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = frame.payload else {
                panic!("expected typed recovery call")
            };
            assert_eq!(call.request, expected);
            assert_eq!(call.session_id, Some(conn.session_id));
            assert_eq!(call.request_id.is_some(), expected.mutates());
            let result = if expected.mutates() {
                Err(daedalus_proto::ProtoError::InvalidRequest(
                    "resume failed".into(),
                ))
            } else {
                Ok(ResponsePayload::ActionV2(Box::new(ActionReply {
                    cursor: EventCursor {
                        epoch: uuid::Uuid::new_v4(),
                        sequence: 2,
                    },
                    result: ActionValue::Recovery(RecoveryState {
                        reopened: None,
                        tasks: None,
                        entries: vec![],
                        history_enabled: false,
                    }),
                })))
            };
            write_frame(
                &mut peer,
                &ServerMessage::Response {
                    id: frame.id,
                    result,
                },
            )
            .await
            .unwrap();
        }
    };
    tokio::time::timeout(WAIT, async {
        let (result, ()) = tokio::join!(handle_command(&conn, &sink, cmd), server);
        result.unwrap();
    })
    .await
    .unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(UiEvent::Recovery { session: 3, result: Ok(_), notice: Some(message), .. })
            if message.contains("resume failed")
    ));
    conn.close().await;
}

#[tokio::test]
async fn terminal_image_bridge_rejects_reconnect_and_sends_only_one_typed_paste() {
    use daedalus_proto::actions_v2::ActionRequest;
    let (stream, mut peer) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
    conn.capabilities.action_v2_ids = vec!["terminal.paste_image".into()];
    let workspace_id = WorkspaceId::new();
    let pane_id = PaneId::new();
    let cmd = |session| {
        UiCommand::PasteImage(Arc::new(crate::state::ImageUpload {
            remote_host: None,
            session,
            workspace: workspace_id,
            pane: pane_id,
            workspace_name: "Demo".into(),
            terminal_name: "Build".into(),
            navigation: 3,
            png: vec![137, 80, 78, 71],
        }))
    };
    handle_command(&conn, &sink, cmd(uuid::Uuid::new_v4()))
        .await
        .unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(UiEvent::ImagePasted { result: Err(_), .. })
    ));
    let server = async {
        let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
        let ClientMessage::ExecuteActionV2(call) = frame.payload else {
            panic!()
        };
        assert_eq!(
            call.request,
            ActionRequest::TerminalPasteImage {
                workspace_id,
                pane_id,
                png: "iVBORw==".into()
            }
        );
        assert_eq!(call.session_id, Some(conn.session_id));
        write_frame(
            &mut peer,
            &ServerMessage::Response {
                id: frame.id,
                result: Err(daedalus_proto::ProtoError::InvalidRequest(
                    "invalid image".into(),
                )),
            },
        )
        .await
        .unwrap();
    };
    tokio::time::timeout(WAIT, async {
        let (result, ()) = tokio::join!(handle_command(&conn, &sink, cmd(conn.session_id)), server);
        result.unwrap();
    })
    .await
    .unwrap();
    assert!(
        matches!(events.try_recv(),Ok(UiEvent::ImagePasted{result:Err(error),..}) if error.contains("invalid image"))
    );
    conn.close().await;
}

#[tokio::test]
async fn automation_bridge_requires_negotiated_actions_and_the_original_connection() {
    use daedalus_proto::actions_v2::{
        ActionReply, ActionRequest, ActionValue, AutomationState, EventCursor,
    };
    let (stream, mut peer) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
    let workspace_id = WorkspaceId::new();
    let request = ActionRequest::AutomationLifetime {
        workspace_id,
        helper: PaneId::new(),
        stop_with_parent: true,
    };
    let command = |connection| UiCommand::Automation {
        request: Box::new(request.clone()),
        session: 5,
        connection,
    };
    conn.capabilities.action_v2_ids = vec!["automation.status".into(), "automation.rule".into()];
    for connection in [conn.session_id, uuid::Uuid::new_v4()] {
        tokio::time::timeout(WAIT, handle_command(&conn, &sink, command(connection)))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            events.try_recv(),
            Ok(UiEvent::Automation { result: Err(_), .. })
        ));
        if !super::automation::supported(&conn) {
            conn.capabilities
                .action_v2_ids
                .push("automation.lifetime".into());
        }
    }
    let server = async {
        let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
        let ClientMessage::ExecuteActionV2(call) = frame.payload else {
            panic!("expected typed action")
        };
        assert_eq!(call.request, request);
        assert!(call.request_id.is_some());
        assert_eq!(call.session_id, Some(conn.session_id));
        write_frame(
            &mut peer,
            &ServerMessage::Response {
                id: frame.id,
                result: Ok(ResponsePayload::ActionV2(Box::new(ActionReply {
                    cursor: EventCursor {
                        epoch: uuid::Uuid::new_v4(),
                        sequence: 1,
                    },
                    result: ActionValue::Automation(AutomationState::default()),
                }))),
            },
        )
        .await
        .unwrap();
    };
    tokio::time::timeout(WAIT, async {
        let (result, ()) = tokio::join!(
            handle_command(&conn, &sink, command(conn.session_id)),
            server
        );
        result.unwrap();
    })
    .await
    .unwrap();
    assert!(
        matches!(events.try_recv(),Ok(UiEvent::Automation{session:5,result:Ok(_),connection,workspace_id:id}) if id==workspace_id && connection==conn.session_id)
    );
    conn.close().await;
}

#[tokio::test]
async fn close_workspace_never_retries_reviewed_cleanup_as_folder_wide() {
    for typed in [false, true] {
        let (client, mut server) = ipc_pair().await;
        let (tx, _events) = mpsc::unbounded_channel();
        let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
        let mut conn = RpcConnection::new(client, sink.clone());
        if typed {
            conn.capabilities.action_v2_ids = vec!["workspace.close".into()];
        }
        let review = vec![daedalus_proto::agent_team::ReviewedWorktree {
            registration_id: None,
            agent_pane: None,
            path: "/w".into(),
            branch: "team/builder".into(),
            base_branch: "main".into(),
            agent: "builder".into(),
            created_at_ms: 42,
        }];
        let command = UiCommand::CloseWorkspace {
            id: WorkspaceId::new(),
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            reviewed_team_worktrees: review.clone(),
        };
        tokio::time::timeout(WAIT, async {
            let (result, ()) = tokio::join!(handle_command(&conn, &sink, command), async {
                if typed {
                    let request: Request = read_frame(&mut server).await.unwrap().unwrap();
                    let ClientMessage::ExecuteActionV2(call) = request.payload else { panic!("expected typed close") };
                    assert!(matches!(call.request, daedalus_proto::actions_v2::ActionRequest::CloseWorkspace {
                        remove_clean_team_worktrees: true,
                        reviewed_team_worktrees: Some(rows), ..
                    } if rows == review));
                    write_frame(&mut server, &ServerMessage::Response {
                        id: request.id, result: Err(daedalus_proto::ProtoError::InvalidRequest("Unsupported review".into())),
                    }).await.unwrap();
                }
                let request: Request = read_frame(&mut server).await.unwrap().unwrap();
                assert_eq!(request.payload, ClientMessage::ListWorkspaces);
                write_frame(&mut server, &ServerMessage::Response {
                    id: request.id, result: Ok(ResponsePayload::Workspaces(vec![])),
                }).await.unwrap();
            });
            assert!(result.is_err());
        }).await.unwrap();
    }
}

#[tokio::test]
async fn close_linked_group_refreshes_before_reporting_unverified_stops() {
    let (client, mut server) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let conn = RpcConnection::new(client, sink.clone());
    let preview = daedalus_proto::CloseGroupPreview {
        epoch: uuid::Uuid::new_v4(),
        primary: WorkspaceId::new(),
        members: vec![],
    };
    let command = UiCommand::CloseWorkspaceGroup {
        preview: preview.clone(),
    };
    let warning = "Workspace group closed. A terminal stop could not be verified.";
    tokio::time::timeout(WAIT, async {
        let (result, ()) = tokio::join!(handle_command(&conn, &sink, command), async {
            for (expected, response) in [
                (ClientMessage::CloseWorkspaceGroup {preview}, ResponsePayload::CloseGroupWarning(warning.into())),
                (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(vec![])),
            ] {
                let request: Request = read_frame(&mut server).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                write_frame(&mut server, &ServerMessage::Response { id: request.id, result: Ok(response) }).await.unwrap();
            }
        });
        result.unwrap();
        assert!(matches!(events.recv().await, Some(UiEvent::WorkspaceMembershipLoaded(rows)) if rows.is_empty()));
        assert!(matches!(events.recv().await, Some(UiEvent::Toast {message, is_error:true}) if message == warning));
    }).await.unwrap();
}

#[tokio::test]
async fn close_linked_group_preserves_committed_warning_on_refresh_disconnect() {
    let (client, mut server) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(client, sink.clone());
    let primary = WorkspaceId::new();
    let (commands, mut incoming) = mpsc::unbounded_channel();
    commands
        .send(UiCommand::CloseWorkspaceGroup {
            preview: daedalus_proto::CloseGroupPreview {
                epoch: uuid::Uuid::new_v4(),
                primary,
                members: vec![],
            },
        })
        .unwrap();
    let warning = "Workspace group closed. A terminal stop could not be verified.";
    let daemon = async move {
        let request: Request = read_frame(&mut server).await.unwrap().unwrap();
        assert!(matches!(
            request.payload,
            ClientMessage::CloseWorkspaceGroup { .. }
        ));
        write_frame(
            &mut server,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(ResponsePayload::CloseGroupWarning(warning.into())),
            },
        )
        .await
        .unwrap();
        let refresh: Request = read_frame(&mut server).await.unwrap().unwrap();
        assert_eq!(refresh.payload, ClientMessage::ListWorkspaces);
        drop(server);
    };
    let endpoint = config().socket_path;
    tokio::time::timeout(WAIT, async {
        tokio::join!(
            session_loop(&mut conn, &sink, &mut incoming, &endpoint, None, Vec::new()),
            daemon,
        );
    })
    .await
    .unwrap();
    let mut messages = Vec::new();
    let mut finished = false;
    while let Ok(event) = events.try_recv() {
        match event {
            UiEvent::Toast {
                message,
                is_error: true,
            } => messages.push(message),
            UiEvent::WorkspaceCloseFinished(id) => finished = id == primary,
            _ => {}
        }
    }
    assert!(finished);
    assert_eq!(
        messages,
        [format!(
            "{warning} The workspace list could not be refreshed."
        )]
    );
    conn.close().await;
}

#[test]
fn inbox_reads_transport_never_forwards_to_a_third_host() {
    use super::session_init::trusted_inbox_endpoint;
    use std::path::Path;
    assert!(trusted_inbox_endpoint(Path::new("local")));
    assert!(trusted_inbox_endpoint(Path::new("ssh://build")));
    assert!(trusted_inbox_endpoint(Path::new(
        "ssh://build/run/daemon.sock"
    )));
    assert!(!trusted_inbox_endpoint(Path::new("tcp://127.0.0.1:7777")));
    assert!(!trusted_inbox_endpoint(Path::new(
        "ssh://build?tcp=other:7777"
    )));
}

#[tokio::test]
async fn inbox_reads_private_rpc_honors_connection_and_sign_out() {
    use daedalus_proto::rpc::{InboxCredential, InboxRead, InboxReads};
    use uuid::Uuid;
    let (stream, mut peer) = ipc_pair().await;
    let (tx, mut events) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink(tx));
    let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
    let workspace_id = WorkspaceId::new();
    let ticket = Uuid::new_v4();
    let connection = Uuid::new_v4();
    let key = Arc::new(InboxCredential(format!("dinbox.{}", Uuid::new_v4())));
    let weak = Arc::downgrade(&key);
    let command = |connection| UiCommand::InboxRead {
        ticket,
        connection,
        credential: weak.clone(),
        request: InboxRead::List { workspace_id },
    };
    tokio::time::timeout(WAIT, async {
        handle_command(&conn, &sink, command(connection))
            .await
            .unwrap();
        conn.inbox_connection = Some(connection);
        handle_command(&conn, &sink, command(Uuid::new_v4()))
            .await
            .unwrap();
        let server = async {
            let frame: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::InboxRead {
                credential,
                request,
            } = frame.payload
            else {
                panic!("expected a private inbox request");
            };
            assert_eq!(credential, *key);
            assert_eq!(request, InboxRead::List { workspace_id });
            write_frame(
                &mut peer,
                &ServerMessage::Response {
                    id: frame.id,
                    result: Ok(ResponsePayload::InboxReads(InboxReads::default())),
                },
            )
            .await
            .unwrap();
        };
        let (result, ()) = tokio::join!(handle_command(&conn, &sink, command(connection)), server);
        result.unwrap();
        let UiEvent::InboxReads {
            ticket: received,
            result: Ok(_),
            ..
        } = events.try_recv().unwrap()
        else {
            panic!("expected a private inbox reply");
        };
        assert_eq!(received, ticket);
        let queued = command(connection);
        drop(key);
        handle_command(&conn, &sink, queued).await.unwrap();
    })
    .await
    .unwrap();
    conn.close().await;
}
