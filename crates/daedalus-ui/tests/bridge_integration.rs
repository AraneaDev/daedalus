#[cfg(unix)]
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    AgentState, ClientMessage, PaneRole, Request, ResponsePayload, ServerMessage, read_frame,
    write_frame,
};
#[cfg(unix)]
use daedalus_proto::{GridSnapshot, PaneId, ServerEvent};
#[cfg(unix)]
use daedalus_ui::bridge::PaneSelection;
use daedalus_ui::bridge::{
    BridgeConfig, DaemonBridge, UiCommand, UiEvent, UiEventSink, WorktreeReview,
};
use daedalus_ui::state::AgentPreset;
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::{IsolationMode, Supervisor};
use tempfile::TempDir;
use tokio::sync::{mpsc, oneshot};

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

struct ChannelSink {
    tx: mpsc::UnboundedSender<UiEvent>,
}

impl UiEventSink for ChannelSink {
    fn emit(&self, event: UiEvent) {
        let _ = self.tx.send(event);
    }
}

#[cfg(unix)]
fn snapshot_text(snapshot: &GridSnapshot) -> String {
    snapshot
        .rows_data
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| cell.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn imported_default_pane_reports_actual_shell_fallback_and_finishes_provisioning() {
    use daedalus_proto::workbench::WorkspaceImportSource;

    async fn request(stream: &mut IpcStream, payload: ClientMessage) -> ResponsePayload {
        write_frame(stream, &Request { id: 1, payload })
            .await
            .unwrap();
        let Some(ServerMessage::Response { result, .. }) = read_frame(stream).await.unwrap() else {
            panic!("expected daemon response");
        };
        result.unwrap()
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
    let (stop, done) = oneshot::channel();
    let server = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut peer = IpcStream::connect(&socket).await.unwrap();
    let ResponsePayload::WorkspaceCreationPreview(preview) = request(
        &mut peer,
        ClientMessage::PreviewWorkspaceCreation {
            root_dir: dir.path().into(),
            source: WorkspaceImportSource::Text(
                "version = 1\nname = 'Broken setup'\n[[assignments]]\nid = 'broken'\n\
                 name = 'Agent'\nrole = 'agent'\nargv = ['absent-agent-82f52']\n"
                    .into(),
            ),
            linked: false,
        },
    )
    .await
    else {
        panic!("expected import preview");
    };
    let ResponsePayload::WorkbenchCreated(workspace) =
        request(&mut peer, ClientMessage::ApplyWorkspaceCreation { preview }).await
    else {
        panic!("expected imported workspace");
    };
    drop(peer);

    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: socket,
            initial_dir: dir.path().into(),
            default_agent: AgentPreset::Shell,
            auth_token: None,
            auto_spawn_daemon: false,
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(events.recv().await.unwrap(), UiEvent::WorkspacesLoaded(_)) {}
        assert!(bridge.send(UiCommand::EnsureWorkspacePanes {
            workspace_id: workspace.id,
            default_agent: AgentPreset::Shell,
            manifest: None,
        }));
        let mut roles = std::collections::HashSet::new();
        let mut notices = 0;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::Toast { message, is_error }
                    if message.starts_with("Failed to start agent command") =>
                {
                    assert!(is_error);
                    assert!(
                        message.to_ascii_lowercase().contains("started a shell"),
                        "{message}"
                    );
                    notices += 1;
                }
                UiEvent::PaneSpawned { summary, .. } => {
                    assert!(roles.insert(summary.role));
                    if summary.role == PaneRole::Agent {
                        assert_eq!(summary.launch_preset.as_deref(), Some("shell"));
                    }
                }
                UiEvent::WorkspacePanesEnsured {
                    workspace_id,
                    complete,
                } if workspace_id == workspace.id => {
                    assert!(complete);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(roles.len(), 3);
        assert_eq!(notices, 1);
    })
    .await
    .expect("timed out waiting for imported workspace provisioning");

    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn daemon_bridge_bootstraps_three_panes_and_forwards_runner_failure_to_agent() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    server.set_worktrees_dir(dir.path().join("worktrees"));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink { tx: evt_tx });
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path: sock,
            initial_dir: dir.path().to_path_buf(),
            default_agent: AgentPreset::Shell,
            auth_token: None,
            auto_spawn_daemon: false,
        },
        sink,
    );

    // 1. Wait for Connected, WorkspaceCreated, and 3 PaneSpawned events (Agent, Service, Runner).
    let mut connected = false;
    let mut created_workspace_id = None;
    let mut panes_by_role: HashMap<PaneRole, PaneId> = HashMap::new();

    tokio::time::timeout(Duration::from_secs(10), async {
        while !connected || created_workspace_id.is_none() || panes_by_role.len() < 3 {
            let evt = evt_rx.recv().await.expect("event channel closed");
            match evt {
                UiEvent::Connected => connected = true,
                UiEvent::WorkspaceCreated(ws) => {
                    assert!(
                        created_workspace_id.is_none(),
                        "expected exactly 1 auto-bootstrapped workspace"
                    );
                    created_workspace_id = Some(ws.id);
                }
                UiEvent::PaneSpawned {
                    summary,
                    select_tab,
                } => {
                    if summary.role == PaneRole::Agent {
                        assert_eq!(summary.launch_preset.as_deref(), Some("shell"));
                        assert_eq!(select_tab, PaneSelection::Select);
                    } else {
                        assert_eq!(select_tab, PaneSelection::Unspecified);
                    }
                    panes_by_role.insert(summary.role, summary.id);
                }
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for 3-pane auto-bootstrap");

    let agent_pane_id = *panes_by_role.get(&PaneRole::Agent).expect("Agent pane");
    let _service_pane_id = *panes_by_role.get(&PaneRole::Service).expect("Service pane");
    let runner_pane_id = *panes_by_role.get(&PaneRole::Runner).expect("Runner pane");

    assert!(bridge.send(UiCommand::AddAgent {
        workspace_id: created_workspace_id.unwrap(),
        preset: AgentPreset::Shell,
        cols: 80,
        rows: 24,
        navigation: 11,
    }));
    let additional_agent = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::PaneSpawned {
                summary,
                select_tab,
            } = evt_rx.recv().await.unwrap()
            {
                assert_eq!(summary.role, PaneRole::Agent);
                assert_eq!(summary.launch_preset.as_deref(), Some("shell"));
                assert_eq!(select_tab, PaneSelection::IfCurrent(11));
                break summary.id;
            }
        }
    })
    .await
    .expect("additional agent should start");
    assert_ne!(agent_pane_id, additional_agent);
    assert!(bridge.send(UiCommand::ClosePane(additional_agent)));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::PaneClosed { pane_id } = evt_rx.recv().await.unwrap()
                && pane_id == additional_agent
            {
                break;
            }
        }
    })
    .await
    .expect("daemon should acknowledge closing just the additional agent");

    assert!(bridge.send(UiCommand::ClosePaneFromDialog {
        pane_id: additional_agent,
        session: 31
    }));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::TerminalCloseFailed {
                pane_id,
                session,
                message,
            } = evt_rx.recv().await.unwrap()
            {
                assert_eq!((pane_id, session), (additional_agent, 31));
                assert!(message.contains("pane not found"), "{message}");
                break;
            }
        }
    })
    .await
    .expect("the rejected close should return to its dialog session");

    // Allow interactive shells to finish emitting their initial prompt / OSC 133 hooks.
    tokio::time::sleep(Duration::from_millis(400)).await;

    // 2. Run a failing command in the Runner pane and wait for CommandFinished with exit 19.
    bridge.send(UiCommand::SendInput {
        pane_id: runner_pane_id,
        data: b"sh -c 'echo UI_BRIDGE_FAIL; exit 19'\n".to_vec(),
    });

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let evt = evt_rx.recv().await.expect("event channel closed");
            if let UiEvent::ServerEvent(ServerEvent::CommandFinished {
                pane_id,
                exit_code,
                has_failure_trace,
                ..
            }) = evt
                && pane_id == runner_pane_id
                && exit_code == 19
            {
                assert!(
                    has_failure_trace,
                    "expected Runner failure trace to be captured for exit 19"
                );
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for Runner CommandFinished(exit_code=19)");

    // 3. Forward the Runner failure trace to the Agent pane and verify confirmation toast + output.
    bridge.send(UiCommand::ForwardRunnerFailureToAgent {
        runner_pane_id,
        agent_pane_id,
    });

    let mut saw_toast = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !saw_toast {
            let evt = evt_rx.recv().await.expect("event channel closed");
            if let UiEvent::Toast { message, is_error } = evt
                && message.contains("exit 19")
            {
                assert!(!is_error, "expected non-error confirmation toast");
                saw_toast = true;
            }
        }
    })
    .await
    .expect("timed out waiting for failure-forward confirmation toast");

    // Poll Agent pane snapshot until the pasted failure trace text is visible on screen.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut found_in_agent = false;
    while tokio::time::Instant::now() < deadline && !found_in_agent {
        bridge.send(UiCommand::RequestSnapshot {
            pane_id: agent_pane_id,
        });
        let wait_until = tokio::time::Instant::now() + Duration::from_millis(250);
        while tokio::time::Instant::now() < wait_until {
            let remaining = wait_until.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, evt_rx.recv()).await {
                Ok(Some(UiEvent::Snapshot(snap))) if snap.pane_id == agent_pane_id => {
                    if snapshot_text(&snap).contains("UI_BRIDGE_FAIL") {
                        found_in_agent = true;
                        break;
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => panic!("event channel closed unexpectedly"),
                Err(_) => break,
            }
        }
    }
    assert!(
        found_in_agent,
        "expected Agent pane snapshot to contain forwarded 'UI_BRIDGE_FAIL' trace"
    );

    // 4. Cleanly shut down bridge and daemon server.
    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .expect("bridge shutdown task panicked");

    let _ = shutdown_tx.send(());
    tokio::time::timeout(Duration::from_secs(5), srv_handle)
        .await
        .expect("timed out waiting for DaemonServer shutdown")
        .expect("DaemonServer task panicked");
}

#[tokio::test]
async fn daemon_bridge_handles_mid_session_disconnect_and_reconnects_cleanly() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    // Run server1 inside its own Tokio runtime so shutting it down drops all spawned
    // `handle_client` tasks and closes the UDS socket with EOF, matching a real daemon restart.
    let (ready1_tx, ready1_rx) = oneshot::channel::<()>();
    let (shutdown1_tx, shutdown1_rx) = oneshot::channel::<()>();
    let sock1 = sock.clone();
    let runtime1 = runtime.clone();
    let state_file = dir.path().join("state.json");
    let state_file1 = state_file.clone();
    let srv1_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let server1 = DaemonServer::bind_with_options(
                sock1,
                runtime1,
                None,
                Some(state_file1),
                test_supervisor(),
            )
            .await
            .unwrap();
            let _ = ready1_tx.send(());
            let _ = server1
                .serve(async {
                    let _ = shutdown1_rx.await;
                })
                .await;
        });
        // Dropping `rt` cancels any lingering `handle_client` tasks and closes the client socket.
        rt.shutdown_timeout(Duration::from_millis(200));
    });
    ready1_rx.await.expect("server1 failed to bind");

    let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink { tx: evt_tx });
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path: sock.clone(),
            initial_dir: dir.path().to_path_buf(),
            default_agent: AgentPreset::Shell,
            auth_token: None,
            auto_spawn_daemon: false,
        },
        sink,
    );

    // Wait for initial bootstrap to finish completely (3 panes spawned + 3 initial snapshots).
    let mut initial_workspace = None;
    let mut initial_panes = 0usize;
    let mut initial_snapshots = 0usize;
    tokio::time::timeout(Duration::from_secs(10), async {
        while initial_panes < 3 || initial_snapshots < 3 {
            match evt_rx.recv().await.expect("event channel closed") {
                UiEvent::WorkspaceCreated(ws) => initial_workspace = Some(ws.id),
                UiEvent::PaneSpawned { .. } => initial_panes += 1,
                UiEvent::Snapshot(_) => initial_snapshots += 1,
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for initial bootstrap");

    // Shut down daemon 1 mid-session and verify DaemonBridge emits Disconnected without hanging.
    let _ = shutdown1_tx.send(());
    tokio::task::spawn_blocking(move || srv1_thread.join().unwrap())
        .await
        .expect("server1 thread panicked");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(
                evt_rx.recv().await.expect("event channel closed"),
                UiEvent::Disconnected
            ) {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for UiEvent::Disconnected");

    let original_id = initial_workspace.expect("bootstrap should create a workspace");
    let create_workspace = |name: &str| UiCommand::CreateWorkspace {
        name: name.into(),
        root_dir: dir.path().to_path_buf(),
        agent_preset: AgentPreset::Shell,
    };
    assert!(!bridge.send(create_workspace("rejected")));
    assert!(!bridge.send(UiCommand::CloseWorkspace {
        id: original_id,
        compose_down: false,
        remove_worktree: false,
        force_remove_worktree: false,
        reviewed_team_worktrees: vec![],
    }));
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut rejected = 0;
        while rejected < 2 {
            if let UiEvent::Toast {
                message,
                is_error: true,
            } = evt_rx.recv().await.unwrap()
                && message.contains("unavailable")
            {
                rejected += 1;
            }
        }
    })
    .await
    .expect("both rejected commands should have visible feedback");

    // Start daemon 2 on the same socket and verify DaemonBridge reconnects and reloads workspaces.
    let server2 = DaemonServer::bind_with_options(
        sock.clone(),
        runtime,
        None,
        Some(state_file),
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

    let mut reconnected = false;
    let mut reloaded_workspaces = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !reconnected || !reloaded_workspaces {
            match evt_rx.recv().await.expect("event channel closed") {
                UiEvent::Connected => reconnected = true,
                UiEvent::WorkspacesLoaded(_) => reloaded_workspaces = true,
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for bridge reconnect + WorkspacesLoaded");

    assert!(bridge.send(create_workspace("after reconnect")));
    let created_id = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorkspaceCreated(ws) = evt_rx.recv().await.unwrap() {
                assert_eq!(ws.name, "after reconnect");
                break ws.id;
            }
        }
    })
    .await
    .unwrap();
    assert!(bridge.send(UiCommand::CloseWorkspace {
        id: created_id,
        compose_down: false,
        remove_worktree: false,
        force_remove_worktree: false,
        reviewed_team_worktrees: vec![],
    }));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorkspacesLoaded(workspaces) = evt_rx.recv().await.unwrap() {
                assert!(workspaces.iter().any(|ws| ws.id == original_id));
                assert!(
                    workspaces
                        .iter()
                        .all(|ws| ws.id != created_id && ws.name != "rejected")
                );
                break;
            }
        }
    })
    .await
    .unwrap();

    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .expect("bridge shutdown task panicked");

    let _ = shutdown2_tx.send(());
    tokio::time::timeout(Duration::from_secs(5), srv2_handle)
        .await
        .expect("timed out waiting for server2 shutdown")
        .expect("server2 panicked");
}

#[tokio::test]
async fn daemon_bridge_activates_dormant_workspace_with_manifest_and_searches_scrollback() {
    restart_manifest_workspace(Snapshot::BeforeRecovery).await;
}

#[tokio::test]
async fn daemon_bridge_keeps_recoverable_manifest_terminals_dormant() {
    restart_manifest_workspace(Snapshot::Manual).await;
}

#[tokio::test]
async fn daemon_bridge_restores_shells_without_replaying_manifest_runner() {
    restart_manifest_workspace(Snapshot::Current).await;
}

enum Snapshot {
    BeforeRecovery,
    Manual,
    Current,
}

async fn restart_manifest_workspace(snapshot: Snapshot) {
    let with_recovery = !matches!(snapshot, Snapshot::BeforeRecovery);
    let dir = TempDir::new().unwrap();
    let ws_dir = dir.path().join("project");
    std::fs::create_dir_all(&ws_dir).unwrap();
    #[cfg(unix)]
    let manifest_toml = r#"
[runner]
command = ["sh", "-c", "echo MANIFEST_RUNNER_NEEDLE; sleep 5"]
"#;
    #[cfg(windows)]
    let manifest_toml = r#"
[runner]
command = ["cmd.exe", "/C", "echo", "MANIFEST_RUNNER_NEEDLE", "&", "ping", "-n", "5", "127.0.0.1"]
"#;
    std::fs::write(ws_dir.join(".daedalus.toml"), manifest_toml).unwrap();

    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let state_file = dir.path().join("state.json");

    // Seed state.json via DaemonServer 1 creating a workspace and closing cleanly.
    {
        let srv1 = DaemonServer::bind_with_options(
            sock.clone(),
            runtime.clone(),
            None,
            Some(state_file.clone()),
            test_supervisor(),
        )
        .await
        .unwrap();
        let (tx1, rx1) = oneshot::channel::<()>();
        let handle1 = tokio::spawn(async move {
            let _ = srv1
                .serve(async {
                    let _ = rx1.await;
                })
                .await;
        });

        let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
        let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink { tx: evt_tx });
        let bridge1 = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: true,
                socket_path: sock.clone(),
                initial_dir: ws_dir.clone(),
                default_agent: AgentPreset::Shell,
                auth_token: None,
                auto_spawn_daemon: false,
            },
            sink,
        );

        tokio::time::timeout(Duration::from_secs(10), async {
            let mut spawned = 0usize;
            while spawned < 3 {
                if matches!(
                    evt_rx.recv().await.expect("event channel closed"),
                    UiEvent::PaneSpawned { .. }
                ) {
                    spawned += 1;
                }
            }
        })
        .await
        .expect("timed out waiting for initial workspace creation");

        tokio::task::spawn_blocking(move || bridge1.shutdown())
            .await
            .unwrap();
        let _ = tx1.send(());
        handle1.await.unwrap();
    }

    if !matches!(snapshot, Snapshot::Current) {
        // Exercise both earlier formats, including shells without known provenance.
        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
        let workspace = state["workspaces"][0].as_object_mut().unwrap();
        if with_recovery {
            for pane in workspace["recovery"]["panes"].as_array_mut().unwrap() {
                pane.as_object_mut().unwrap().remove("auto_shell");
            }
        } else {
            assert!(workspace.remove("recovery").is_some());
        }
        std::fs::write(&state_file, serde_json::to_vec(&state).unwrap()).unwrap();
    }

    // Start DaemonServer 2 and wait for recovery before activating the workspace.
    let srv2 = DaemonServer::bind_with_options(
        sock.clone(),
        runtime,
        None,
        Some(state_file),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (tx2, rx2) = oneshot::channel::<()>();
    let handle2 = tokio::spawn(async move {
        let _ = srv2
            .serve(async {
                let _ = rx2.await;
            })
            .await;
    });

    let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink { tx: evt_tx });
    let bridge2 = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path: sock,
            initial_dir: ws_dir,
            default_agent: AgentPreset::Shell,
            auth_token: None,
            auto_spawn_daemon: false,
        },
        sink,
    );

    let restored_ws = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorkspacesLoaded(mut wss) =
                evt_rx.recv().await.expect("event channel closed")
            {
                assert_eq!(wss.len(), 1);
                let ws = wss.pop().unwrap();
                if matches!(snapshot, Snapshot::Current) {
                    assert_eq!(ws.panes.len(), 2, "{:?}", ws.panes);
                    for role in [PaneRole::Agent, PaneRole::Service] {
                        assert!(ws.panes.iter().any(|pane| pane.role == role));
                    }
                } else {
                    assert!(ws.panes.is_empty(), "older workspace must be dormant");
                }
                assert!(
                    ws.manifest.is_some(),
                    "restored workspace must load manifest"
                );
                break ws;
            }
        }
    })
    .await
    .expect("timed out waiting for restored WorkspacesLoaded");

    bridge2.send(UiCommand::EnsureWorkspacePanes {
        workspace_id: restored_ws.id,
        default_agent: AgentPreset::Shell,
        manifest: restored_ws.manifest.clone(),
    });

    let mut ensured = false;
    let mut runner_pane_id = None;
    let mut spawned_count = 0usize;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ensured || (!with_recovery && spawned_count < 3) {
            match evt_rx.recv().await.expect("event channel closed") {
                UiEvent::PaneSpawned { summary, .. } => {
                    spawned_count += 1;
                    if summary.role == PaneRole::Runner {
                        runner_pane_id = Some(summary.id);
                    }
                }
                UiEvent::WorkspacePanesEnsured {
                    workspace_id,
                    complete: true,
                } if workspace_id == restored_ws.id => {
                    ensured = true;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for EnsureWorkspacePanes");

    if with_recovery {
        // EnsureWorkspacePanes runs on activation. It must not replay the runner.
        assert!(runner_pane_id.is_none());
        assert_eq!(spawned_count, restored_ws.panes.len());
        tokio::task::spawn_blocking(move || bridge2.shutdown())
            .await
            .unwrap();
        let _ = tx2.send(());
        handle2.await.unwrap();
        return;
    }

    let runner_id = runner_pane_id.expect("runner pane must be spawned");

    bridge2.send(UiCommand::RequestScrollback {
        pane_id: runner_id,
        generation: 42,
        offset_from_bottom: 1,
        count: 2,
        live_rows: 2,
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::ScrollbackLoaded {
                pane_id,
                generation,
                ..
            } = evt_rx.recv().await.unwrap()
            {
                assert_eq!((pane_id, generation), (runner_id, 42));
                break;
            }
        }
    })
    .await
    .expect("scrollback reply should carry its request generation");

    // Poll SearchPane until the manifest runner command output appears in the VT grid.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut found = false;
    let mut seen_toasts = Vec::new();
    let mut search_responses = 0usize;
    let mut last_snapshot_lines = Vec::new();
    while tokio::time::Instant::now() < deadline && !found {
        bridge2.send(UiCommand::SearchPane {
            pane_id: runner_id,
            query: "manifest_runner_needle".to_string(),
            case_sensitive: false,
            generation: 1,
        });
        let wait_until = tokio::time::Instant::now() + Duration::from_millis(250);
        while tokio::time::Instant::now() < wait_until {
            let remaining = wait_until.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, evt_rx.recv()).await {
                Ok(Some(UiEvent::SearchResults {
                    pane_id, matches, ..
                })) if pane_id == runner_id => {
                    search_responses += 1;
                    if !matches.is_empty() {
                        found = true;
                        break;
                    }
                }
                Ok(Some(UiEvent::Toast { message, .. })) => {
                    seen_toasts.push(message);
                }
                Ok(Some(UiEvent::ServerEvent(daedalus_proto::ServerEvent::GridDelta(delta))))
                    if delta.pane_id == runner_id =>
                {
                    for row in delta.dirty_rows {
                        let line: String = row.cells.into_iter().map(|c| c.text).collect();
                        let trimmed = line.trim_end().to_string();
                        if !trimmed.is_empty() {
                            last_snapshot_lines.push(trimmed);
                        }
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => panic!("event channel closed"),
                Err(_) => break,
            }
        }
    }
    assert!(
        found,
        "expected SearchPane to locate manifest runner output in restored pane (search_responses={search_responses}, toasts={seen_toasts:?}, lines={last_snapshot_lines:?})"
    );

    tokio::task::spawn_blocking(move || bridge2.shutdown())
        .await
        .unwrap();
    let _ = tx2.send(());
    handle2.await.unwrap();
}

fn init_git_repo(dir: &std::path::Path) {
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git command failed");
        assert!(status.success(), "git {args:?} failed with {status}");
    };
    run(&["init"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Daedalus Test"]);
    std::fs::write(dir.join("README.md"), "# test\n").unwrap();
    run(&["add", "README.md"]);
    run(&["commit", "-m", "initial commit"]);
}

#[tokio::test]
async fn daemon_bridge_delivers_agent_state_changed_and_closes_worktree_with_removal() {
    let dir = TempDir::new().unwrap();
    let repo_dir = dir.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    init_git_repo(&repo_dir);

    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    server.set_worktrees_dir(dir.path().join("worktrees"));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
    let sink: Arc<dyn UiEventSink> = Arc::new(ChannelSink { tx: evt_tx });
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path: sock.clone(),
            initial_dir: repo_dir.clone(),
            default_agent: AgentPreset::Shell,
            auth_token: None,
            auto_spawn_daemon: false,
        },
        sink,
    );

    let mut primary_ws_id = None;
    let mut agent_pane_id = None;
    let mut spawned = 0usize;
    tokio::time::timeout(Duration::from_secs(10), async {
        while primary_ws_id.is_none() || spawned < 3 {
            match evt_rx.recv().await.expect("event channel closed") {
                UiEvent::WorkspaceCreated(ws) => primary_ws_id = Some(ws.id),
                UiEvent::PaneSpawned { summary, .. } => {
                    spawned += 1;
                    if summary.role == PaneRole::Agent {
                        agent_pane_id = Some(summary.id);
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("timed out waiting for initial workspace");

    let ws_id = primary_ws_id.unwrap();
    let agent_id = agent_pane_id.unwrap();

    // Trigger SetAgentState over a separate daemon connection and verify UiEvent::AgentStateChanged arrives.
    let mut ctl_stream = IpcStream::connect(&sock).await.unwrap();
    let req = Request {
        id: 1,
        payload: ClientMessage::SetAgentState {
            pane_id: Some(agent_id),
            workspace_id: Some(ws_id),
            root_dir: None,
            state: AgentState::WaitingForApproval,
        },
    };
    write_frame(&mut ctl_stream, &req).await.unwrap();
    let resp: ServerMessage = read_frame(&mut ctl_stream).await.unwrap().unwrap();
    assert!(matches!(
        resp,
        ServerMessage::Response {
            id: 1,
            result: Ok(ResponsePayload::Ok)
        }
    ));

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let UiEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            } = evt_rx.recv().await.expect("event channel closed")
                && workspace_id == ws_id
                && pane_id == agent_id
                && state == AgentState::WaitingForApproval
            {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for UiEvent::AgentStateChanged");

    assert!(
        std::process::Command::new("git")
            .current_dir(&repo_dir)
            .args(["branch", "feat/bridge-cleanup"])
            .status()
            .unwrap()
            .success()
    );
    let parent = dir.path().join("my trees");
    std::fs::create_dir(&parent).unwrap();
    let expected = parent
        .canonicalize()
        .unwrap()
        .join("repo/feat-bridge-cleanup");
    #[cfg(unix)]
    {
        bridge.send(UiCommand::PreviewWorktree {
            ticket: 19,
            repo_dir: repo_dir.clone(),
            branch: "feat/bridge-cleanup".into(),
            parent: Some(parent.clone()),
            target: None,
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let UiEvent::WorktreePreview { ticket: 19, result } =
                    evt_rx.recv().await.unwrap()
                {
                    assert!(matches!(result.unwrap(),WorktreeReview::Destination(destination) if destination.expected == expected));
                    assert!(!expected.exists());
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
    bridge.send(UiCommand::CreateWorktreeWorkspace {
        session: 11,
        preview: None,
        repo_dir: repo_dir.clone(),
        branch: "feat/bridge-cleanup".to_string(),
        intent: Some(daedalus_proto::actions_v2::BranchIntent::Create),
        default_agent: AgentPreset::Shell,
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorktreeSubmission {
                session: 11,
                result,
            } = evt_rx.recv().await.expect("event channel closed")
            {
                let message = result.unwrap_err();
                assert!(message.contains("already exists"), "{message}");
                assert!(!message.starts_with("invalid request"), "{message}");
                break;
            }
        }
    })
    .await
    .expect("expected a session-correlated worktree conflict");

    bridge.send(UiCommand::CreateWorktreeWorkspace {
        session: 12,
        preview: cfg!(unix).then(|| {
            WorktreeReview::Destination(daedalus_proto::WorktreeDestination {
                parent: Some(parent),
                expected: expected.clone(),
            })
        }),
        repo_dir,
        branch: "feat/bridge-cleanup".to_string(),
        intent: Some(daedalus_proto::actions_v2::BranchIntent::Existing),
        default_agent: AgentPreset::Shell,
    });

    let wt_ws = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorktreeSubmission {
                session: 12,
                result: Ok(ws),
            } = evt_rx.recv().await.expect("event channel closed")
                && ws.id != ws_id
            {
                break ws;
            }
        }
    })
    .await
    .expect("timed out waiting for successful worktree submission");
    #[cfg(unix)]
    assert_eq!(wt_ws.root_dir, expected);

    assert!(
        wt_ws.git_status.is_some_and(|gs| gs.is_worktree),
        "expected created worktree workspace to report is_worktree=true"
    );
    assert!(
        wt_ws.root_dir.exists(),
        "expected worktree directory to exist before close"
    );

    let dirty_file = wt_ws.root_dir.join("unsaved.txt");
    std::fs::write(&dirty_file, "keep this file").unwrap();
    bridge.send(UiCommand::CloseWorkspace {
        id: wt_ws.id,
        compose_down: false,
        remove_worktree: true,
        force_remove_worktree: false,
        reviewed_team_worktrees: vec![],
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorkspaceCloseFailed(workspaces) = evt_rx.recv().await.unwrap() {
                let retained = workspaces.iter().find(|ws| ws.id == wt_ws.id).unwrap();
                assert_eq!(retained.panes.len(), 3);
                break;
            }
        }
    })
    .await
    .expect("failed close should refresh workspace and panes");
    std::fs::remove_file(dirty_file).unwrap();

    bridge.send(UiCommand::CloseWorkspace {
        id: wt_ws.id,
        compose_down: false,
        remove_worktree: true,
        force_remove_worktree: false,
        reviewed_team_worktrees: vec![],
    });

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let UiEvent::WorkspacesLoaded(wss) =
                evt_rx.recv().await.expect("event channel closed")
                && !wss.iter().any(|w| w.id == wt_ws.id)
            {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for WorkspacesLoaded after CloseWorkspace");

    assert!(
        !wt_ws.root_dir.exists(),
        "expected CloseWorkspace(remove_worktree=true) to remove {}",
        wt_ws.root_dir.display()
    );

    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .expect("bridge shutdown task panicked");
    let _ = shutdown_tx.send(());
    tokio::time::timeout(Duration::from_secs(5), srv_handle)
        .await
        .expect("timed out waiting for DaemonServer shutdown")
        .expect("DaemonServer task panicked");
}

#[tokio::test]
async fn worktree_exact_target_uses_authenticated_host_for_preview_and_creation() {
    let dir = TempDir::new().unwrap();
    let repo_dir = dir.path().join("repo");
    std::fs::create_dir(&repo_dir).unwrap();
    init_git_repo(&repo_dir);
    let mut server = DaemonServer::bind_with_auth(
        "tcp://127.0.0.1:0".into(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
        Some("bridge-test".into()),
    )
    .await
    .unwrap();
    server
        .configure_action_credentials(Some("bridge-owner".into()), None)
        .unwrap();
    let socket_path = server.socket_path();
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = tokio::spawn(server.serve(async {
        let _ = stopped.await;
    }));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path,
            initial_dir: repo_dir.clone(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("bridge-owner".into()),
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut supported = false;
        loop {
            match rx.recv().await.unwrap() {
                UiEvent::WorktreeTargetCapability(enabled) => supported = enabled,
                UiEvent::WorktreePreviewCapability(local_parent) => assert!(!local_parent),
                UiEvent::Connected => break,
                _ => {}
            }
        }
        assert!(supported);
        let exact = dir.path().join("exact target");
        let target = daedalus_proto::WorktreeTarget {
            parent: None,
            base: Some("HEAD".to_owned()),
            path: Some(exact.clone()),
            intent: daedalus_proto::actions_v2::BranchIntent::Create,
        };
        assert!(bridge.send(UiCommand::PreviewWorktree {
            ticket: 20,
            repo_dir: repo_dir.clone(),
            branch: "new-topic".into(),
            parent: None,
            target: Some(target.clone()),
        }));
        let review = loop {
            if let UiEvent::WorktreePreview { ticket: 20, result } = rx.recv().await.unwrap() {
                break result.unwrap();
            }
        };
        let WorktreeReview::Target {
            target: sent,
            preview,
        } = &review
        else {
            panic!("missing commit review")
        };
        assert_eq!(sent, &target);
        assert_eq!(preview.path.file_name(), exact.file_name());
        assert!(!exact.exists());
        assert!(bridge.send(UiCommand::CreateWorktreeWorkspace {
            session: 21,
            preview: Some(review.clone()),
            repo_dir,
            branch: "new-topic".into(),
            intent: None,
            default_agent: AgentPreset::Shell,
        }));
        loop {
            if let UiEvent::WorktreeSubmission {
                session: 21,
                result,
            } = rx.recv().await.unwrap()
            {
                let workspace = result.unwrap();
                assert_eq!(
                    workspace.root_dir.canonicalize().unwrap(),
                    exact.canonicalize().unwrap()
                );
                let head = std::process::Command::new("git")
                    .current_dir(&exact)
                    .args(["rev-parse", "HEAD"])
                    .output()
                    .unwrap();
                assert!(head.status.success());
                assert_eq!(
                    String::from_utf8(head.stdout).unwrap().trim(),
                    preview.commit
                );
                break;
            }
        }
    })
    .await
    .expect("authenticated worktree request timed out");
    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .unwrap();
    stop.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn authenticated_tcp_bridge_runs_workspace_action() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join(".daedalus.toml"),
        r#"
[[actions]]
id = "mark"
label = "Mark workspace"
target = "runner"
command = "mkdir action-result"
"#,
    )
    .unwrap();
    let server = DaemonServer::bind_with_auth(
        "tcp://127.0.0.1:0".into(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
        Some("bridge-test".into()),
    )
    .await
    .unwrap();
    let socket_path = server.socket_path();
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = tokio::spawn(server.serve(async {
        let _ = stopped.await;
    }));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path,
            initial_dir: dir.path().to_owned(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("bridge-test".into()),
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        let workspace_id = loop {
            if let UiEvent::WorkspaceCreated(ws) = rx.recv().await.unwrap() {
                break ws.id;
            }
        };
        bridge.send(UiCommand::RunWorkspaceAction {
            workspace_id,
            action_id: "mark".into(),
        });
        while !dir.path().join("action-result").is_dir() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("authenticated action did not write its result");
    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .unwrap();
    stop.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn queued_terminal_input_stays_with_its_connection() {
    use tokio::net::{TcpListener, TcpStream};

    async fn handshake(listener: &TcpListener) -> (TcpStream, Request) {
        let (mut peer, _) = listener.accept().await.unwrap();
        for expected in [
            ClientMessage::Ping,
            ClientMessage::Subscribe {
                pane_ids: None,
                project_setup_events: false,
            },
        ] {
            let request = read_frame::<_, Request>(&mut peer).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            let result = match expected {
                ClientMessage::Ping => ResponsePayload::Pong(daedalus_proto::PongInfo {
                    version: "test".into(),
                    vt_backend: "builtin".into(),
                    isolation_mode: "test".into(),
                    ..Default::default()
                }),
                _ => ResponsePayload::Ok,
            };
            write_frame(
                &mut peer,
                &ServerMessage::Response {
                    id: request.id,
                    result: Ok(result),
                },
            )
            .await
            .unwrap();
        }
        let list = read_frame::<_, Request>(&mut peer).await.unwrap().unwrap();
        assert_eq!(list.payload, ClientMessage::ListWorkspaces);
        (peer, list)
    }

    async fn ready(listener: &TcpListener) -> TcpStream {
        let (mut peer, list) = handshake(listener).await;
        let workspace = toml::from_str(&format!(
            r#"id = "{}"
               name = "test"
               root_dir = "."
               slot_index = 0
               panes = []
               injected_env = {{}}"#,
            daedalus_proto::WorkspaceId::new()
        ))
        .unwrap();
        write_frame(
            &mut peer,
            &ServerMessage::Response {
                id: list.id,
                result: Ok(ResponsePayload::Workspaces(vec![workspace])),
            },
        )
        .await
        .unwrap();
        peer
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let open = |listener: &TcpListener, tx| {
        DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: true,
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: None,
            },
            Arc::new(ChannelSink { tx }),
        )
    };
    let bridge = open(&listener, tx);
    let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, _events) = mpsc::unbounded_channel();
    let other = open(&local, tx);
    let reconnect = async {
        let mut local_peer = ready(&local).await;
        let (peer, _) = handshake(&listener).await;
        let pane_id = daedalus_proto::PaneId::new();
        // The bridge is ready for submissions but cannot dispatch until ListWorkspaces returns.
        assert!(bridge.send(UiCommand::SendInput {
            pane_id,
            data: b"stale".to_vec(),
        }));
        drop(peer);
        let mut reported = false;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::UnsentCommands => {
                    assert!(!reported, "report dropped commands once per disconnect");
                    reported = true;
                }
                UiEvent::Disconnected => break,
                _ => {}
            }
        }
        assert!(reported);
        // Keep the other session live, even when both use the same pane ID.
        assert!(other.send(UiCommand::SendInput {
            pane_id,
            data: b"local".to_vec(),
        }));
        let command = read_frame::<_, Request>(&mut local_peer)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            command.payload,
            ClientMessage::SendInput {
                pane_id,
                data: b"local".to_vec()
            }
        );
        let mut peer = ready(&listener).await;
        assert!(bridge.send(UiCommand::SendInput {
            pane_id,
            data: b"fresh".to_vec(),
        }));
        let request = read_frame::<_, Request>(&mut peer).await.unwrap().unwrap();
        assert_eq!(
            request.payload,
            ClientMessage::SendInput {
                pane_id,
                data: b"fresh".to_vec(),
            }
        );
    };
    tokio::time::timeout(Duration::from_secs(10), reconnect)
        .await
        .expect("bridge failed to recover after interrupted initialization");
}

#[tokio::test]
async fn shutdown_interrupts_unanswered_initialization_rpc() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: None,
        },
        Arc::new(ChannelSink { tx }),
    );
    let (mut peer, _) = listener.accept().await.unwrap();
    let request = read_frame::<_, Request>(&mut peer).await.unwrap().unwrap();
    assert!(matches!(request.payload, ClientMessage::Ping));
    let shutdown = tokio::task::spawn_blocking(move || bridge.shutdown());
    let result = tokio::time::timeout(Duration::from_secs(2), shutdown).await;
    drop(peer);
    result
        .expect("shutdown waited for the silent daemon")
        .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn attached_client_receives_cursor_and_history_only_deltas() {
    use daedalus_ui::state::PaneViewState;
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join(".daedalus.toml"),
        "[runner]\ncommand = ['sh', 'runner.sh']\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("runner.sh"),
        r#"stty -echo
read step
i=0
while [ "$i" -lt 45 ]; do echo old; i=$((i + 1)); done
printf LAST
read step
printf '\033[2D'
read step
printf '\033[?25l'
read step
printf '\033[3J'
read step
"#,
    )
    .unwrap();
    let server = DaemonServer::bind_with_supervisor(
        dir.path().join("daemon.sock"),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let socket_path = server.socket_path();
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = tokio::spawn(server.serve(async {
        let _ = stopped.await;
    }));
    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: true,
            socket_path,
            initial_dir: dir.path().to_owned(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: None,
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut pane = loop {
            if let UiEvent::PaneSpawned { summary, .. } = events.recv().await.unwrap()
                && summary.role == PaneRole::Runner
            {
                break PaneViewState::from_summary(summary);
            }
        };
        let id = pane.summary.id;
        bridge.send(UiCommand::SendInput {
            pane_id: id,
            data: b"start\n".to_vec(),
        });
        loop {
            if let UiEvent::ServerEvent(ServerEvent::GridDelta(delta)) =
                events.recv().await.unwrap()
                && delta.pane_id == id
            {
                pane.apply_delta(delta);
                if pane.scrollback_len > 0
                    && pane.cursor.col == 4
                    && pane
                        .viewport_rows
                        .last()
                        .is_some_and(|row| row.cells[0].text == "L")
                {
                    break;
                }
            }
        }
        pane.set_scroll_offset(5);
        let generation = pane.begin_scrollback_request().unwrap();
        bridge.send(UiCommand::RequestScrollback {
            pane_id: id,
            generation,
            offset_from_bottom: 5,
            count: usize::from(pane.summary.rows),
            live_rows: usize::from(pane.summary.rows),
        });
        loop {
            if let UiEvent::ScrollbackLoaded {
                pane_id,
                generation,
                total_scrollback,
                page,
                rows,
            } = events.recv().await.unwrap()
                && pane_id == id
            {
                pane.apply_scrollback(generation, total_scrollback, rows, page);
                break;
            }
        }
        assert_eq!(pane.scroll_offset, 5);
        for (col, visible, scroll_offset) in [(2, true, 5), (2, false, 5), (2, false, 0)] {
            let before = (pane.cursor.col, pane.cursor.visible, pane.scroll_offset);
            bridge.send(UiCommand::SendInput {
                pane_id: id,
                data: b"step\n".to_vec(),
            });
            loop {
                if let UiEvent::ServerEvent(ServerEvent::GridDelta(delta)) =
                    events.recv().await.unwrap()
                    && delta.pane_id == id
                {
                    let metadata_only = delta.dirty_rows.is_empty();
                    pane.apply_delta(delta);
                    let after = (pane.cursor.col, pane.cursor.visible, pane.scroll_offset);
                    if after != before {
                        assert!(metadata_only);
                        assert_eq!(after, (col, visible, scroll_offset));
                        break;
                    }
                }
            }
        }
        assert_eq!(pane.scrollback_len, 0);
        let last = pane.visible_rows().last().unwrap();
        assert!(
            last.cells
                .iter()
                .map(|cell| cell.text.as_str())
                .collect::<String>()
                .starts_with("LAST")
        );
    })
    .await
    .expect("missing terminal delta");
    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .unwrap();
    stop.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn manual_workspace_runs_only_explicit_assignments_and_stays_manual_after_restart() {
    use daedalus_ui::assignments::Assignment;
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("manual");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(
        project.join(".daedalus.toml"),
        r#"
[runner]
command = ["sh", "-c", "touch unexpected-manifest-launch"]
"#,
    )
    .unwrap();
    let mut manual_id = None;
    for restarted in [false, true] {
        let sock = dir.path().join("daemon.sock");
        let server = DaemonServer::bind_with_options(
            sock.clone(),
            dir.path().join("runtime"),
            None,
            Some(dir.path().join("state.json")),
            test_supervisor(),
        )
        .await
        .unwrap();
        let (stop, stopped) = oneshot::channel();
        let daemon = tokio::spawn(async move {
            server
                .serve(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap()
        });
        let (tx, mut events) = mpsc::unbounded_channel();
        let bridge = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: true,
                socket_path: sock,
                initial_dir: dir.path().into(),
                default_agent: AgentPreset::Shell,
                auth_token: None,
                auto_spawn_daemon: false,
            },
            Arc::new(ChannelSink { tx }),
        );
        tokio::time::timeout(Duration::from_secs(12), async {
            if restarted {
                loop {
                    if let UiEvent::WorkspacesLoaded(workspaces) = events.recv().await.unwrap() {
                        let workspace = workspaces
                            .iter()
                            .find(|ws| Some(ws.id) == manual_id)
                            .unwrap();
                        assert!(!workspace.needs_default_panes());
                        assert!(workspace.panes.is_empty());
                        break;
                    }
                }
                return;
            }
            let mut startup_panes = 0;
            while startup_panes < 3 {
                if matches!(events.recv().await.unwrap(), UiEvent::PaneSpawned { .. }) {
                    startup_panes += 1;
                }
            }
            assert!(bridge.send(UiCommand::CreateManualWorkspace {
                session: 1,
                name: "Manual project".into(),
                root_dir: project.join("missing"),
            }));
            loop {
                if let UiEvent::ManualWorkspaceFailed { session, message } =
                    events.recv().await.unwrap()
                {
                    assert_eq!(session, 1);
                    assert!(message.contains("not a directory"));
                    break;
                }
            }
            assert!(bridge.send(UiCommand::CreateManualWorkspace {
                session: 2,
                name: "Manual project".into(),
                root_dir: project.clone()
            }));
            let ws = loop {
                if let UiEvent::ManualWorkspaceCreated { session, workspace } =
                    events.recv().await.unwrap()
                {
                    assert_eq!(session, 2);
                    break workspace;
                }
            };
            assert_eq!(ws.root_dir, project);
            assert!(ws.manifest.is_some());
            assert!(ws.panes.is_empty());
            assert!(!ws.needs_default_panes());
            manual_id = Some(ws.id);
            let mut launched_panes = Vec::new();
            for (id, role) in [("first", PaneRole::Agent), ("second", PaneRole::Runner)] {
                assert!(!project.join(id).exists());
                let assignment = Assignment {
                    id: id.into(),
                    name: format!("Assignment {id}"),
                    role,
                    argv: vec![
                        "sh".into(),
                        "-c".into(),
                        r#"printf '%s\n' "$2" >> "$1""#.into(),
                        "fixture".into(),
                        id.into(),
                        "two words $HOME".into(),
                    ],
                };
                assert!(bridge.send(UiCommand::LaunchAssignment {
                    workspace_id: ws.id,
                    assignment: assignment.clone(),
                    launch: daedalus_ui::bridge::AssignmentLaunch::Direct,
                    cols: 80,
                    rows: 24,
                    navigation: 7,
                    ticket: None,
                }));
                let mut spawned = None;
                loop {
                    match events.recv().await.unwrap() {
                        UiEvent::PaneSpawned { summary, .. } => {
                            assert_eq!(summary.role, role);
                            assert!(spawned.replace(summary.id).is_none());
                        }
                        UiEvent::AssignmentStarted {
                            workspace_id,
                            pane_id,
                            assignment: actual,
                            navigation,
                        } => {
                            assert_eq!(navigation, 7);
                            assert_eq!(workspace_id, ws.id);
                            assert_eq!(actual, assignment);
                            assert_eq!(spawned, Some(pane_id));
                            assert!(!launched_panes.contains(&pane_id));
                            launched_panes.push(pane_id);
                            break;
                        }
                        _ => {}
                    }
                }
                while std::fs::read_to_string(project.join(id))
                    .unwrap_or_default()
                    .is_empty()
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        })
        .await
        .expect("manual workspace creation, launch or restoration timed out");
        tokio::task::spawn_blocking(move || bridge.shutdown())
            .await
            .unwrap();
        stop.send(()).unwrap();
        daemon.await.unwrap();
        assert!(!project.join("unexpected-manifest-launch").exists());
        for id in ["first", "second"] {
            assert_eq!(
                std::fs::read_to_string(project.join(id)).unwrap(),
                "two words $HOME\n"
            );
            assert!(!dir.path().join(id).exists());
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn wizard_inspects_installs_and_launches_only_selected_roles() {
    use daedalus_proto::ProjectSetupBaseline;
    use daedalus_ui::assignments::{self, Assignment};
    // The bridge uses the user's assignment directory. Isolate it without changing
    // the environment of other tests running in this process.
    const CHILD: &str = "DAEDALUS_TEST_SETUP_WORKSPACE";
    let Some(project) = std::env::var_os(CHILD).map(std::path::PathBuf::from) else {
        let dir = TempDir::new().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "wizard_inspects_installs_and_launches_only_selected_roles",
                "--nocapture",
            ])
            .env(CHILD, &project)
            .env("DAEDALUS_CONFIG", dir.path().join("config.toml"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    };
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (stop, stopped) = oneshot::channel();
    let daemon = tokio::spawn(async move {
        server
            .serve(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    let config = BridgeConfig {
        socket_path: sock.clone(),
        initial_dir: project.clone(),
        bootstrap_explicit_dir: false,
        default_agent: AgentPreset::Shell,
        auth_token: None,
        auto_spawn_daemon: false,
    };
    let connect = || {
        let (tx, events) = mpsc::unbounded_channel();
        (
            DaemonBridge::start(config.clone(), Arc::new(ChannelSink { tx })),
            events,
        )
    };
    let (bridge, mut events) = connect();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let UiEvent::WorkspacesLoaded(workspaces) = events.recv().await.unwrap() {
                assert!(workspaces.is_empty());
                break;
            }
        }
        assert!(bridge.send(UiCommand::InspectSetup {
            session: 4,
            root_dir: project.clone(),
            executables: vec!["sh".into()]
        }));
        loop {
            if let UiEvent::SetupInspected { session, result } = events.recv().await.unwrap() {
                assert_eq!(session, 4);
                assert!(
                    result
                        .unwrap()
                        .available
                        .iter()
                        .any(|executable| executable == "sh")
                );
                break;
            }
        }
        assert!(bridge.send(UiCommand::CreateManualWorkspace {
            session: 4,
            name: "Wizard".into(),
            root_dir: project.clone()
        }));
        let ws = loop {
            if let UiEvent::ManualWorkspaceCreated { workspace, .. } = events.recv().await.unwrap()
            {
                assert!(!workspace.needs_default_panes());
                assert!(workspace.panes.is_empty());
                break workspace.id;
            }
        };
        assert!(bridge.send(UiCommand::InstallSetupTool {
            workspace_id: ws,
            argv: vec![
                "sh".into(),
                "-c".into(),
                r#"read -r answer && [ "$answer" = resume ] && touch "$1""#.into(),
                "fixture".into(),
                "installed tool".into()
            ]
        }));
        let installer = loop {
            if let UiEvent::SetupInstallerStarted {
                workspace_id,
                pane_id,
            } = events.recv().await.unwrap()
            {
                assert_eq!(workspace_id, ws);
                break pane_id;
            }
        };

        // Keep the daemon and its PTY alive across a fresh bridge connection.
        tokio::task::spawn_blocking(move || bridge.shutdown())
            .await
            .unwrap();
        let (bridge, mut events) = connect();
        loop {
            if let UiEvent::WorkspacesLoaded(workspaces) = events.recv().await.unwrap() {
                assert_eq!(workspaces.len(), 1);
                let workspace = &workspaces[0];
                assert_eq!(workspace.id, ws);
                assert_eq!(workspace.panes.len(), 1);
                let pane = &workspace.panes[0];
                assert_eq!(pane.id, installer);
                assert!(!matches!(
                    pane.status,
                    daedalus_proto::PaneStatus::Exited { .. }
                ));
                break;
            }
        }
        assert!(bridge.send(UiCommand::SendInput {
            pane_id: installer,
            data: b"resume\n".to_vec()
        }));
        loop {
            if let UiEvent::ServerEvent(ServerEvent::PaneExited { pane_id, exit_code }) =
                events.recv().await.unwrap()
            {
                assert_eq!(pane_id, installer);
                assert_eq!(exit_code, Some(0));
                break;
            }
        }
        let entries = vec![
            Assignment {
                id: "agent".into(),
                name: "Unavailable agent".into(),
                role: PaneRole::Agent,
                argv: vec!["daedalus-test-absent-agent".into()],
            },
            Assignment {
                id: "serve".into(),
                name: "Serve".into(),
                role: PaneRole::Service,
                argv: vec!["touch".into(), "started service".into()],
            },
            Assignment {
                id: "test".into(),
                name: "Run tests".into(),
                role: PaneRole::Runner,
                argv: vec!["touch".into(), "unexpected tests".into()],
            },
        ];
        let changed = vec![Assignment {
            id: "concurrent".into(),
            name: "Saved by another client".into(),
            role: PaneRole::Agent,
            argv: vec!["touch".into(), "newly saved agent".into()],
        }];
        let mut other = IpcStream::connect(&sock).await.unwrap();
        write_frame(
            &mut other,
            &Request {
                id: 1,
                payload: ClientMessage::SetProjectSetup {
                    workspace_id: ws,
                    assignments: changed.clone(),
                    expected: None,
                },
            },
        )
        .await
        .unwrap();
        assert_eq!(
            read_frame::<_, ServerMessage>(&mut other).await.unwrap(),
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Ok),
            })
        );
        assert!(bridge.send(UiCommand::ApplySetup {
            workspace_id: ws,
            assignments: entries.clone(),
            launch: vec!["serve".into()],
            expected: ProjectSetupBaseline::default(),
            navigation: 5,
        }));
        loop {
            match events.recv().await.unwrap() {
                UiEvent::SetupApplied { error, .. } => {
                    assert!(error.is_some_and(|message| message.contains("another client")));
                    break;
                }
                UiEvent::AssignmentStarted { .. } => panic!("stale setup launched an assignment"),
                _ => {}
            }
        }
        assert!(bridge.send(UiCommand::LaunchStoredSetup {
            workspace_id: ws,
            navigation: 6
        }));
        let mut reopened = Vec::new();
        loop {
            match events.recv().await.unwrap() {
                UiEvent::AssignmentStarted { assignment, .. } => reopened.push(assignment),
                UiEvent::SetupApplied { error, .. } => {
                    assert_eq!(error, None);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(reopened, changed);

        assert!(bridge.send(UiCommand::ApplySetup {
            workspace_id: ws,
            assignments: entries.clone(),
            launch: vec!["agent".into(), "serve".into()],
            expected: ProjectSetupBaseline {
                assignments: Some(changed),
            },
            navigation: 7,
        }));
        let mut started = Vec::new();
        loop {
            match events.recv().await.unwrap() {
                UiEvent::AssignmentStarted { assignment, .. } => started.push(assignment.id),
                UiEvent::SetupApplied {
                    workspace_id,
                    error,
                } => {
                    assert_eq!(ws, workspace_id);
                    assert_eq!(error, None);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(started, ["serve"]);
        // The daemon owns the setup now, so nothing is written locally.
        assert!(assignments::load(ws).unwrap().is_empty());
        tokio::task::spawn_blocking(move || bridge.shutdown())
            .await
            .unwrap();
        let (bridge, mut events) = connect();
        loop {
            if let UiEvent::WorkspacesLoaded(workspaces) = events.recv().await.unwrap() {
                let workspace = workspaces.iter().find(|w| w.id == ws).unwrap();
                assert_eq!(workspace.setup.as_deref(), Some(entries.as_slice()));
                break;
            }
        }
        while !project.join("started service").exists()
            || !project.join("installed tool").exists()
            || !project.join("newly saved agent").exists()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!project.join("unexpected tests").exists());
        tokio::task::spawn_blocking(move || bridge.shutdown())
            .await
            .unwrap();
    })
    .await
    .expect("wizard setup timed out");
    stop.send(()).unwrap();
    daemon.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn held_widget_preview_does_not_delay_typing_or_paste() {
    use daedalus_proto::workbench::{
        CommandOutput, NamedSource, WidgetDefinition, WidgetSource, WorkspaceCommand,
    };
    use daedalus_ui::bridge::WorkbenchOperation;

    async fn request(stream: &mut IpcStream, payload: ClientMessage) -> ResponsePayload {
        write_frame(stream, &Request { id: 1, payload })
            .await
            .unwrap();
        let Some(ServerMessage::Response { result, .. }) = read_frame(stream).await.unwrap() else {
            panic!("expected daemon response");
        };
        result.unwrap()
    }

    const TOKEN: &str = "widget-lane-test-token";
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_auth(
        sock.clone(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
        Some(TOKEN.into()),
    )
    .await
    .unwrap();
    let (stop, done) = oneshot::channel();
    let server = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));

    let mut peer = IpcStream::connect(&sock).await.unwrap();
    assert_eq!(
        request(
            &mut peer,
            ClientMessage::Authenticate {
                token: TOKEN.into()
            }
        )
        .await,
        ResponsePayload::Ok,
    );
    let ResponsePayload::WorkspaceCreated(workspace) = request(
        &mut peer,
        ClientMessage::CreateManualWorkspace {
            name: "Widget input".into(),
            root_dir: dir.path().to_path_buf(),
        },
    )
    .await
    else {
        panic!("expected workspace");
    };
    let ResponsePayload::PaneSpawned(pane) = request(&mut peer, ClientMessage::SpawnPane {
        workspace_id: workspace.id, role: PaneRole::Agent,
        command: Some(vec!["sh".into(), "-c".into(),
            "IFS= read -r typed; IFS= read -r pasted; printf '%s/%s' \"$typed\" \"$pasted\" > received".into()]),
        cols: 80, rows: 24, shell: None, env: Default::default(),
    }).await else { panic!("expected agent pane"); };

    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            socket_path: sock,
            initial_dir: dir.path().to_path_buf(),
            bootstrap_explicit_dir: false,
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some(TOKEN.into()),
        },
        Arc::new(ChannelSink { tx }),
    );

    let preview = ClientMessage::PreviewWidget {
        workspace_id: workspace.id,
        name: "Held preview".into(),
        definition: WidgetDefinition {
            sources: vec![NamedSource {
                id: "command".into(),
                source: WidgetSource::Command {
                    command: WorkspaceCommand {
                        argv: vec![
                            "sh".into(),
                            "-c".into(),
                            concat!(
                                "touch widget-started; ",
                                "while [ ! -f widget-release ]; do sleep .02; done; ",
                                "printf 'ready'"
                            )
                            .into(),
                        ],
                        env: vec![],
                        timeout_seconds: Some(20),
                    },
                    refresh: Default::default(),
                    output: CommandOutput::Text { contains: None },
                },
            }],
            ..Default::default()
        },
    };

    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(events.recv().await.unwrap(), UiEvent::WorkspacesLoaded(_)) {}
        assert!(bridge.send(UiCommand::Workbench {
            workspace_id: workspace.id,
            operation: WorkbenchOperation::Read,
            request: Box::new(preview),
        }));
        while !dir.path().join("widget-started").is_file() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(bridge.send(UiCommand::SendInput {
            pane_id: pane.id,
            data: b"typed\n".to_vec()
        }));
        assert!(bridge.send(UiCommand::Paste {
            pane_id: pane.id,
            data: b"pasted".to_vec()
        }));
        assert!(bridge.send(UiCommand::SendInput {
            pane_id: pane.id,
            data: b"\n".to_vec()
        }));
        while std::fs::read_to_string(dir.path().join("received"))
            .as_deref()
            .ok()
            != Some("typed/pasted")
        {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        std::fs::write(dir.path().join("widget-release"), "").unwrap();
        loop {
            match events.recv().await.unwrap() {
                UiEvent::Workbench { response, .. } => {
                    assert!(matches!(*response, Ok(ResponsePayload::WidgetResult(_))));
                    break;
                }
                UiEvent::Disconnected => panic!("widget execution disconnected terminal input"),
                _ => {}
            }
        }
        assert_eq!(
            request(&mut peer, ClientMessage::ClosePane { pane_id: pane.id }).await,
            ResponsePayload::Ok
        );
        loop {
            if let UiEvent::WorkspaceMembershipLoaded(workspaces) = events.recv().await.unwrap()
                && workspaces
                    .iter()
                    .any(|updated| updated.id == workspace.id && updated.panes.is_empty())
            {
                break;
            }
        }
    })
    .await
    .expect("terminal input or widget completion stalled");

    drop(peer);
    tokio::task::spawn_blocking(move || bridge.shutdown())
        .await
        .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn held_worktree_discovery_does_not_delay_terminal_input() {
    use daedalus_proto::PaneId;
    use daedalus_proto::actions_v2::{ActionReply, ActionRequest, EventCursor};
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(peer: &mut TcpStream, request: &Request, value: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(value),
            },
        )
        .await
        .unwrap();
    }

    const TOKEN: &str = "discovery-test-token";
    for typed in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let bridge = DaemonBridge::start(
            BridgeConfig {
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                bootstrap_explicit_dir: false,
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: Some(TOKEN.into()),
            },
            Arc::new(ChannelSink { tx }),
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            let (mut main, _) = listener.accept().await.unwrap();
            let auth = ClientMessage::Authenticate { token: TOKEN.into() };
            for (expected, response) in [
                (auth.clone(), ResponsePayload::Ok),
                (
                    ClientMessage::Ping,
                    ResponsePayload::Pong(daedalus_proto::PongInfo {
                        version: "test".into(),
                        action_v2_ids: if typed {
                            vec!["worktree.list".into()]
                        } else {
                            Vec::new()
                        },
                        ..Default::default()
                    }),
                ),
                (
                    ClientMessage::Subscribe { pane_ids: None, project_setup_events: false },
                    ResponsePayload::Ok,
                ),
                (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(vec![])),
            ] {
                let request: Request = read_frame(&mut main).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                reply(&mut main, &request, response).await;
            }
            while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}

            let repo_dir = std::path::PathBuf::from("sample-worktree");
            assert!(bridge.send(UiCommand::DiscoverWorktrees { session: 4, repo_dir: repo_dir.clone() }));
            let (mut background, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                request = read_frame::<_, Request>(&mut main) => {
                    panic!("worktree discovery occupied the terminal connection: {:?}", request.unwrap());
                }
            };
            let request: Request = read_frame(&mut background).await.unwrap().unwrap();
            assert_eq!(request.payload, auth);
            reply(&mut background, &request, ResponsePayload::Ok).await;
            let discovery: Request = read_frame(&mut background).await.unwrap().unwrap();
            if typed {
                let ClientMessage::ExecuteActionV2(ref call) = discovery.payload else {
                    panic!("expected typed worktree discovery");
                };
                assert_eq!(call.request, ActionRequest::DiscoverWorktrees { repo_dir });
            } else {
                assert_eq!(discovery.payload, ClientMessage::DiscoverWorktrees { repo_dir });
            }

            let pane_id = PaneId::new();
            let data = b"next input\n".to_vec();
            assert!(bridge.send(UiCommand::SendInput { pane_id, data: data.clone() }));
            let input: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(input.payload, ClientMessage::SendInput { pane_id, data });
            reply(&mut main, &input, ResponsePayload::Ok).await;

            let worktrees = ResponsePayload::Worktrees(vec![]);
            let response = if typed {
                ResponsePayload::ActionV2(Box::new(ActionReply {
                    result: worktrees.into(),
                    cursor: EventCursor { epoch: uuid::Uuid::new_v4(), sequence: 0 },
                }))
            } else {
                worktrees
            };
            reply(&mut background, &discovery, response).await;
            loop {
                if let UiEvent::WorktreesDiscovered { session, result } = events.recv().await.unwrap() {
                    assert_eq!(session, 4);
                    assert!(result.unwrap().is_empty());
                    break;
                }
            }
            tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
        })
        .await
        .expect("worktree discovery delayed terminal input");
    }
}

#[tokio::test]
async fn managed_plan_write_checks_workspace_after_authentication() {
    use daedalus_proto::WorkspaceId;
    use daedalus_proto::actions_v2::{ActionReply, ActionRequest, EventCursor};
    use daedalus_proto::agent_plan::{self, Command};
    use daedalus_ui::state::AppState;
    use tokio::net::{TcpListener, TcpStream};
    use uuid::Uuid;

    async fn respond(peer: &mut TcpStream, id: u64, payload: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(payload),
            },
        )
        .await
        .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("fixture-token".into()),
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(8), async {
        let (mut session, _) = listener.accept().await.unwrap();
        let authenticate = ClientMessage::Authenticate {
            token: "fixture-token".into(),
        };
        for (expected, response) in [
            (authenticate.clone(), ResponsePayload::Ok),
            (
                ClientMessage::Ping,
                ResponsePayload::Pong(daedalus_proto::PongInfo {
                    version: "test".into(),
                    action_v2_ids: vec!["agent.plan.apply".into()],
                    ..Default::default()
                }),
            ),
            (
                ClientMessage::Subscribe {
                    pane_ids: None,
                    project_setup_events: false,
                },
                ResponsePayload::Ok,
            ),
            (
                ClientMessage::ListWorkspaces,
                ResponsePayload::Workspaces(vec![]),
            ),
        ] {
            let request: Request = read_frame(&mut session).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            respond(&mut session, request.id, response).await;
        }
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}

        for retire_before_send in [false, true] {
            let workspace_id = WorkspaceId::new();
            let mut state = AppState::default();
            state.active_workspace_id = Some(workspace_id);
            let ticket = Uuid::new_v4();
            let request = ActionRequest::AgentPlanApply {
                workspace_id,
                command: Command::Approve {
                    plan_id: Uuid::new_v4(),
                    revision: 2,
                },
            };
            assert!(bridge.send(UiCommand::AgentPlan {
                ticket,
                request: request.clone(),
                scope: state.agent_board.scope.clone(),
            }));

            let (mut peer, _) = listener.accept().await.unwrap();
            let auth: Request = read_frame(&mut peer).await.unwrap().unwrap();
            assert_eq!(auth.payload, authenticate);
            if retire_before_send {
                state.select_workspace(WorkspaceId::new());
            }
            respond(&mut peer, auth.id, ResponsePayload::Ok).await;
            let applied = read_frame::<_, Request>(&mut peer).await.unwrap();
            if retire_before_send {
                assert!(applied.is_none(), "retired workspace sent a plan request");
            } else {
                let applied = applied.expect("the current workspace should send Apply");
                let ClientMessage::ExecuteActionV2(action) = applied.payload else {
                    panic!("expected a typed plan write")
                };
                assert_eq!(action.request, request);
                assert_eq!(action.request_id, Some(ticket));
                state.select_workspace(WorkspaceId::new());
                respond(
                    &mut peer,
                    applied.id,
                    ResponsePayload::ActionV2(Box::new(ActionReply {
                        result: ResponsePayload::AgentPlan(agent_plan::Reply {
                            board: agent_plan::Board::default(),
                            claim: None,
                            revision: None,
                        })
                        .into(),
                        cursor: EventCursor {
                            epoch: Uuid::new_v4(),
                            sequence: 0,
                        },
                    })),
                )
                .await;
            }
            loop {
                if let UiEvent::AgentPlan {
                    workspace_id: routed_workspace,
                    ticket: routed_ticket,
                    result,
                } = events.recv().await.unwrap()
                {
                    assert_eq!(routed_workspace, workspace_id);
                    assert_eq!(routed_ticket, ticket);
                    if retire_before_send {
                        assert!(
                            result.unwrap_err().contains("workspace changed"),
                            "expected a workspace scope error"
                        );
                    } else {
                        assert_eq!(result.unwrap(), agent_plan::Board::default());
                    }
                    break;
                }
            }
        }
        tokio::task::spawn_blocking(move || bridge.shutdown())
            .await
            .unwrap();
        drop(session);
    })
    .await
    .expect("managed plan bridge test stalled");
}

#[tokio::test]
async fn reconnect_hydrates_surviving_pane_before_ready_and_recents_do_not_delay_input() {
    use daedalus_proto::{GridSnapshot, PaneId, ProtoError, WorkspaceId, WorkspaceInfo};
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(peer: &mut TcpStream, result: ResponsePayload) -> ClientMessage {
        let request: Request = read_frame(peer).await.unwrap().unwrap();
        write_frame(
            peer,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(result),
            },
        )
        .await
        .unwrap();
        request.payload
    }

    async fn handshake(listener: &TcpListener) -> TcpStream {
        let (mut peer, _) = listener.accept().await.unwrap();
        assert_eq!(
            reply(&mut peer, ResponsePayload::Ok).await,
            ClientMessage::Authenticate {
                token: "fixture-token".into()
            }
        );
        assert_eq!(
            reply(
                &mut peer,
                ResponsePayload::Pong(daedalus_proto::PongInfo {
                    version: "test".into(),
                    vt_backend: "builtin".into(),
                    isolation_mode: "test".into(),
                    recent_projects_supported: true,
                    ..Default::default()
                }),
            )
            .await,
            ClientMessage::Ping
        );
        assert_eq!(
            reply(&mut peer, ResponsePayload::Ok).await,
            ClientMessage::Subscribe {
                pane_ids: None,
                project_setup_events: false,
            }
        );
        peer
    }

    async fn hold_recents(listener: &TcpListener) -> (TcpStream, u64) {
        let (mut peer, _) = listener.accept().await.unwrap();
        assert_eq!(
            reply(&mut peer, ResponsePayload::Ok).await,
            ClientMessage::Authenticate {
                token: "fixture-token".into()
            }
        );
        let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
        assert_eq!(request.payload, ClientMessage::ListRecentProjects);
        (peer, request.id)
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("fixture-token".into()),
        },
        Arc::new(ChannelSink { tx }),
    );
    let workspace_id = WorkspaceId::new();
    let pane_id = PaneId::new();
    let workspace: WorkspaceInfo = toml::from_str(&format!(
        r#"id = "{workspace_id}"
           name = "Existing project"
           root_dir = "."
           slot_index = 0
           injected_env = {{}}
           [[panes]]
           id = "{pane_id}"
           workspace_id = "{workspace_id}"
           role = "agent"
           status = "idle"
           cols = 80
           rows = 24
           has_failure_trace = false"#
    ))
    .unwrap();
    let closed_pane = PaneId::new();
    let mut before_close = workspace.clone();
    let mut closing = workspace.panes[0].clone();
    closing.id = closed_pane;
    before_close.panes.insert(0, closing);

    tokio::time::timeout(Duration::from_secs(8), async {
        let mut first = handshake(&listener).await;
        assert_eq!(
            reply(&mut first, ResponsePayload::Workspaces(vec![])).await,
            ClientMessage::ListWorkspaces
        );
        let (mut first_recents, _) = hold_recents(&listener).await;
        drop(first);
        while !matches!(events.recv().await.unwrap(), UiEvent::Disconnected) {}
        assert!(
            read_frame::<_, Request>(&mut first_recents)
                .await
                .unwrap()
                .is_none(),
            "ending a session must cancel its recents connection"
        );

        let mut second = handshake(&listener).await;
        assert_eq!(
            reply(&mut second, ResponsePayload::Workspaces(vec![before_close])).await,
            ClientMessage::ListWorkspaces
        );
        let vanished: Request = read_frame(&mut second).await.unwrap().unwrap();
        assert_eq!(
            vanished.payload,
            ClientMessage::GetSnapshot {
                pane_id: closed_pane
            }
        );
        assert!(bridge.send(UiCommand::SendInput {
            pane_id,
            data: b"buffered".to_vec(),
        }));
        write_frame(
            &mut second,
            &ServerMessage::Response {
                id: vanished.id,
                result: Err(ProtoError::PaneNotFound(closed_pane)),
            },
        )
        .await
        .unwrap();
        let snapshot: Request = read_frame(&mut second).await.unwrap().unwrap();
        assert_eq!(snapshot.payload, ClientMessage::GetSnapshot { pane_id });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), async {
                while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
            })
            .await
            .is_err(),
            "readiness must wait for terminal hydration"
        );
        write_frame(
            &mut second,
            &ServerMessage::Response {
                id: snapshot.id,
                result: Ok(ResponsePayload::Snapshot(GridSnapshot {
                    terminal_modes: Default::default(),
                    pane_id,
                    seq: 1,
                    cols: 80,
                    rows: 24,
                    cursor: Default::default(),
                    rows_data: vec![],
                    scrollback_len: 0,
                    history_generation: 0,
                    insight: None,
                    activity: None,
                })),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            reply(&mut second, ResponsePayload::Workspaces(vec![workspace])).await,
            ClientMessage::ListWorkspaces
        );
        let (mut recents, request_id) = hold_recents(&listener).await;
        let mut reconciled = false;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::WorkspaceMembershipLoaded(workspaces) => {
                    assert_eq!(workspaces.len(), 1);
                    assert_eq!(
                        workspaces[0]
                            .panes
                            .iter()
                            .map(|pane| pane.id)
                            .collect::<Vec<_>>(),
                        [pane_id]
                    );
                    reconciled = true;
                }
                UiEvent::Connected => break,
                UiEvent::Disconnected => panic!("closing a pane disconnected the bridge"),
                _ => {}
            }
        }
        assert!(reconciled);
        assert_eq!(
            reply(&mut second, ResponsePayload::Ok).await,
            ClientMessage::SendInput {
                pane_id,
                data: b"buffered".to_vec(),
            }
        );
        write_frame(
            &mut recents,
            &ServerMessage::Response {
                id: request_id,
                result: Ok(ResponsePayload::RecentProjects(vec![])),
            },
        )
        .await
        .unwrap();
        loop {
            if let UiEvent::RecentProjectsLoaded(projects) = events.recv().await.unwrap() {
                assert!(projects.is_empty());
                break;
            }
        }
    })
    .await
    .expect("bridge stalled during reconnect or recents fetch");
}

#[tokio::test]
async fn held_terminal_reads_leave_input_and_primary_connection_available() {
    use daedalus_proto::PaneId;
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(
        peer: &mut TcpStream,
        id: u64,
        result: Result<ResponsePayload, daedalus_proto::ProtoError>,
    ) {
        write_frame(peer, &ServerMessage::Response { id, result })
            .await
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let auth = ClientMessage::Authenticate {
        token: "terminal-read-token".into(),
    };
    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            bootstrap_explicit_dir: false,
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("terminal-read-token".into()),
        },
        Arc::new(ChannelSink { tx }),
    );
    tokio::time::timeout(Duration::from_secs(8), async {
        let (mut main, _) = listener.accept().await.unwrap();
        for (expected, response) in [
            (auth.clone(), ResponsePayload::Ok),
            (ClientMessage::Ping, ResponsePayload::Pong(Default::default())),
            (ClientMessage::Subscribe { pane_ids: None, project_setup_events: false }, ResponsePayload::Ok),
            (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(vec![])),
        ] {
            let request: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            reply(&mut main, request.id, Ok(response)).await;
        }
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
        let pane_id = PaneId::new();
        let input_pane = PaneId::new();
        let search = |query: &str, generation| UiCommand::SearchPane {
            pane_id, query: query.into(), case_sensitive: false, generation,
        };
        for command in [
            search("first", 7),
            UiCommand::RequestScrollback { pane_id, generation: 9, offset_from_bottom: 1, count: 2, live_rows: 2 },
        ] {
            let is_search = matches!(command, UiCommand::SearchPane { .. });
            assert!(bridge.send(command));
            let (mut background, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                request = read_frame::<_, Request>(&mut main) => {
                    panic!("terminal read occupied the primary connection: {:?}", request.unwrap());
                }
            };
            let request: Request = read_frame(&mut background).await.unwrap().unwrap();
            assert_eq!(request.payload, auth);
            reply(&mut background, request.id, Ok(ResponsePayload::Ok)).await;
            let read: Request = read_frame(&mut background).await.unwrap().unwrap();
            if is_search {
                assert!(matches!(read.payload, ClientMessage::SearchPane { pane_id: pane, ref query, .. } if pane == pane_id && query == "first"));
            } else {
                assert!(matches!(read.payload, ClientMessage::GetScrollback { pane_id: pane, count: 2, .. } if pane == pane_id));
            }
            let bytes = b"another pane\n".to_vec();
            assert!(bridge.send(UiCommand::SendInput { pane_id: input_pane, data: bytes.clone() }));
            let input: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(input.payload, ClientMessage::SendInput { pane_id: input_pane, data: bytes });
            reply(&mut main, input.id, Ok(ResponsePayload::Ok)).await;
            if is_search {
                assert!(bridge.send(search("superseded", 8)));
                assert!(bridge.send(search("latest", 10)));
                assert!(bridge.send(UiCommand::SendInput { pane_id: input_pane, data: b"barrier".to_vec() }));
                let barrier: Request = read_frame(&mut main).await.unwrap().unwrap();
                reply(&mut main, barrier.id, Ok(ResponsePayload::Ok)).await;
                reply(&mut background, read.id, Ok(ResponsePayload::SearchMatches { pane_id, total_scrollback: 2, matches: vec![] })).await;
                let (mut newest, _) = listener.accept().await.unwrap();
                let request: Request = read_frame(&mut newest).await.unwrap().unwrap();
                assert_eq!(request.payload, auth);
                reply(&mut newest, request.id, Ok(ResponsePayload::Ok)).await;
                let request: Request = read_frame(&mut newest).await.unwrap().unwrap();
                assert!(matches!(request.payload, ClientMessage::SearchPane { ref query, .. } if query == "latest"));
                reply(&mut newest, request.id, Err(daedalus_proto::ProtoError::InvalidRequest("search denied in fixture".into()))).await;
                loop {
                    match events.recv().await.unwrap() {
                        UiEvent::SearchFailed { pane_id: pane, generation: 10, message } => {
                            assert_eq!(pane, pane_id);
                            assert!(message.contains("search denied in fixture"));
                            break;
                        }
                        UiEvent::SearchResults { generation: 7 | 8, .. } => panic!("superseded search published"),
                        UiEvent::Disconnected => panic!("the terminal-read failure closed the primary connection"),
                        _ => {}
                    }
                }
            } else {
                reply(&mut background, read.id, Ok(ResponsePayload::ScrollbackRows { pane_id, total_scrollback: 2, rows: vec![], page: None })).await;
                loop {
                    if let UiEvent::ScrollbackLoaded { pane_id: pane, generation: 9, .. } = events.recv().await.unwrap() {
                        assert_eq!(pane, pane_id);
                        break;
                    }
                }
            }
        }
        tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
    }).await.expect("a secondary terminal read stalled the fixture");
}

#[tokio::test]
async fn held_local_approval_poll_does_not_delay_terminal_input() {
    exercise_local_approval(false).await;
}

#[tokio::test]
async fn pane_view_declines_navigation_during_clipboard_approval() {
    exercise_local_approval(true).await;
}

async fn exercise_local_approval(viewer: bool) {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::actions_v2::client_local::{
        ClientCommand, ClientReply, Completion, Prompt,
    };
    use daedalus_proto::{PaneId, ProtoError};
    use tokio::net::{TcpListener, TcpStream};

    async fn respond(peer: &mut TcpStream, request: Request, response: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(response),
            },
        )
        .await
        .unwrap();
    }

    fn prompt(approval_id: uuid::Uuid) -> ResponsePayload {
        ResponsePayload::LocalClient(ClientReply::Prompt(Some(Box::new(Prompt {
            approval_id,
            requester: ActionOrigin::DaemonRpc,
            request: ActionRequest::ClipboardReadText {},
            expires_in_ms: 1000,
        }))))
    }

    async fn expect_begin(peer: &mut TcpStream, approval_id: uuid::Uuid) -> Request {
        loop {
            let request: Request = read_frame(peer).await.unwrap().unwrap();
            match request.payload {
                ClientMessage::LocalClient(ClientCommand::Poll | ClientCommand::PollViewer) => {
                    respond(peer, request, prompt(approval_id)).await;
                }
                ClientMessage::LocalClient(ClientCommand::Begin {
                    approval_id: approved,
                }) => {
                    assert_eq!(approved, approval_id);
                    return request;
                }
                other => panic!("expected approval on the registered socket, got {other:?}"),
            }
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let token = "local-approval-fixture";
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some(token.into()),
        },
        Arc::new(ChannelSink { tx }),
    );

    let poll_command = ClientMessage::LocalClient(if viewer {
        ClientCommand::PollViewer
    } else {
        ClientCommand::Poll
    });
    let mut actions = vec!["client.sessions.list".into()];
    if viewer {
        actions.push("pane.view".into());
    }
    tokio::time::timeout(Duration::from_secs(8), async {
        let (mut main, _) = listener.accept().await.unwrap();
        let auth = ClientMessage::Authenticate { token: token.into() };
        for (payload, response) in [
            (auth.clone(), ResponsePayload::Ok),
            (ClientMessage::Ping, ResponsePayload::Pong(daedalus_proto::PongInfo {
                action_v2_ids: actions,
                ..Default::default()
            })),
            (ClientMessage::Subscribe { pane_ids: None, project_setup_events: false }, ResponsePayload::Ok),
            (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(vec![])),
        ] {
            let request: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(request.payload, payload);
            respond(&mut main, request, response).await;
        }
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
        let (mut local, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            unexpected = read_frame::<_, Request>(&mut main) => {
                panic!("local approvals occupied the primary connection: {:?}", unexpected.unwrap());
            }
        };
        let request: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert_eq!(request.payload, auth);
        respond(&mut local, request, ResponsePayload::Ok).await;
        let registered: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert!(matches!(registered.payload, ClientMessage::RegisterDesktopClient { .. }));
        respond(&mut local, registered, ResponsePayload::Ok).await;
        let poll: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert_eq!(poll.payload, poll_command);

        let pane_id = PaneId::new();
        let data = b"input during local approval poll".to_vec();
        assert!(bridge.send(UiCommand::SendInput { pane_id, data: data.clone() }));
        let input: Request = read_frame(&mut main).await.unwrap().unwrap();
        assert_eq!(input.payload, ClientMessage::SendInput { pane_id, data });
        respond(&mut main, input, ResponsePayload::Ok).await;
        let expired = uuid::Uuid::new_v4();
        respond(&mut local, poll, prompt(expired)).await;
        while !matches!(events.recv().await.unwrap(), UiEvent::LocalPrompt(Some(p)) if p.approval_id == expired) {}
        assert!(bridge.send(UiCommand::DecideLocalAction { approval_id: expired, approved: true }));
        let refused = expect_begin(&mut local, expired).await;
        write_frame(&mut local, &ServerMessage::Response {
            id: refused.id,
            result: Err(ProtoError::InvalidRequest("Local approval is no longer pending.".into())),
        }).await.unwrap();

        let poll: Request = read_frame(&mut local).await.unwrap()
            .expect("refusal must preserve the registered approval socket");
        assert_eq!(poll.payload, poll_command);

        let approval_id = uuid::Uuid::new_v4();
        respond(&mut local, poll, prompt(approval_id)).await;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::LocalPrompt(Some(p)) if p.approval_id == approval_id => break,
                UiEvent::RunLocalAction(_) => panic!("a refused approval must never run"),
                _ => {}
            }
        }
        if viewer {
            // The daemon prioritizes the shorter navigation deadline, even
            // while the clipboard approval is still visible.
            let poll: Request = read_frame(&mut local).await.unwrap().unwrap();
            assert_eq!(poll.payload, poll_command);
            let navigation = uuid::Uuid::new_v4();
            let view = Prompt {
                approval_id: navigation,
                requester: ActionOrigin::DaemonRpc,
                request: ActionRequest::PaneView {
                    workspace_id: daedalus_proto::WorkspaceId::new(),
                    pane_id,
                    revision: 3,
                    zoom: Some(true),
                },
                expires_in_ms: 5000,
            };
            respond(&mut local, poll, ResponsePayload::LocalClient(ClientReply::Prompt(Some(Box::new(view))))).await;
            let decline: Request = read_frame(&mut local).await.unwrap().unwrap();
            assert_eq!(decline.payload, ClientMessage::LocalClient(ClientCommand::Decline { approval_id: navigation }));
            // Queue the user's decision before the refusal has returned.
            assert!(bridge.send(UiCommand::DecideLocalAction { approval_id, approved: true }));
            respond(&mut local, decline, ResponsePayload::LocalClient(ClientReply::Ok)).await;
        } else {
            assert!(bridge.send(UiCommand::DecideLocalAction { approval_id, approved: true }));
        }
        let begin = expect_begin(&mut local, approval_id).await;
        respond(&mut local, begin, ResponsePayload::LocalClient(ClientReply::Ok)).await;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::RunLocalAction(prompt) => {
                    assert_eq!(prompt.approval_id, approval_id);
                    break;
                }
                UiEvent::ApplyPaneView { .. } => panic!("navigation displaced an open approval"),
                _ => {}
            }
        }
        assert!(bridge.send(UiCommand::FinishLocalAction { approval_id, outcome: Completion::Cancelled }));
        let finish: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert_eq!(finish.payload, ClientMessage::LocalClient(ClientCommand::Finish { approval_id, outcome: Completion::Cancelled }));
        respond(&mut local, finish, ResponsePayload::LocalClient(ClientReply::Ok)).await;

        let poll: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert_eq!(poll.payload, poll_command);
        let data = b"input awaiting a reply".to_vec();
        assert!(bridge.send(UiCommand::SendInput { pane_id, data: data.clone() }));
        let unresolved: Request = read_frame(&mut main).await.unwrap().unwrap();
        assert_eq!(unresolved.payload, ClientMessage::SendInput { pane_id, data });

        let retired_id = uuid::Uuid::new_v4();
        respond(&mut local, poll, prompt(retired_id)).await;
        // The next poll proves the worker processed the previous prompt while the
        // primary session was still waiting for a command acknowledgement.
        let poll: Request = read_frame(&mut local).await.unwrap().unwrap();
        assert_eq!(poll.payload, poll_command);
        drop(main);
        loop {
            match events.recv().await.unwrap() {
                UiEvent::Disconnected => break,
                UiEvent::LocalPrompt(Some(p)) if p.approval_id == retired_id => {
                    panic!("a queued approval escaped the disconnected session");
                }
                _ => {}
            }
        }
        assert!(read_frame::<_, Request>(&mut local).await.unwrap().is_none());
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, UiEvent::LocalPrompt(Some(p)) if p.approval_id == retired_id));
        }
        tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
    }).await.expect("held local approval poll delayed input");
}

#[tokio::test]
async fn held_inactive_snapshot_does_not_delay_active_terminal_readiness() {
    use daedalus_proto::{GridSnapshot, PaneId, ProtoError, WorkspaceId, WorkspaceInfo};
    use tokio::net::{TcpListener, TcpStream};

    async fn respond(peer: &mut TcpStream, id: u64, response: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(response),
            },
        )
        .await
        .unwrap();
    }
    let workspace = |name, id: WorkspaceId, pane_id: PaneId| -> WorkspaceInfo {
        toml::from_str(&format!(
            r#"id = "{id}"
            name = "{name}"
            root_dir = "."
            slot_index = 0
            injected_env = {{}}
            [[panes]]
            id = "{pane_id}"
            workspace_id = "{id}"
            role = "agent"
            status = "idle"
            cols = 80
            rows = 24
            has_failure_trace = false"#
        ))
        .unwrap()
    };

    struct HintedSink {
        active_workspace: WorkspaceId,
        channel: ChannelSink,
    }
    impl UiEventSink for HintedSink {
        fn emit(&self, event: UiEvent) {
            self.channel.emit(event);
        }

        fn active_workspace_hint(&self) -> Option<WorkspaceId> {
            Some(self.active_workspace)
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let active = PaneId::new();
    let inactive = PaneId::new();
    let active_workspace = workspace("Active", WorkspaceId::new(), active);
    let inactive_workspace = workspace("Inactive", WorkspaceId::new(), inactive);
    let (tx, mut events) = mpsc::unbounded_channel();
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: None,
        },
        Arc::new(HintedSink {
            active_workspace: active_workspace.id,
            channel: ChannelSink { tx },
        }),
    );

    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut main, _) = listener.accept().await.unwrap();
        for response in [
            ResponsePayload::Pong(Default::default()),
            ResponsePayload::Ok,
            ResponsePayload::Workspaces(vec![inactive_workspace, active_workspace]),
        ] {
            let request: Request = read_frame(&mut main).await.unwrap().unwrap();
            respond(&mut main, request.id, response).await;
        }
        let initial: Request = read_frame(&mut main).await.unwrap().unwrap();
        assert_eq!(initial.payload, ClientMessage::GetSnapshot { pane_id: active });
        respond(&mut main, initial.id, ResponsePayload::Snapshot(GridSnapshot {
            pane_id: active, seq: 1, cols: 80, rows: 24, cursor: Default::default(), rows_data: vec![],
            history_generation: 0, scrollback_len: 0, terminal_modes: Default::default(),
            activity: None, insight: None,
        })).await;
        let (mut background, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            unexpected = read_frame::<_, Request>(&mut main) => {
                panic!("inactive hydration occupied the primary connection: {:?}", unexpected.unwrap());
            }
        };
        let pending: Request = read_frame(&mut background).await.unwrap().unwrap();
        assert_eq!(pending.payload, ClientMessage::GetSnapshot { pane_id: inactive });
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
        let data = b"active input".to_vec();
        assert!(bridge.send(UiCommand::SendInput { pane_id: active, data: data.clone() }));
        let input: Request = read_frame(&mut main).await.unwrap().unwrap();
        assert_eq!(input.payload, ClientMessage::SendInput { pane_id: active, data });
        respond(&mut main, input.id, ResponsePayload::Ok).await;

        write_frame(&mut background, &ServerMessage::Response {
            id: pending.id,
            result: Err(ProtoError::InvalidRequest("Snapshot unavailable.".into())),
        }).await.unwrap();
        while !matches!(events.recv().await.unwrap(), UiEvent::DeferredSnapshot {
            pane_id, snapshot: None, retry_on_visible: true,
        } if pane_id == inactive) {}

        assert!(bridge.send(UiCommand::RetryDeferredSnapshot { pane_id: inactive }));
        let (mut retry, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            unexpected = read_frame::<_, Request>(&mut main) => {
                panic!("deferred retry occupied the primary connection: {:?}", unexpected.unwrap());
            }
        };
        let request: Request = read_frame(&mut retry).await.unwrap().unwrap();
        assert_eq!(request.payload, ClientMessage::GetSnapshot { pane_id: inactive });
        respond(&mut retry, request.id, ResponsePayload::Snapshot(GridSnapshot {
            pane_id: inactive, seq: 2, cols: 80, rows: 24, cursor: Default::default(), rows_data: vec![],
            history_generation: 0, scrollback_len: 0, terminal_modes: Default::default(),
            activity: None, insight: None,
        })).await;
        while !matches!(events.recv().await.unwrap(), UiEvent::DeferredSnapshot {
            pane_id, snapshot: Some(snapshot), retry_on_visible: false,
        } if pane_id == inactive && snapshot.seq == 2) {}

        tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
        assert!(read_frame::<_, Request>(&mut background).await.unwrap().is_none());
    }).await.expect("inactive hydration delayed terminal readiness");
}

#[tokio::test]
async fn held_setup_inspection_leaves_primary_input_available() {
    exercise_held_inspections(false).await;
}

#[tokio::test]
async fn held_diagnostics_preserve_the_primary_session_and_input() {
    exercise_held_inspections(true).await;
}

async fn exercise_held_inspections(diagnostics: bool) {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::{
        ActionReply, ActionRequest, ActionValue, BoardSummary, EventCursor, SessionInspection,
        WorkspaceInspection,
    };
    use daedalus_proto::{PaneId, PongInfo, ProtoError, WorkspaceId, WorkspaceInfo};
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(peer: &mut TcpStream, id: u64, result: Result<ResponsePayload, ProtoError>) {
        write_frame(peer, &ServerMessage::Response { id, result })
            .await
            .unwrap();
    }

    fn typed(result: ActionValue) -> ResponsePayload {
        ResponsePayload::ActionV2(Box::new(ActionReply {
            result,
            cursor: EventCursor {
                epoch: uuid::Uuid::nil(),
                sequence: 0,
            },
        }))
    }

    async fn send_input(bridge: &DaemonBridge, main: &mut TcpStream, pane_id: PaneId) {
        let data = b"input during inspection".to_vec();
        assert!(bridge.send(UiCommand::SendInput {
            pane_id,
            data: data.clone()
        }));
        let request: Request = read_frame(main).await.unwrap().unwrap();
        assert_eq!(request.payload, ClientMessage::SendInput { pane_id, data });
        reply(main, request.id, Ok(ResponsePayload::Ok)).await;
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let auth = ClientMessage::Authenticate {
        token: "desktop fixture".into(),
    };
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("desktop fixture".into()),
        },
        Arc::new(ChannelSink { tx }),
    );

    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut main, _) = listener.accept().await.unwrap();
        for (expected, response) in [
            (auth.clone(), ResponsePayload::Ok),
            (ClientMessage::Ping, ResponsePayload::Pong(PongInfo {
                version: "fixture".into(),
                inspect_setup_supported: true,
                action_v2_ids: vec![
                    "terminal.take_resize_ownership".into(),
                    "workspace.inspect".into(),
                    "session.inspect".into(),
                ],
                ..Default::default()
            })),
            (ClientMessage::Subscribe {
                pane_ids: None,
                project_setup_events: false,
            }, ResponsePayload::Ok),
            (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(vec![])),
        ] {
            let request: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            reply(&mut main, request.id, Ok(response)).await;
        }
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
        let pane_id = PaneId::new();
        assert!(bridge.send(UiCommand::ClaimTerminalSize(pane_id)));
        let claim: Request = read_frame(&mut main).await.unwrap().unwrap();
        let ClientMessage::ExecuteActionV2(call) = claim.payload else {
            panic!("expected primary session identity");
        };
        assert_eq!(call.request, ActionRequest::TakeResizeOwnership { pane_id });
        let session_id = call.session_id.unwrap();
        reply(&mut main, claim.id, Ok(typed(ActionValue::ResizeOwner {
            owner: Some(session_id),
        }))).await;

        let workspace_id = WorkspaceId::new();
        let ticket = uuid::Uuid::new_v4();
        let root_dir = std::path::PathBuf::from("/test/project");
        let executables = vec!["fixture-tool".into()];
        assert!(bridge.send(if diagnostics {
            UiCommand::InspectDiagnostics { workspace_id, ticket }
        } else {
            UiCommand::InspectSetup {
                session: 17,
                root_dir: root_dir.clone(),
                executables: executables.clone(),
            }
        }));
        let (mut background, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            unexpected = read_frame::<_, Request>(&mut main) => {
                panic!("inspection occupied the primary connection: {:?}", unexpected.unwrap());
            }
        };
        let authenticate: Request = read_frame(&mut background).await.unwrap().unwrap();
        assert_eq!(authenticate.payload, auth);
        reply(&mut background, authenticate.id, Ok(ResponsePayload::Ok)).await;
        let request: Request = read_frame(&mut background).await.unwrap().unwrap();

        send_input(&bridge, &mut main, pane_id).await;
        if diagnostics {
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected typed workspace inspection");
            };
            assert_eq!(call.request, ActionRequest::InspectWorkspace { workspace_id });
            assert_eq!(call.session_id, Some(session_id));
            let workspace: WorkspaceInfo = toml::from_str(&format!(
                "id = '{workspace_id}'\nname = 'Fixture'\nroot_dir = '.'\nslot_index = 0\ninjected_env = {{}}\npanes = []",
            )).unwrap();
            reply(&mut background, request.id, Ok(typed(ActionValue::Workspace(Box::new(
                WorkspaceInspection {
                    workspace,
                    workbench_revision: 42,
                    board: BoardSummary {
                        participants: 4,
                        proposals: 3,
                        tasks: 2,
                        orchestrator: None,
                        approval_mode: Default::default(),
                    },
                },
            ))))).await;
            let request: Request = read_frame(&mut background).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected typed session inspection");
            };
            assert_eq!(call.request, ActionRequest::InspectSession {});
            assert_eq!(call.session_id, Some(session_id));
            send_input(&bridge, &mut main, pane_id).await;
            reply(&mut background, request.id, Ok(typed(ActionValue::Session(
                SessionInspection {
                    session_id,
                    origin: ActionOrigin::HumanAuthenticated,
                    persistence_health: None,
                },
            )))).await;
            loop {
                if let UiEvent::Diagnostics { workspace_id: id, ticket: received, result } =
                    events.recv().await.unwrap()
                {
                    assert_eq!((id, received), (workspace_id, ticket));
                    let result = result.unwrap();
                    assert_eq!(result.daemon, "fixture");
                    assert_eq!(result.workspace.unwrap().workbench_revision, 42);
                    assert_eq!(result.session.unwrap().session_id, session_id);
                    break;
                }
            }
        } else {
            assert_eq!(request.payload, ClientMessage::InspectSetup { root_dir, executables });
            reply(&mut background, request.id, Err(ProtoError::InvalidRequest(
                "fixture unavailable".into(),
            ))).await;
            while !matches!(events.recv().await.unwrap(), UiEvent::SetupInspected {
                session: 17, result: Err(error),
            } if error.contains("fixture unavailable")) {}
        }
        tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
    }).await.expect("inspection delayed primary input");
}

#[tokio::test]
async fn held_activity_does_not_delay_input_or_publish_a_retired_visit() {
    use daedalus_proto::{ActivityCursor, ActivityPage, PaneId, PongInfo, WorkspaceId};
    use tokio::net::{TcpListener, TcpStream};

    async fn respond(peer: &mut TcpStream, request: Request, payload: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(payload),
            },
        )
        .await
        .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let auth = ClientMessage::Authenticate {
        token: "activity fixture".into(),
    };
    let bridge = DaemonBridge::start(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
            initial_dir: ".".into(),
            default_agent: AgentPreset::Shell,
            auto_spawn_daemon: false,
            auth_token: Some("activity fixture".into()),
        },
        Arc::new(ChannelSink { tx }),
    );

    tokio::time::timeout(Duration::from_secs(5), async {
        let (mut main, _) = listener.accept().await.unwrap();
        for (expected, payload) in [
            (auth.clone(), ResponsePayload::Ok),
            (ClientMessage::Ping, ResponsePayload::Pong(PongInfo {
                journal_supported: true,
                ..Default::default()
            })),
            (ClientMessage::Subscribe { pane_ids: None, project_setup_events: false }, ResponsePayload::Ok),
            (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(Vec::new())),
        ] {
            let request: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            respond(&mut main, request, payload).await;
        }
        while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
        let cursor = ActivityCursor { epoch: WorkspaceId::new(), seq: 42 };
        let first = WorkspaceId::new();
        assert!(bridge.send(UiCommand::ReadActivity { workspace_id: first, cursor: Some(cursor), token: 1 }));
        let (mut held, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            unexpected = read_frame::<_, Request>(&mut main) => {
                panic!("an activity read occupied the primary connection: {:?}", unexpected.unwrap());
            }
        };
        let request: Request = read_frame(&mut held).await.unwrap().unwrap();
        assert_eq!(request.payload, auth);
        respond(&mut held, request, ResponsePayload::Ok).await;
        let request: Request = read_frame(&mut held).await.unwrap().unwrap();
        assert_eq!(request.payload, ClientMessage::ReadActivity { workspace_id: first, cursor: Some(cursor) });

        let pane_id = PaneId::new();
        for data in [b"a".to_vec(), b"b".to_vec()] {
            assert!(bridge.send(UiCommand::SendInput { pane_id, data: data.clone() }));
            let input: Request = read_frame(&mut main).await.unwrap().unwrap();
            assert_eq!(input.payload, ClientMessage::SendInput { pane_id, data });
            respond(&mut main, input, ResponsePayload::Ok).await;
        }

        let next = WorkspaceId::new();
        assert!(bridge.send(UiCommand::ReadActivity { workspace_id: next, cursor: None, token: 2 }));
        let (mut current, _) = listener.accept().await.unwrap();
        assert!(read_frame::<_, Request>(&mut held).await.unwrap().is_none());
        let request: Request = read_frame(&mut current).await.unwrap().unwrap();
        assert_eq!(request.payload, auth);
        respond(&mut current, request, ResponsePayload::Ok).await;
        let request: Request = read_frame(&mut current).await.unwrap().unwrap();
        assert_eq!(request.payload, ClientMessage::ReadActivity { workspace_id: next, cursor: None });
        let page = ActivityPage { workspace_id: next, cursor, entries: Vec::new(), gap: false };
        respond(&mut current, request, ResponsePayload::Activity(page.clone())).await;
        loop {
            match events.recv().await.unwrap() {
                UiEvent::ActivityRead { token, page: actual } => {
                    assert_eq!(token, 2);
                    assert_eq!(actual, page);
                    break;
                }
                UiEvent::ActivityReadFailed(1) => panic!("retiring a visit should discard its result"),
                _ => {}
            }
        }
        tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
    }).await.expect("activity read delayed primary input");
}

#[tokio::test]
async fn held_runner_failure_details_leave_primary_input_available() {
    use daedalus_proto::actions_v2::{ActionReply, ActionRequest, EventCursor};
    use daedalus_proto::{PaneId, PongInfo};
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(peer: &mut TcpStream, id: u64, response: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(response),
            },
        )
        .await
        .unwrap();
    }

    for typed in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let token = "runner details fixture";
        let auth = ClientMessage::Authenticate {
            token: token.into(),
        };
        let bridge = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: false,
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: Some(token.into()),
            },
            Arc::new(ChannelSink { tx }),
        );

        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut primary, _) = listener.accept().await.unwrap();
            let action_v2_ids = if typed { vec!["terminal.failure_trace".into()] } else { Vec::new() };
            for (expected, response) in [
                (auth.clone(), ResponsePayload::Ok),
                (ClientMessage::Ping, ResponsePayload::Pong(PongInfo { action_v2_ids, ..Default::default() })),
                (ClientMessage::Subscribe { pane_ids: None, project_setup_events: false }, ResponsePayload::Ok),
                (ClientMessage::ListWorkspaces, ResponsePayload::Workspaces(Vec::new())),
            ] {
                let request: Request = read_frame(&mut primary).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                reply(&mut primary, request.id, response).await;
            }
            while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
            let pane_id = PaneId::new();
            let ticket = uuid::Uuid::new_v4();
            assert!(bridge.send(UiCommand::InspectFailureTrace { pane_id, ticket }));
            let (mut secondary, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                request = read_frame::<_, Request>(&mut primary) => {
                    panic!("failure detail occupied the primary connection: {:?}", request.unwrap());
                }
            };
            let request: Request = read_frame(&mut secondary).await.unwrap().unwrap();
            assert_eq!(request.payload, auth);
            reply(&mut secondary, request.id, ResponsePayload::Ok).await;
            let read: Request = read_frame(&mut secondary).await.unwrap().unwrap();
            if typed {
                let ClientMessage::ExecuteActionV2(call) = &read.payload else { panic!("expected typed failure trace"); };
                assert_eq!(call.request, ActionRequest::FailureTrace { pane_id });
            } else {
                assert_eq!(read.payload, ClientMessage::GetFailureTrace { pane_id });
            }

            let data = b"pwd\r".to_vec();
            assert!(bridge.send(UiCommand::SendInput { pane_id, data: data.clone() }));
            let input: Request = read_frame(&mut primary).await.unwrap().unwrap();
            assert_eq!(input.payload, ClientMessage::SendInput { pane_id, data });
            reply(&mut primary, input.id, ResponsePayload::Ok).await;
            let response = ResponsePayload::FailureTrace(None);
            let response = if typed {
                ResponsePayload::ActionV2(Box::new(ActionReply { result: response.into(), cursor: EventCursor { epoch: uuid::Uuid::nil(), sequence: 0 } }))
            } else {
                response
            };
            reply(&mut secondary, read.id, response).await;
            while !matches!(events.recv().await.unwrap(), UiEvent::RunnerFailureTrace {
                pane_id: source, ticket: original, result,
            } if source == pane_id && original == ticket && *result == Ok(None)) {}
            tokio::task::spawn_blocking(move || bridge.shutdown()).await.unwrap();
        }).await.expect("Runner failure details delayed terminal input");
    }
}

#[tokio::test]
async fn held_live_snapshot_recovery_does_not_delay_primary_input() {
    use daedalus_proto::actions_v2::{
        ActionReply, ActionRequest, ActionValue, EventCursor, TerminalUpdate,
    };
    use daedalus_proto::{GridSnapshot, PaneId, PongInfo};
    use tokio::net::{TcpListener, TcpStream};

    async fn reply(peer: &mut TcpStream, request: Request, payload: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id: request.id,
                result: Ok(payload),
            },
        )
        .await
        .unwrap();
    }

    for typed in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let secret = "live snapshot fixture";
        let auth = ClientMessage::Authenticate {
            token: secret.into(),
        };
        let bridge = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: false,
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: Some(secret.into()),
            },
            Arc::new(ChannelSink { tx }),
        );

        tokio::time::timeout(Duration::from_secs(6), async {
            let (mut primary, _) = listener.accept().await.unwrap();
            let action_v2_ids = if typed {
                vec!["terminal.updates".into()]
            } else {
                Vec::new()
            };
            for (expected, response) in [
                (auth.clone(), ResponsePayload::Ok),
                (
                    ClientMessage::Ping,
                    ResponsePayload::Pong(PongInfo {
                        action_v2_ids,
                        ..Default::default()
                    }),
                ),
                (
                    ClientMessage::Subscribe {
                        pane_ids: None,
                        project_setup_events: false,
                    },
                    ResponsePayload::Ok,
                ),
                (
                    ClientMessage::ListWorkspaces,
                    ResponsePayload::Workspaces(Vec::new()),
                ),
            ] {
                let request: Request = read_frame(&mut primary).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                reply(&mut primary, request, response).await;
            }
            while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}
            let pane_id = PaneId::new();
            let input_pane = PaneId::new();
            assert!(bridge.send(UiCommand::RecoverSnapshot { pane_id }));
            let (mut secondary, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                request = read_frame::<_, Request>(&mut primary) => {
                    panic!("live snapshot used the primary connection: {:?}", request.unwrap());
                }
            };
            let request: Request = read_frame(&mut secondary).await.unwrap().unwrap();
            assert_eq!(request.payload, auth);
            reply(&mut secondary, request, ResponsePayload::Ok).await;
            let read: Request = read_frame(&mut secondary).await.unwrap().unwrap();
            let owner = if typed {
                let ClientMessage::ExecuteActionV2(call) = &read.payload else {
                    panic!("expected typed terminal updates");
                };
                assert_eq!(
                    call.request,
                    ActionRequest::TerminalUpdates {
                        pane_id,
                        after: None
                    }
                );
                assert!(call.session_id.is_some());
                call.session_id
            } else {
                assert_eq!(read.payload, ClientMessage::GetSnapshot { pane_id });
                None
            };
            // Both requests supersede the held recovery and coalesce to one follow-up.
            for _ in 0..2 {
                assert!(bridge.send(UiCommand::RecoverSnapshot { pane_id }));
            }
            for data in [b"a".to_vec(), b"b".to_vec()] {
                assert!(bridge.send(UiCommand::SendInput {
                    pane_id: input_pane,
                    data: data.clone()
                }));
                let input: Request = read_frame(&mut primary).await.unwrap().unwrap();
                assert_eq!(
                    input.payload,
                    ClientMessage::SendInput {
                        pane_id: input_pane,
                        data
                    }
                );
                reply(&mut primary, input, ResponsePayload::Ok).await;
            }
            let snapshot = GridSnapshot {
                pane_id,
                seq: 10,
                cols: 80,
                rows: 24,
                cursor: Default::default(),
                rows_data: Vec::new(),
                scrollback_len: 0,
                history_generation: 0,
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
            };
            let response = |snapshot| {
                if typed {
                    ResponsePayload::ActionV2(Box::new(ActionReply {
                        result: ActionValue::Terminal(TerminalUpdate {
                            snapshot: Some(snapshot),
                            deltas: Vec::new(),
                            resize_owner: owner,
                        }),
                        cursor: EventCursor {
                            epoch: uuid::Uuid::nil(),
                            sequence: 0,
                        },
                    }))
                } else {
                    ResponsePayload::Snapshot(snapshot)
                }
            };
            let superseded = GridSnapshot {
                seq: 9,
                ..snapshot.clone()
            };
            let payload = read.payload.clone();
            reply(&mut secondary, read, response(superseded)).await;
            let (mut latest, _) = listener.accept().await.unwrap();
            let request: Request = read_frame(&mut latest).await.unwrap().unwrap();
            assert_eq!(request.payload, auth);
            reply(&mut latest, request, ResponsePayload::Ok).await;
            let next: Request = read_frame(&mut latest).await.unwrap().unwrap();
            assert_eq!(next.payload, payload);
            reply(&mut latest, next, response(snapshot.clone())).await;
            loop {
                if let UiEvent::RecoveredSnapshot {
                    pane_id: target,
                    snapshot: Some(actual),
                } = events.recv().await.unwrap()
                {
                    assert_eq!(target, pane_id);
                    assert_eq!(actual, snapshot);
                    break;
                }
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(40), listener.accept())
                    .await
                    .is_err()
            );
            tokio::task::spawn_blocking(move || bridge.shutdown())
                .await
                .unwrap();
        })
        .await
        .expect("a held live snapshot blocked primary input");
    }
}

#[tokio::test]
async fn stop_and_start_use_typed_actions_or_ask_to_upgrade_the_daemon() {
    use daedalus_proto::actions_v2::{
        ActionReply, ActionRequest, ActionValue, EventCursor, ProvisionedWorkspace,
    };
    use tokio::net::{TcpListener, TcpStream};
    use uuid::Uuid;

    async fn respond(peer: &mut TcpStream, id: u64, payload: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(payload),
            },
        )
        .await
        .unwrap();
    }
    async fn reply(peer: &mut TcpStream, id: u64, result: ActionValue) {
        let cursor = EventCursor {
            epoch: Uuid::new_v4(),
            sequence: 1,
        };
        respond(
            peer,
            id,
            ResponsePayload::ActionV2(Box::new(ActionReply { result, cursor })),
        )
        .await;
    }

    let workspace_id = daedalus_proto::WorkspaceId::new();
    for typed in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let bridge = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: false,
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: Some("fixture-token".into()),
            },
            Arc::new(ChannelSink { tx }),
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            let (mut session, _) = listener.accept().await.unwrap();
            let action_v2_ids = if typed {
                vec!["workspace.stop".into(), "workspace.start".into()]
            } else {
                Vec::new()
            };
            for (expected, response) in [
                (
                    ClientMessage::Authenticate {
                        token: "fixture-token".into(),
                    },
                    ResponsePayload::Ok,
                ),
                (
                    ClientMessage::Ping,
                    ResponsePayload::Pong(daedalus_proto::PongInfo {
                        version: "test".into(),
                        action_v2_ids,
                        ..Default::default()
                    }),
                ),
                (
                    ClientMessage::Subscribe {
                        pane_ids: None,
                        project_setup_events: false,
                    },
                    ResponsePayload::Ok,
                ),
                (
                    ClientMessage::ListWorkspaces,
                    ResponsePayload::Workspaces(vec![]),
                ),
            ] {
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                respond(&mut session, request.id, response).await;
            }
            while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}

            if typed {
                // A refused stop is reported to the confirmation dialog that asked.
                assert!(bridge.send(UiCommand::StopWorkspace {
                    workspace_id,
                    session: 6,
                }));
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                assert!(matches!(request.payload, ClientMessage::ExecuteActionV2(_)));
                write_frame(
                    &mut session,
                    &ServerMessage::Response {
                        id: request.id,
                        result: Err(daedalus_proto::ProtoError::Internal(
                            "compose stop failed".into(),
                        )),
                    },
                )
                .await
                .unwrap();
            }
            assert!(bridge.send(UiCommand::StopWorkspace {
                workspace_id,
                session: 7,
            }));
            assert!(bridge.send(UiCommand::StartWorkspace {
                workspace_id,
                default_agent: AgentPreset::Shell,
            }));
            if typed {
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(call) = request.payload else {
                    panic!("expected the typed stop action")
                };
                assert_eq!(call.request, ActionRequest::StopWorkspace { workspace_id });
                assert!(call.request_id.is_some(), "a write carries a request id");
                reply(&mut session, request.id, ResponsePayload::Ok.into()).await;

                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(call) = request.payload else {
                    panic!("expected the typed start action")
                };
                let ActionRequest::StartWorkspace {
                    workspace_id: started,
                    options,
                } = call.request
                else {
                    panic!("expected workspace.start, got {:?}", call.request)
                };
                assert_eq!(started, workspace_id);
                assert!(
                    options.launch_project_commands,
                    "Start launches saved setups"
                );
                reply(
                    &mut session,
                    request.id,
                    ActionValue::Provisioned(ProvisionedWorkspace {
                        workspace_id,
                        outcomes: Vec::new(),
                    }),
                )
                .await;
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                assert_eq!(request.payload, ClientMessage::ListWorkspaces);
                let mut workspace: daedalus_proto::WorkspaceInfo =
                    serde_json::from_value(serde_json::json!({
                        "id": workspace_id, "name": "hotel", "root_dir": "/src/hotel",
                        "slot_index": 0, "injected_env": {}, "panes": []
                    }))
                    .unwrap();
                workspace.default_panes_pending = Some(false);
                respond(
                    &mut session,
                    request.id,
                    ResponsePayload::Workspaces(vec![workspace]),
                )
                .await;
            }
            // The next frame belongs to this later command, so an older daemon was never
            // sent either action.
            assert!(bridge.send(UiCommand::ReconcileWorkspaceMembership));
            let request: Request = read_frame(&mut session).await.unwrap().unwrap();
            assert_eq!(request.payload, ClientMessage::ListWorkspaces);
            respond(
                &mut session,
                request.id,
                ResponsePayload::Workspaces(vec![]),
            )
            .await;
            let mut toasts = Vec::new();
            let mut ensured = Vec::new();
            let mut stop_failures = Vec::new();
            loop {
                match events.recv().await.unwrap() {
                    UiEvent::Toast { message, is_error } => toasts.push((message, is_error)),
                    UiEvent::WorkspaceStopFailed {
                        workspace_id: id,
                        session,
                        message,
                    } => stop_failures.push((id, session, message)),
                    UiEvent::WorkspacePanesEnsured {
                        workspace_id: id,
                        complete,
                    } => ensured.push((id, complete)),
                    UiEvent::WorkspaceMembershipLoaded(_) => break,
                    _ => {}
                }
            }
            if typed {
                assert!(toasts.is_empty(), "{toasts:?}");
                assert_eq!(stop_failures.len(), 1, "{stop_failures:?}");
                assert_eq!(stop_failures[0].0, workspace_id);
                assert_eq!(stop_failures[0].1, 6);
                assert!(
                    stop_failures[0].2.contains("compose stop failed"),
                    "{stop_failures:?}"
                );
                assert_eq!(ensured, [(workspace_id, true)]);
            } else {
                assert_eq!(
                    stop_failures,
                    [(
                        workspace_id,
                        7,
                        "Upgrade the daemon to stop workspaces.".to_string()
                    )]
                );
                assert_eq!(
                    toasts,
                    [("Upgrade the daemon to start workspaces.".to_string(), true)]
                );
                assert_eq!(ensured, [(workspace_id, false)]);
            }
            tokio::task::spawn_blocking(move || bridge.shutdown())
                .await
                .unwrap();
            drop(session);
        })
        .await
        .expect("stop and start bridge test stalled");
    }
}

#[tokio::test]
async fn project_order_uses_the_typed_action_or_asks_to_upgrade_the_daemon() {
    use daedalus_proto::actions_v2::{ActionReply, ActionRequest, EventCursor};
    use tokio::net::{TcpListener, TcpStream};
    use uuid::Uuid;

    async fn respond(peer: &mut TcpStream, id: u64, payload: ResponsePayload) {
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(payload),
            },
        )
        .await
        .unwrap();
    }

    for typed in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, mut events) = mpsc::unbounded_channel();
        let bridge = DaemonBridge::start(
            BridgeConfig {
                bootstrap_explicit_dir: false,
                socket_path: format!("tcp://{}", listener.local_addr().unwrap()).into(),
                initial_dir: ".".into(),
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
                auth_token: Some("fixture-token".into()),
            },
            Arc::new(ChannelSink { tx }),
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            let (mut session, _) = listener.accept().await.unwrap();
            let action_v2_ids = if typed {
                vec!["workspace.set_project_order".into()]
            } else {
                Vec::new()
            };
            for (expected, response) in [
                (
                    ClientMessage::Authenticate {
                        token: "fixture-token".into(),
                    },
                    ResponsePayload::Ok,
                ),
                (
                    ClientMessage::Ping,
                    ResponsePayload::Pong(daedalus_proto::PongInfo {
                        version: "test".into(),
                        action_v2_ids,
                        ..Default::default()
                    }),
                ),
                (
                    ClientMessage::Subscribe {
                        pane_ids: None,
                        project_setup_events: false,
                    },
                    ResponsePayload::Ok,
                ),
                (
                    ClientMessage::ListWorkspaces,
                    ResponsePayload::Workspaces(vec![]),
                ),
            ] {
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
                respond(&mut session, request.id, response).await;
            }
            while !matches!(events.recv().await.unwrap(), UiEvent::Connected) {}

            let repositories = vec!["/src/second".into(), "/src/first".into()];
            assert!(bridge.send(UiCommand::SetProjectOrder {
                repositories: repositories.clone(),
            }));
            if typed {
                let request: Request = read_frame(&mut session).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(call) = request.payload else {
                    panic!("expected the typed project order action")
                };
                assert_eq!(
                    call.request,
                    ActionRequest::SetProjectOrder {
                        repositories: repositories.clone(),
                    }
                );
                assert!(call.request_id.is_some(), "a write carries a request id");
                respond(
                    &mut session,
                    request.id,
                    ResponsePayload::ActionV2(Box::new(ActionReply {
                        result: ResponsePayload::Ok.into(),
                        cursor: EventCursor {
                            epoch: Uuid::new_v4(),
                            sequence: 1,
                        },
                    })),
                )
                .await;
            }
            // The next frame on the session belongs to this later command, so an older
            // daemon was never sent the project order.
            assert!(bridge.send(UiCommand::ReconcileWorkspaceMembership));
            let request: Request = read_frame(&mut session).await.unwrap().unwrap();
            assert_eq!(request.payload, ClientMessage::ListWorkspaces);
            respond(
                &mut session,
                request.id,
                ResponsePayload::Workspaces(vec![]),
            )
            .await;
            let mut toasts = Vec::new();
            loop {
                match events.recv().await.unwrap() {
                    UiEvent::Toast { message, is_error } => toasts.push((message, is_error)),
                    UiEvent::WorkspaceMembershipLoaded(_) => break,
                    _ => {}
                }
            }
            if typed {
                assert!(toasts.is_empty(), "{toasts:?}");
            } else {
                assert_eq!(
                    toasts,
                    [("Upgrade the daemon to reorder projects.".to_string(), true)]
                );
            }
            tokio::task::spawn_blocking(move || bridge.shutdown())
                .await
                .unwrap();
            drop(session);
        })
        .await
        .expect("project order bridge test stalled");
    }
}
