mod agent_board;
pub use agent_board::AgentBoardCheck;
mod automation;
mod background_rpc;
mod image_requests;
mod inspection;
mod lane_failure;
mod lanes;
mod launch;
mod local_client;
mod messages;
#[cfg(test)]
mod negotiation_tests;
#[cfg(test)]
mod preset_launch_tests;
mod recent_projects;
mod recovery;
mod repo_status_lane;
#[cfg(test)]
mod repo_status_lane_tests;
mod rpc;
mod rpc_error;
mod session_init;
mod setup;
mod task_join;
mod tasks;
pub(crate) mod terminal;
mod terminal_reads;
mod typed_actions;
mod widget_lane;
mod workspace;

pub use messages::{
    AnchoredScrollback, AssignmentLaunch, DiagnosticReport, FileReply, PaneSelection,
    SettingsPresetLaunch, TaskSelection, TerminalResizeOutcome, UiCommand, UiEvent, WorktreeReview,
};

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use daedalus_proto::{ClientMessage, PaneId, ProtoError, ResponsePayload, WorkspaceId};
use launch::{
    connect_endpoint, daemon_startup_error, should_auto_spawn_daemon, spawn_daemon_detached,
};
use rpc::{RpcConnection, RpcError};
use rpc_error::split_rpc_error;
use session_init::initialize_session;
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};
use workspace::{
    create_and_populate_workspace, create_worktree_and_populate_workspace, ensure_workspace_panes,
    replace_agent,
};

use crate::agent_preset::AgentPreset;
use crate::ui_commands::AgentReplacement;

const DEFAULT_PANE_COLS: u16 = 120;
const DEFAULT_PANE_ROWS: u16 = 36;
const INITIAL_BACKOFF: Duration = Duration::from_millis(50);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// Abstract event sink delivered to the UI thread (implemented by `EventLoopProxy<UiEvent>`
/// in the GUI binary and by an async channel in headless integration tests).
pub trait UiEventSink: Send + Sync + 'static {
    fn emit(&self, event: UiEvent);

    /// A desktop transport gets its own reply address, even on reconnect.
    fn connection_sink(&self) -> Option<Arc<dyn UiEventSink>> {
        None
    }

    /// Publish the exact queue before hydration. Desktop callbacks must never
    /// follow the bridge's watch receiver into a replacement connection.
    fn bind_commands(&self, _queue: mpsc::UnboundedSender<UiCommand>) {}

    fn active_workspace_hint(&self) -> Option<WorkspaceId> {
        None
    }

    fn default_agent_hint(&self) -> Option<AgentPreset> {
        None
    }
}

/// Configuration for `DaemonBridge`.
#[derive(Clone)]
pub struct BridgeConfig {
    pub socket_path: PathBuf,
    pub auth_token: Option<String>,
    pub initial_dir: PathBuf,
    pub bootstrap_explicit_dir: bool,
    pub default_agent: AgentPreset,
    pub auto_spawn_daemon: bool,
}

impl std::fmt::Debug for BridgeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeConfig")
            .field("socket_path", &self.socket_path)
            .field("initial_dir", &self.initial_dir)
            .field("bootstrap_explicit_dir", &self.bootstrap_explicit_dir)
            .field("default_agent", &self.default_agent)
            .field("auto_spawn_daemon", &self.auto_spawn_daemon)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

pub use crate::workbench_operation::{PresetLaunchResult, WorkbenchOperation};

/// Background async bridge between the UI thread and `daedalusd`.
pub struct DaemonBridge {
    session: watch::Receiver<Option<mpsc::UnboundedSender<UiCommand>>>,
    sink: Arc<dyn UiEventSink>,
    shutdown_tx: watch::Sender<()>,
    thread_handle: Option<JoinHandle<()>>,
}

impl DaemonBridge {
    /// Spawns a dedicated 2-worker Tokio runtime thread and begins connecting to `daedalusd`.
    pub fn start(config: BridgeConfig, sink: Arc<dyn UiEventSink>) -> Self {
        let (session_tx, session) = watch::channel(None);
        let thread_sink = Arc::clone(&sink);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(());
        let thread_handle = std::thread::Builder::new()
            .name("daedalus-bridge".to_string())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to build Tokio runtime for DaemonBridge");
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx.changed() => {}
                        _ = run_bridge(config, thread_sink, session_tx) => {}
                    }
                });
            })
            .expect("failed to spawn DaemonBridge thread");

        Self {
            session,
            sink,
            shutdown_tx,
            thread_handle: Some(thread_handle),
        }
    }

    /// Submits a command only to the current session. Returns whether it was accepted.
    pub fn send(&self, cmd: UiCommand) -> bool {
        if matches!(cmd, UiCommand::Shutdown) {
            return self.shutdown_tx.send(()).is_ok();
        }
        let accepted = self
            .session
            .borrow()
            .as_ref()
            .is_some_and(|tx| tx.send(cmd).is_ok());
        if accepted {
            return true;
        }
        self.sink.emit(UiEvent::Toast {
            message: "Daemon unavailable. Try again after reconnecting.".into(),
            is_error: true,
        });
        false
    }

    /// Requests a clean shutdown and waits for the background runtime thread to exit.
    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for DaemonBridge {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(());
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }
}

async fn run_bridge(
    config: BridgeConfig,
    sink: Arc<dyn UiEventSink>,
    session: watch::Sender<Option<mpsc::UnboundedSender<UiCommand>>>,
) {
    let mut bootstrapped = false;
    let session_id = uuid::Uuid::new_v4();
    let resize_claims = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut reconnect = Reconnect::new();

    loop {
        match connect_endpoint(&config.socket_path).await {
            Ok((stream, tunnel)) => {
                reconnect.on_connected();
                let sink = sink.connection_sink().unwrap_or_else(|| Arc::clone(&sink));
                let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
                conn.session_id = session_id;
                conn.resize_claims = Arc::clone(&resize_claims);
                run_connected(conn, tunnel, &config, &sink, &session, &mut bootstrapped).await;
            }
            Err(err) => {
                debug!(
                    socket = %config.socket_path.display(),
                    error = %err,
                    "unable to connect to daedalusd"
                );
                reconnect.on_failure(&config, &sink).await;
            }
        }
    }
}

/// Reconnect state carried between connection attempts.
struct Reconnect {
    backoff: Duration,
    spawn_attempted: bool,
    starting_daemon: Option<std::process::Child>,
}

impl Reconnect {
    fn new() -> Self {
        Self {
            backoff: INITIAL_BACKOFF,
            spawn_attempted: false,
            starting_daemon: None,
        }
    }

    fn on_connected(&mut self) {
        self.backoff = INITIAL_BACKOFF;
        self.spawn_attempted = false;
        self.starting_daemon = None;
    }

    /// Reports a daemon that died while starting, auto-spawns one when allowed, then backs off.
    async fn on_failure(&mut self, config: &BridgeConfig, sink: &Arc<dyn UiEventSink>) {
        if let Some(message) = daemon_startup_error(&mut self.starting_daemon) {
            warn!("{message}");
            sink.emit(UiEvent::Toast {
                message,
                is_error: true,
            });
        }
        if should_auto_spawn_daemon(
            config.auto_spawn_daemon,
            self.spawn_attempted,
            &config.socket_path,
        ) {
            self.spawn_attempted = true;
            match spawn_daemon_detached(&config.socket_path, config.auth_token.as_deref()) {
                Ok((bin, child)) => {
                    self.starting_daemon = Some(child);
                    info!(
                        binary = %bin.display(),
                        socket = %config.socket_path.display(),
                        "auto-spawned daedalusd"
                    );
                }
                Err(spawn_err) => {
                    warn!(error = %spawn_err, "failed to auto-spawn daedalusd");
                    sink.emit(UiEvent::Toast {
                        message: format!("Failed to launch daedalusd: {spawn_err}"),
                        is_error: true,
                    });
                }
            }
        }

        tokio::time::sleep(self.backoff).await;
        self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
    }
}

/// Runs one connected session, from initialization until the connection is lost.
async fn run_connected(
    mut conn: RpcConnection,
    tunnel: Option<daedalus_proto::remote::SshTunnel>,
    config: &BridgeConfig,
    sink: &Arc<dyn UiEventSink>,
    session: &watch::Sender<Option<mpsc::UnboundedSender<UiCommand>>>,
    bootstrapped: &mut bool,
) {
    // A queue belongs to exactly one connection. Dropping the connection
    // also invalidates commands accepted just before its loss.
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let initialized =
        initialize_session(&mut conn, config, sink, bootstrapped, session, cmd_tx).await;
    match initialized {
        Ok(deferred) => {
            let endpoint = tunnel
                .as_ref()
                .map_or(config.socket_path.as_path(), |tunnel| {
                    tunnel.local_endpoint()
                });
            session_loop(
                &mut conn,
                sink,
                &mut cmd_rx,
                endpoint,
                config.auth_token.as_deref(),
                deferred,
            )
            .await;
        }
        Err(error) => {
            if let RpcError::Proto(err) = &error {
                warn!(error = %err, "session initialization RPC failed");
            }
            if let Some(toast) = init_failure_toast(&error) {
                sink.emit(toast);
            }
        }
    }
    session.send_replace(None);
    if cmd_rx.try_recv().is_ok() {
        sink.emit(UiEvent::UnsentCommands);
    }
    sink.emit(UiEvent::Disconnected);
    conn.close().await;
    tokio::time::sleep(RECONNECT_DELAY).await;
}

/// The toast for a session that failed to initialize. A plain disconnect needs none.
fn init_failure_toast(error: &RpcError) -> Option<UiEvent> {
    let message = match error {
        RpcError::Disconnected => return None,
        RpcError::TimedOut => "Daemon setup timed out. Reconnecting.".into(),
        RpcError::Proto(err) => format!("Daemon error: {err}"),
    };
    Some(UiEvent::Toast {
        message,
        is_error: true,
    })
}

async fn reconcile_membership(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
) -> Result<(), RpcError> {
    if let ResponsePayload::Workspaces(workspaces) =
        conn.call(ClientMessage::ListWorkspaces).await?
    {
        conn.resize_claims
            .lock()
            .expect("resize claims lock")
            .retain(|pane_id, _| {
                workspaces
                    .iter()
                    .any(|workspace| workspace.panes.iter().any(|pane| pane.id == *pane_id))
            });
        sink.emit(UiEvent::WorkspaceMembershipLoaded(workspaces));
    }
    Ok(())
}

/// Processes commands for a single connection until it closes.
async fn session_loop(
    conn: &mut RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    cmd_rx: &mut mpsc::UnboundedReceiver<UiCommand>,
    endpoint: &std::path::Path,
    auth_token: Option<&str>,
    deferred: Vec<PaneId>,
) {
    // Relay approvals and deferred snapshots here so retiring the session
    // drops queued events even if a worker is still being cancelled.
    let (worker_events, mut worker_event_rx) = mpsc::channel(8);
    let membership = conn.membership_notifications();
    let mut lanes = lanes::Lanes::start(conn, sink, endpoint, auth_token, worker_events, deferred);
    loop {
        lanes.start_queued(conn);
        tokio::select! {
            biased;
            _ = conn.disconnected() => {
                return;
            }
            Some(event) = worker_event_rx.recv() => sink.emit(event),
            _ = lanes.drain_completed(), if lanes.has_jobs() => {}
            _ = membership.notified() => {
                if let Err(error) = reconcile_membership(conn, sink).await {
                    debug!("membership reconciliation interrupted: {error:?}");
                    return;
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    return;
                };
                if matches!(cmd, UiCommand::Shutdown) {
                    return;
                }
                let Some(cmd) = lanes.try_route(conn, cmd) else {
                    continue;
                };
                let close_id = match &cmd {
                    UiCommand::CloseWorkspaceGroup { preview } => Some(preview.primary),
                    UiCommand::CloseWorkspace { id, .. } => Some(*id),
                    _ => None,
                };
                match handle_command(conn, sink, cmd).await {
                    Ok(()) => {}
                    Err(failure @ (RpcError::Disconnected | RpcError::TimedOut)) => {
                        let message = if matches!(failure, RpcError::TimedOut) {
                            "Daemon response timed out. Command outcome is unknown."
                        } else {
                            "Connection lost before the daemon confirmed the command."
                        };
                        sink.emit(UiEvent::Toast {
                            message: message.into(),
                            is_error: true,
                        });
                        return;
                    }
                    Err(RpcError::Proto(err)) => {
                        warn!(error = %err, "daemon RPC returned error");
                        sink.emit(UiEvent::Toast {
                            message: format!("Daemon error: {err}"),
                            is_error: true,
                        });
                    }
                }
                if let Some(id) = close_id {
                    sink.emit(UiEvent::WorkspaceCloseFinished(id));
                }
            }
        }
    }
}

async fn handle_command(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    cmd: UiCommand,
) -> Result<(), RpcError> {
    match cmd {
        UiCommand::InspectSetup { .. }
        | UiCommand::InspectDiagnostics { .. }
        | UiCommand::ReadActivity { .. }
        | UiCommand::ReviewMachineCommit { .. }
        | UiCommand::ConfirmMachineCommit { .. }
        | UiCommand::CancelMachineCommit { .. }
        | UiCommand::ReadFiles { .. }
        | UiCommand::ReadWorkspaceActivity { .. }
        | UiCommand::InspectFailureTrace { .. } => {
            unreachable!("inspections use the background lane")
        }
        UiCommand::ApplySetup {
            workspace_id,
            assignments,
            launch,
            expected,
            navigation,
        } => {
            setup::apply(
                conn,
                sink,
                workspace_id,
                assignments,
                launch,
                expected,
                navigation,
            )
            .await?;
        }
        UiCommand::LaunchSettingsPresets(request) => {
            setup::launch_settings_presets(conn, sink, request).await?;
        }
        UiCommand::LaunchStoredSetup {
            workspace_id,
            navigation,
        } => {
            setup::launch_stored(conn, sink, workspace_id, navigation).await?;
        }
        UiCommand::InstallSetupTool { workspace_id, argv } => {
            setup::install(conn, sink, workspace_id, argv).await?;
        }
        UiCommand::RefreshRecentProjects { .. } => {
            unreachable!("recents are handled by the session loop")
        }
        UiCommand::SaveProjectSetup {
            workspace_id,
            assignments,
            request_id,
        } => {
            setup::save_project_setup(conn, sink, workspace_id, assignments, request_id).await?;
        }
        UiCommand::SaveWorkspaceSettings {
            workspace_id,
            assignments,
            expected,
            request_id,
        } => {
            setup::save_workspace_settings(
                conn,
                sink,
                workspace_id,
                assignments,
                expected,
                request_id,
            )
            .await?;
        }
        UiCommand::ReadActionEvents { .. } => {
            unreachable!("activity events use the separate session lane")
        }
        UiCommand::Workbench {
            workspace_id,
            operation,
            request,
        } => workbench_command(conn, sink, workspace_id, operation, request).await?,
        UiCommand::ClearAllPublishedStatuses {
            workspace_id,
            token,
        } => clear_all_statuses(conn, sink, workspace_id, token).await?,
        UiCommand::AgentBoard { .. }
        | UiCommand::AgentPlan { .. }
        | UiCommand::AgentTeam { .. }
        | UiCommand::PreviewCloseGroup { .. }
        | UiCommand::CloseWorkspaceTeam { .. }
        | UiCommand::AgentTerminalTail { .. } => {}
        UiCommand::ReconcileWorkspaceMembership => reconcile_membership(conn, sink).await?,
        UiCommand::CreateWorkspaceOnly {
            session,
            name,
            root_dir,
        } => create_workspace_only(conn, sink, session, name, root_dir).await?,
        UiCommand::CreateManualWorkspace {
            session,
            name,
            root_dir,
        } => {
            workspace::create_manual_workspace(conn, sink, session, name, root_dir).await?;
        }
        UiCommand::CreateWorkspace {
            name,
            root_dir,
            agent_preset,
        } => {
            create_and_populate_workspace(
                conn,
                sink,
                name,
                root_dir,
                agent_preset,
                DEFAULT_PANE_COLS,
                DEFAULT_PANE_ROWS,
            )
            .await?;
        }
        UiCommand::PreviewWorktree { .. } | UiCommand::DiscoverWorktrees { .. } => {
            unreachable!("worktree discovery uses a separate session lane")
        }
        UiCommand::CreateWorktreeWorkspace {
            preview,
            session,
            repo_dir,
            branch,
            intent,
            default_agent,
        } => {
            create_worktree_and_populate_workspace(
                conn,
                sink,
                session,
                preview,
                repo_dir,
                branch,
                intent,
                default_agent,
            )
            .await?;
        }
        UiCommand::ClosePane(pane_id) => {
            terminal::close(conn, pane_id).await?;
            sink.emit(UiEvent::PaneClosed { pane_id });
        }
        UiCommand::ClosePaneFromDialog { pane_id, session } => {
            match terminal::close(conn, pane_id).await {
                Ok(()) => sink.emit(UiEvent::PaneClosed { pane_id }),
                Err(RpcError::Proto(error)) => sink.emit(UiEvent::TerminalCloseFailed {
                    pane_id,
                    session,
                    message: error.to_string(),
                }),
                Err(error) => return Err(error),
            }
        }
        UiCommand::SetProjectOrder { repositories } => {
            workspace::set_project_order(conn, sink, repositories).await?;
        }
        UiCommand::CloseWorkspaceGroup { preview } => {
            let warning = match conn
                .call(ClientMessage::CloseWorkspaceGroup { preview })
                .await?
            {
                ResponsePayload::Ok => None,
                ResponsePayload::CloseGroupWarning(message) => Some(message),
                _ => {
                    return Err(RpcError::Proto(ProtoError::InvalidRequest(
                        "Unexpected group close reply.".into(),
                    )));
                }
            };
            // The close has committed. A failed read must never reach the
            // session's unknown-command-outcome path and mask a stop warning.
            let message = match reconcile_membership(conn, sink).await {
                Ok(()) => warning,
                Err(error) => {
                    warn!("workspace refresh after group close failed: {error:?}");
                    // Transport failures already trigger reconnect. Retry a
                    // rejected read through the normal membership lane too.
                    if matches!(error, RpcError::Proto(_)) {
                        conn.membership_notifications().notify_one();
                    }
                    let outcome = warning.unwrap_or_else(|| "Workspace group closed.".into());
                    Some(format!(
                        "{outcome} The workspace list could not be refreshed."
                    ))
                }
            };
            if let Some(message) = message {
                sink.emit(UiEvent::Toast {
                    message,
                    is_error: true,
                });
            }
        }
        UiCommand::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
            reviewed_team_worktrees,
        } => {
            workspace::close_workspace(
                conn,
                sink,
                id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
                reviewed_team_worktrees,
            )
            .await?;
        }
        UiCommand::StopWorkspace {
            workspace_id,
            session,
        } => {
            workspace::stop_workspace(conn, sink, workspace_id, session).await?;
        }
        UiCommand::PasteImage(upload) => {
            use base64::prelude::*;
            let session = upload.session;
            let pane_id = upload.pane;
            use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
            let result = if conn.session_id != session || !conn.supports("terminal.paste_image") {
                Err("Connection changed. Choose the PNG again.".into())
            } else {
                split_rpc_error(
                    conn.action(ActionRequest::TerminalPasteImage {
                        workspace_id: upload.workspace,
                        pane_id,
                        png: BASE64_STANDARD.encode(&upload.png),
                    })
                    .await,
                )?
                .and_then(|value| match value {
                    ActionValue::Rpc(reply) if *reply == ResponsePayload::Ok => Ok(()),
                    _ => Err("Unexpected image paste response.".into()),
                })
            };
            sink.emit(UiEvent::ImagePasted {
                session,
                pane_id,
                result,
            });
        }
        UiCommand::TerminalTasks {
            request,
            navigation,
            select,
        } => tasks::execute(conn, sink, *request, navigation, select).await?,
        UiCommand::InboxRead {
            connection,
            ticket,
            credential,
            request,
        } => {
            use crate::state::inbox::ReadError;
            use daedalus_proto::rpc::InboxRead;
            if conn.inbox_connection != Some(connection) {
                return Ok(());
            }
            let Some(key) = credential.upgrade() else {
                return Ok(());
            };
            let credential = (*key).clone();
            drop(key);
            let workspace_id = match request {
                InboxRead::List { workspace_id } | InboxRead::Mark { workspace_id, .. } => {
                    workspace_id
                }
            };
            let result = match conn
                .call(ClientMessage::InboxRead {
                    credential,
                    request,
                })
                .await
            {
                Ok(ResponsePayload::InboxReads(reads)) => Ok(reads),
                Err(RpcError::Proto(ProtoError::Unauthorized(_))) => Err(ReadError::Rejected),
                Err(RpcError::Proto(
                    ProtoError::InvalidRequest(_) | ProtoError::WorkspaceNotFound(_),
                )) => Err(ReadError::Expired),
                Err(RpcError::Proto(_)) | Ok(_) => Err(ReadError::Unavailable),
                Err(error) => return Err(error),
            };
            sink.emit(UiEvent::InboxReads {
                workspace_id,
                ticket,
                result,
            });
        }
        UiCommand::Automation {
            request,
            session,
            connection,
        } => automation::execute(conn, sink, *request, session, connection).await?,
        UiCommand::Recovery {
            request,
            session,
            navigation,
        } => recovery::execute(conn, sink, *request, session, navigation).await?,
        UiCommand::StartWorkspace {
            workspace_id,
            default_agent,
        } => {
            workspace::start_workspace(conn, sink, workspace_id, default_agent).await?;
        }
        UiCommand::LaunchAssignment {
            workspace_id,
            assignment,
            launch,
            cols,
            rows,
            navigation,
            ticket,
        } => {
            setup::launch_assignment(
                conn,
                sink,
                workspace_id,
                assignment,
                launch,
                (cols, rows),
                navigation,
                ticket,
            )
            .await?;
        }
        UiCommand::AddAgent {
            workspace_id,
            preset,
            cols,
            rows,
            navigation,
        } => {
            workspace::add_agent(conn, sink, workspace_id, preset, cols, rows, navigation).await?;
        }
        UiCommand::ReplaceAgentPreset {
            workspace_id,
            old_pane_id,
            preset,
            cols,
            rows,
            navigation,
        } => {
            replace_agent(
                conn,
                sink,
                workspace_id,
                old_pane_id,
                AgentReplacement::Preset(preset),
                (cols, rows),
                navigation,
            )
            .await?;
        }
        UiCommand::ReplaceSavedAgent {
            workspace_id,
            old_pane_id,
            assignment,
            cols,
            rows,
            navigation,
        } => {
            replace_agent(
                conn,
                sink,
                workspace_id,
                old_pane_id,
                AgentReplacement::Saved(assignment),
                (cols, rows),
                navigation,
            )
            .await?;
        }
        UiCommand::CustomTerminalLaunch {
            workspace_id,
            old_pane_id,
            role,
            options,
            ticket,
            cols,
            rows,
            navigation,
        } => {
            let request =
                custom_terminal_request(workspace_id, old_pane_id, role, options, (cols, rows));
            workspace::launch_custom_terminal(conn, sink, request, old_pane_id, navigation, ticket)
                .await?;
        }
        UiCommand::PreviewImage { .. } => {}
        UiCommand::RunWorkspaceAction {
            workspace_id,
            action_id,
        } => {
            conn.call(ClientMessage::RunWorkspaceAction {
                workspace_id,
                action_id,
            })
            .await?;
        }
        UiCommand::SendTerminalText { pane_id, text } => {
            terminal::send_text(conn, pane_id, text).await?;
        }
        UiCommand::SendInput { pane_id, data } => {
            let _ = conn
                .call(ClientMessage::SendInput { pane_id, data })
                .await?;
        }
        UiCommand::Paste { pane_id, data } => {
            terminal::paste(conn, pane_id, data).await?;
        }
        UiCommand::SetPinned {
            workspace_id,
            pane_id,
            pinned,
        } => {
            if conn.supports("terminal.set_pinned") {
                conn.action(
                    daedalus_proto::actions_v2::ActionRequest::TerminalSetPinned {
                        workspace_id,
                        pane_id,
                        pinned,
                    },
                )
                .await?;
            }
        }
        UiCommand::ClaimTerminalSize(pane_id) => terminal::claim_resize(conn, pane_id).await?,
        UiCommand::ResizePane {
            pane_id,
            cols,
            rows,
            ticket,
        } => {
            let outcome =
                resize_outcome(terminal::resize(conn, pane_id, cols.max(1), rows.max(1)).await)?;
            sink.emit(UiEvent::TerminalResizeFinished {
                pane_id,
                ticket,
                outcome,
            });
        }
        UiCommand::RequestSnapshot { pane_id } => {
            terminal::snapshot(conn, sink, pane_id).await?;
        }
        UiCommand::RequestScrollback { .. }
        | UiCommand::RequestScrollbackAt { .. }
        | UiCommand::SearchPane { .. }
        | UiCommand::RetryDeferredSnapshot { .. }
        | UiCommand::RecoverSnapshot { .. } => {
            unreachable!("terminal reads use the read lane");
        }
        UiCommand::EnsureWorkspacePanes {
            workspace_id,
            default_agent,
            manifest,
        } => {
            ensure_workspace_panes(
                conn,
                sink,
                workspace_id,
                default_agent,
                manifest,
                DEFAULT_PANE_COLS,
                DEFAULT_PANE_ROWS,
            )
            .await?;
        }
        UiCommand::ForwardRunnerFailureToAgent {
            runner_pane_id,
            agent_pane_id,
        } => {
            terminal::forward_failure(conn, sink, runner_pane_id, agent_pane_id).await?;
        }
        UiCommand::DecideLocalAction { .. }
        | UiCommand::FinishLocalAction { .. }
        | UiCommand::Shutdown => {}
    }

    Ok(())
}

/// Runs a workbench request when the daemon can serve it, and reports the reply to the UI.
async fn workbench_command(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    operation: WorkbenchOperation,
    request: Box<ClientMessage>,
) -> Result<(), RpcError> {
    if !(conn.capabilities.workbench_supported
        || conn.supports("settings.get")
        || matches!(operation, WorkbenchOperation::StatusEdit(_)))
    {
        return Ok(());
    }
    let response = if matches!(*request, ClientMessage::ResolveWorkspaceImport { .. })
        && !conn.capabilities.resolved_import_preview_supported
        && !conn.supports("sharing.resolve_import")
    {
        Err("Upgrade the daemon to review and apply a workspace with conflicts.".into())
    } else {
        split_rpc_error(workbench_call(conn, &operation, request).await)?
    };
    sink.emit(UiEvent::Workbench {
        workspace_id,
        operation,
        response: Box::new(response),
    });
    Ok(())
}

/// Sends a workbench request as a typed action when the daemon advertises one, else as legacy.
async fn workbench_call(
    conn: &RpcConnection,
    operation: &WorkbenchOperation,
    request: Box<ClientMessage>,
) -> Result<ResponsePayload, RpcError> {
    match operation {
        WorkbenchOperation::WidgetMutation { action, .. } if conn.supports(action.id()) => conn
            .action((**action).clone())
            .await
            .and_then(typed_actions::rpc_value),
        WorkbenchOperation::Layout(token) if conn.supports("settings.update") => {
            match typed_actions::action_for(&request) {
                Some(action) => conn
                    .action_with_id(action, Some(*token))
                    .await
                    .and_then(typed_actions::rpc_value),
                None => conn.call(*request).await,
            }
        }
        _ => conn.call(*request).await,
    }
}

async fn clear_all_statuses(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    token: uuid::Uuid,
) -> Result<(), RpcError> {
    let response = if conn.supports("status.clear") {
        split_rpc_error(
            conn.action(daedalus_proto::actions_v2::ActionRequest::ClearStatus {
                workspace_id,
                source: None,
            })
            .await
            .and_then(typed_actions::rpc_value),
        )?
    } else {
        Err("Upgrade the daemon to clear all external statuses at once.".into())
    };
    sink.emit(UiEvent::Workbench {
        workspace_id,
        operation: WorkbenchOperation::StatusEdit(token),
        response: Box::new(response),
    });
    Ok(())
}

async fn create_workspace_only(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    session: u64,
    name: String,
    root_dir: PathBuf,
) -> Result<(), RpcError> {
    let reply = conn
        .call(ClientMessage::CreateWorkspace {
            name,
            root_dir,
            env: Default::default(),
        })
        .await;
    let result = split_rpc_error(reply)?.and_then(|payload| match payload {
        ResponsePayload::WorkspaceCreated(workspace) => Ok(workspace),
        _ => Err("Unexpected reply to workspace creation.".into()),
    });
    sink.emit(UiEvent::WorkspaceOnlyResult { session, result });
    Ok(())
}

/// Replaces the old pane when there is one, otherwise spawns a new pane.
fn custom_terminal_request(
    workspace_id: WorkspaceId,
    old_pane_id: Option<PaneId>,
    role: daedalus_proto::PaneRole,
    options: crate::ui_commands::TerminalLaunchOptions,
    (cols, rows): (u16, u16),
) -> ClientMessage {
    let command = options.command;
    if old_pane_id.is_some() {
        ClientMessage::ReplaceAgentPane {
            workspace_id,
            old_pane_id,
            command,
            cols,
            rows,
        }
    } else {
        ClientMessage::SpawnPane {
            workspace_id,
            role,
            command,
            shell: options.shell,
            env: options.env,
            cols,
            rows,
        }
    }
}

fn resize_outcome(result: Result<bool, RpcError>) -> Result<TerminalResizeOutcome, RpcError> {
    Ok(match result {
        Ok(true) => TerminalResizeOutcome::Confirmed,
        Ok(false) => TerminalResizeOutcome::Passive,
        Err(RpcError::Proto(error)) => TerminalResizeOutcome::Failed {
            retryable: matches!(error, ProtoError::IoError(_)),
            message: format!("Could not resize terminal: {error}"),
        },
        Err(error) => return Err(error),
    })
}

#[cfg(test)]
mod test_support {
    use super::{UiEvent, UiEventSink};
    use daedalus_proto::transport::{IpcListener, IpcStream};
    use std::path::Path;
    pub(super) struct NoopSink;
    impl UiEventSink for NoopSink {
        fn emit(&self, _event: UiEvent) {}
    }

    pub(super) async fn action_reply(
        peer: &mut IpcStream,
        id: u64,
        value: daedalus_proto::actions_v2::ActionValue,
    ) {
        use daedalus_proto::{
            ResponsePayload, ServerMessage,
            actions_v2::{ActionReply, EventCursor},
            write_frame,
        };
        let reply = ActionReply {
            result: value,
            cursor: EventCursor {
                epoch: uuid::Uuid::new_v4(),
                sequence: id,
            },
        };
        write_frame(
            peer,
            &ServerMessage::Response {
                id,
                result: Ok(ResponsePayload::ActionV2(Box::new(reply))),
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn scoped_settings_and_conflict_apply_pass_guarded_typed_payloads() {
        use super::{WorkbenchOperation, handle_command};
        use daedalus_proto::actions_v2::{ActionRequest, SettingsScope};
        use daedalus_proto::workbench::{ConflictChoice, WorkbenchState, WorkspaceDocument};
        use daedalus_proto::{ClientMessage, Request, ResponsePayload, WorkspaceId, read_frame};
        use std::sync::Arc;
        use uuid::Uuid;

        let (connection, mut peer) = ipc_pair().await;
        let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
        let mut conn = super::RpcConnection::new(connection, sink.clone());
        conn.capabilities.workbench_supported = true;
        conn.capabilities.action_v2_ids =
            vec!["settings.update".into(), "sharing.apply_import".into()];
        let workspace_id = WorkspaceId::new();
        let document = WorkspaceDocument::new("Settings".into());
        let token = Uuid::new_v4();
        let reviewed =
            std::collections::BTreeMap::from([("widgets".into(), ConflictChoice::Local)]);
        let send = async {
            use super::UiCommand;
            handle_command(
                &conn,
                &sink,
                UiCommand::Workbench {
                    workspace_id,
                    operation: WorkbenchOperation::Layout(token),
                    request: Box::new(ClientMessage::UpdateWorkbench {
                        workspace_id,
                        revision: 17,
                        document: document.clone(),
                        layout_only: true,
                        edit: None,
                    }),
                },
            )
            .await
            .unwrap();
            handle_command(
                &conn,
                &sink,
                UiCommand::Workbench {
                    workspace_id,
                    operation: WorkbenchOperation::Import,
                    request: Box::new(ClientMessage::ApplyWorkspaceImport {
                        workspace_id,
                        revision: 18,
                        expected_assignments: Some(Vec::new()),
                        incoming: document.clone(),
                        linked: true,
                        resolutions: reviewed.clone(),
                    }),
                },
            )
            .await
            .unwrap();
        };
        let serve = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected typed settings");
            };
            assert_eq!(call.request_id, Some(token));
            assert_eq!(
                call.request,
                ActionRequest::UpdateSettings {
                    workspace_id,
                    revision: 17,
                    document: document.clone(),
                    scope: Some(SettingsScope::Layout)
                }
            );
            action_reply(
                &mut peer,
                request.id,
                ResponsePayload::Workbench(WorkbenchState {
                    revision: 18,
                    document: document.clone(),
                    repo_baseline: None,
                })
                .into(),
            )
            .await;
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(apply) = request.payload else {
                panic!("expected typed sharing");
            };
            assert_eq!(apply.session_id, call.session_id);
            assert!(apply.request_id.is_some());
            assert_eq!(
                apply.request,
                ActionRequest::ApplyImport {
                    workspace_id,
                    revision: 18,
                    expected_assignments: Vec::new(),
                    incoming: document.clone(),
                    linked: true,
                    resolutions: reviewed.clone()
                }
            );
            action_reply(
                &mut peer,
                request.id,
                ResponsePayload::WorkbenchConflict(WorkbenchState {
                    revision: 19,
                    document: document.clone(),
                    repo_baseline: None,
                })
                .into(),
            )
            .await;
        };
        tokio::join!(send, serve);
        conn.close().await;
    }

    pub(super) async fn ipc_pair() -> (IpcStream, IpcStream) {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let (client_res, server_res) =
            tokio::join!(IpcStream::connect(&endpoint), listener.accept());
        (client_res.unwrap(), server_res.unwrap())
    }
}
