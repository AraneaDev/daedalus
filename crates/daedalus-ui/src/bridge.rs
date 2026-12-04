mod agent_board;
pub use agent_board::AgentBoardCheck;
mod background_rpc;
mod image_requests;
mod inspection;
mod launch;
mod local_client;
#[cfg(test)]
mod negotiation_tests;
mod recent_projects;
mod repo_status_lane;
#[cfg(test)]
mod repo_status_lane_tests;
mod rpc;
mod session_init;
mod setup;
pub(crate) mod terminal;
mod terminal_reads;
mod typed_actions;
mod widget_lane;
mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use daedalus_proto::{
    AgentState, ClientMessage, ContainerHealth, GitWorkspaceStatus, GridRow, GridSnapshot,
    HistoryPageBounds, PaneId, PaneSummary, PortMapping, ProtoError, ResponsePayload, SearchMatch,
    ServerEvent, WorkspaceId, WorkspaceInfo, WorkspaceManifest,
};
use launch::{
    connect_endpoint, daemon_startup_error, should_auto_spawn_daemon, spawn_daemon_detached,
};
use rpc::{RpcConnection, RpcError};
use session_init::initialize_session;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tracing::{debug, info, warn};
use workspace::{
    create_and_populate_workspace, create_worktree_and_populate_workspace, ensure_workspace_panes,
    replace_agent,
};

use crate::state::{AgentPreset, AgentReplacement};

const DEFAULT_PANE_COLS: u16 = 120;
const DEFAULT_PANE_ROWS: u16 = 36;
const INITIAL_BACKOFF: Duration = Duration::from_millis(50);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// Abstract event sink delivered to the UI thread (implemented by `EventLoopProxy<UiEvent>`
/// in the GUI binary and by an async channel in headless integration tests).
pub trait UiEventSink: Send + Sync + 'static {
    fn emit(&self, event: UiEvent);

    fn active_workspace_hint(&self) -> Option<WorkspaceId> {
        None
    }

    fn default_agent_hint(&self) -> Option<AgentPreset> {
        None
    }
}

#[derive(Debug, Clone)]
pub enum TerminalResizeOutcome {
    Confirmed,
    Passive,
    Failed { retryable: bool, message: String },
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WorkbenchOperation {
    #[default]
    Read,
    Layout(uuid::Uuid),
    Migration,
    StatusEdit(uuid::Uuid),
    WorkspaceSettings(u64),
    PaneWidgets(u64),
    WidgetEdit(uuid::Uuid),
    WidgetMutation {
        action: Box<daedalus_proto::actions_v2::ActionRequest>,
        save_draft: Option<uuid::Uuid>,
    },
    WidgetPreview(uuid::Uuid),
    WidgetRead {
        revision: u64,
        navigation: u64,
    },
    WidgetRefresh {
        revision: u64,
        token: uuid::Uuid,
    },
    WidgetAction {
        widget: String,
        detail_session: uuid::Uuid,
        revision: u64,
        navigation: u64,
    },
    WidgetButton {
        widget: String,
        revision: u64,
        navigation: u64,
        element: Option<usize>,
    },
    ImportPreview(uuid::Uuid),
    DecodeTemplateImport(uuid::Uuid),
    ReviewTemplateImport(uuid::Uuid),
    CommitTemplateImport(uuid::Uuid),
    TemplateRead(uuid::Uuid),
    TemplateWrite(uuid::Uuid),
    Import,
    ImportCreation {
        token: uuid::Uuid,
        navigation: u64,
    },
    Export(PathBuf),
}

impl WorkbenchOperation {
    pub fn widget_save_token(&self) -> Option<uuid::Uuid> {
        match self {
            Self::WidgetEdit(token) => Some(*token),
            Self::WidgetMutation { save_draft, .. } => *save_draft,
            _ => None,
        }
    }

    pub fn template_import_token(&self) -> Option<uuid::Uuid> {
        match self {
            Self::DecodeTemplateImport(token)
            | Self::ReviewTemplateImport(token)
            | Self::CommitTemplateImport(token) => Some(*token),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentLaunch {
    Direct,
    ReviewedAssignment,
    SavedRunner,
    ReviewedRunner,
}

#[derive(Debug, Clone)]
pub struct SettingsPresetLaunch {
    pub workspace_id: WorkspaceId,
    pub request_id: u64,
    pub assignments: Vec<crate::assignments::Assignment>,
    pub retry: Option<daedalus_proto::ProjectSetupBaseline>,
    pub size: (u16, u16),
    pub navigation: u64,
}

pub type PresetLaunchResult = Result<Vec<(crate::assignments::Assignment, String)>, String>;

/// Commands sent from the UI thread to `DaemonBridge`.
#[derive(Debug, Clone)]
pub enum UiCommand {
    DecideLocalAction {
        approval_id: uuid::Uuid,
        approved: bool,
    },
    FinishLocalAction {
        approval_id: uuid::Uuid,
        outcome: daedalus_proto::actions_v2::client_local::Completion,
    },
    AgentBoard {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        request: daedalus_proto::agent_bus::Request,
        check: AgentBoardCheck,
        scope: crate::agent_board::WorkspaceScope,
    },
    AgentPlan {
        ticket: uuid::Uuid,
        request: daedalus_proto::actions_v2::ActionRequest,
        scope: crate::agent_board::WorkspaceScope,
    },
    Workbench {
        workspace_id: WorkspaceId,
        operation: WorkbenchOperation,
        request: Box<ClientMessage>,
    },
    ClearAllPublishedStatuses {
        workspace_id: WorkspaceId,
        token: uuid::Uuid,
    },
    ReconcileWorkspaceMembership,
    PreviewImage {
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        token: uuid::Uuid,
        path: String,
    },
    InspectSetup {
        session: u64,
        root_dir: PathBuf,
        executables: Vec<String>,
    },
    ApplySetup {
        workspace_id: WorkspaceId,
        assignments: Vec<crate::assignments::Assignment>,
        launch: Vec<String>,
        expected: daedalus_proto::ProjectSetupBaseline,
        navigation: u64,
    },
    LaunchSettingsPresets(SettingsPresetLaunch),
    LaunchStoredSetup {
        workspace_id: WorkspaceId,
        navigation: u64,
    },
    InstallSetupTool {
        workspace_id: WorkspaceId,
        argv: Vec<String>,
    },
    /// Reloads recent projects. Does nothing on a daemon that does not serve them.
    RefreshRecentProjects {
        session: u64,
    },
    SaveProjectSetup {
        workspace_id: WorkspaceId,
        assignments: Vec<crate::assignments::Assignment>,
        request_id: u64,
    },
    SaveWorkspaceSettings {
        workspace_id: WorkspaceId,
        assignments: Vec<crate::assignments::Assignment>,
        expected: daedalus_proto::ProjectSetupBaseline,
        request_id: u64,
    },
    ReadActionEvents {
        token: u64,
        after: Option<daedalus_proto::actions_v2::EventCursor>,
    },
    InspectFailureTrace {
        pane_id: PaneId,
        ticket: uuid::Uuid,
    },
    InspectDiagnostics {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
    },
    ReadActivity {
        workspace_id: WorkspaceId,
        cursor: Option<daedalus_proto::ActivityCursor>,
        token: u64,
    },
    ReadWorkspaceActivity {
        workspace_id: WorkspaceId,
        cursor: Option<daedalus_proto::ActivityCursor>,
        ticket: uuid::Uuid,
    },
    CreateWorkspaceOnly {
        session: u64,
        name: String,
        root_dir: PathBuf,
    },
    CreateManualWorkspace {
        session: u64,
        name: String,
        root_dir: PathBuf,
    },
    CreateWorkspace {
        name: String,
        root_dir: PathBuf,
        agent_preset: AgentPreset,
    },
    DiscoverWorktrees {
        session: u64,
        repo_dir: PathBuf,
    },
    CreateWorktreeWorkspace {
        session: u64,
        repo_dir: PathBuf,
        branch: String,
        intent: Option<daedalus_proto::actions_v2::BranchIntent>,
        default_agent: AgentPreset,
    },
    ClosePane(PaneId),
    ClosePaneFromDialog {
        pane_id: PaneId,
        session: u64,
    },
    CloseWorkspace {
        id: WorkspaceId,
        compose_down: bool,
        remove_worktree: bool,
        force_remove_worktree: bool,
    },
    LaunchAssignment {
        workspace_id: WorkspaceId,
        assignment: crate::assignments::Assignment,
        launch: AssignmentLaunch,
        cols: u16,
        rows: u16,
        navigation: u64,
        ticket: Option<uuid::Uuid>,
    },
    AddAgent {
        workspace_id: WorkspaceId,
        preset: AgentPreset,
        cols: u16,
        rows: u16,
        navigation: u64,
    },
    ReplaceAgentPreset {
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        preset: AgentPreset,
        cols: u16,
        rows: u16,
        navigation: u64,
    },
    ReplaceSavedAgent {
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        assignment: daedalus_proto::Assignment,
        cols: u16,
        rows: u16,
        navigation: u64,
    },
    CustomTerminalLaunch {
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        role: daedalus_proto::PaneRole,
        options: crate::settings::TerminalLaunchOptions,
        ticket: uuid::Uuid,
        cols: u16,
        rows: u16,
        navigation: u64,
    },
    RunWorkspaceAction {
        workspace_id: WorkspaceId,
        action_id: String,
    },
    SendTerminalText {
        pane_id: PaneId,
        text: String,
    },
    SendInput {
        pane_id: PaneId,
        data: Vec<u8>,
    },
    Paste {
        pane_id: PaneId,
        data: Vec<u8>,
    },
    ClaimTerminalSize(PaneId),
    ResizePane {
        pane_id: PaneId,
        cols: u16,
        rows: u16,
        ticket: u64,
    },
    RequestSnapshot {
        pane_id: PaneId,
    },
    RecoverSnapshot {
        pane_id: PaneId,
    },
    RetryDeferredSnapshot {
        pane_id: PaneId,
    },
    RequestScrollback {
        pane_id: PaneId,
        generation: u64,
        offset_from_bottom: usize,
        count: usize,
        live_rows: usize,
    },
    RequestScrollbackAt {
        pane_id: PaneId,
        ticket: u64,
        abs_row: u64,
        history_generation: u64,
        count: usize,
    },
    SearchPane {
        pane_id: PaneId,
        query: String,
        case_sensitive: bool,
        generation: u64,
    },
    EnsureWorkspacePanes {
        workspace_id: WorkspaceId,
        default_agent: AgentPreset,
        manifest: Option<WorkspaceManifest>,
    },
    ForwardRunnerFailureToAgent {
        runner_pane_id: PaneId,
        agent_pane_id: PaneId,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct DiagnosticReport {
    pub daemon: String,
    pub terminal: String,
    pub isolation: String,
    pub workspace: Option<Box<daedalus_proto::actions_v2::WorkspaceInspection>>,
    pub session: Option<daedalus_proto::actions_v2::SessionInspection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneSelection {
    Unspecified,
    Preserve,
    Select,
    /// Focus the spawned terminal if its launch still owns navigation.
    IfCurrent(u64),
}

#[derive(Debug, Clone)]
pub struct AnchoredScrollback {
    pub history_generation: u64,
    pub total_scrollback: usize,
    pub offset_from_bottom: Option<usize>,
    pub page: Option<HistoryPageBounds>,
    pub rows: Vec<GridRow>,
}

/// Events emitted by `DaemonBridge` back to the UI thread.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum UiEvent {
    LocalPrompt(Option<Box<daedalus_proto::actions_v2::client_local::Prompt>>),
    RunLocalAction(Box<daedalus_proto::actions_v2::client_local::Prompt>),
    AgentBoardDetail {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        reply: Box<daedalus_proto::agent_bus::Reply>,
    },
    AgentBoard {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Box<Result<daedalus_proto::agent_bus::Board, String>>,
    },
    AgentPlanCapability(bool),
    AgentPlan {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Box<Result<daedalus_proto::agent_plan::Board, String>>,
    },
    WorkbenchCapability(bool),
    Workbench {
        workspace_id: WorkspaceId,
        operation: WorkbenchOperation,
        response: Box<Result<ResponsePayload, String>>,
    },
    ImagePreview {
        pane_id: PaneId,
        token: uuid::Uuid,
        result: Result<daedalus_proto::rpc::ImagePreview, String>,
    },
    SetupInspected {
        session: u64,
        result: Result<daedalus_proto::SetupInspection, String>,
    },
    SetupApplied {
        workspace_id: WorkspaceId,
        error: Option<String>,
    },
    SetupInstallerStarted {
        workspace_id: WorkspaceId,
        pane_id: PaneId,
    },
    SetupInstallerFinished(PaneId, Option<i32>),
    SetupInstallerFailed {
        workspace_id: WorkspaceId,
        message: String,
    },
    JournalCapability(bool),
    TerminalResizeOwnershipCapability(bool),
    AnchoredScrollbackCapability(bool),
    TerminalResizeFinished {
        pane_id: PaneId,
        ticket: u64,
        outcome: TerminalResizeOutcome,
    },
    WorktreeDiscoveryCapability(bool),
    WorktreesDiscovered {
        session: u64,
        result: Result<Vec<daedalus_proto::GitWorktreeInfo>, String>,
    },
    DaemonCapabilities {
        persistence_health: Option<daedalus_proto::PersistenceHealth>,
        home_dir: Option<PathBuf>,
        project_setups: bool,
        recent_projects: bool,
        agent_board: bool,
    },
    RecentProjectsLoaded(Vec<daedalus_proto::RecentProject>),
    RecentProjectsFinished {
        session: u64,
        result: Result<Vec<daedalus_proto::RecentProject>, String>,
    },
    ProjectSetupChanged {
        root_dir: PathBuf,
        assignments: Vec<crate::assignments::Assignment>,
    },
    ProjectSetupMigrationFinished {
        workspace_id: WorkspaceId,
        request_id: u64,
        result: Result<(), String>,
    },
    WorkspaceSettingsSaved {
        workspace_id: WorkspaceId,
        request_id: u64,
        result: Result<(), String>,
    },
    SettingsPresetsLaunched {
        workspace_id: WorkspaceId,
        request_id: u64,
        result: PresetLaunchResult,
    },
    CustomTerminalLaunchFinished {
        ticket: uuid::Uuid,
        result: Result<(), String>,
    },
    ActionFeedCapability(bool),
    ActionFeedPage {
        token: u64,
        result: Result<daedalus_proto::actions_v2::EventPage, String>,
    },
    Diagnostics {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Box<Result<DiagnosticReport, String>>,
    },
    RunnerFailureTrace {
        pane_id: PaneId,
        ticket: uuid::Uuid,
        result: Box<Result<Option<daedalus_proto::FailureTrace>, String>>,
    },
    ActivityRead {
        token: u64,
        page: daedalus_proto::ActivityPage,
    },
    ActivityReadFailed(u64),
    WorkspaceActivityRead {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Result<daedalus_proto::ActivityPage, String>,
    },
    /// The session has loaded initial terminal snapshots and can dispatch commands.
    Connected,
    Disconnected,
    WorkspacesLoaded(Vec<WorkspaceInfo>),
    WorkspaceMembershipLoaded(Vec<WorkspaceInfo>),
    WorkspaceCloseFailed(Vec<WorkspaceInfo>),
    WorkspaceCloseFinished(WorkspaceId),
    WorkspaceCreated(WorkspaceInfo),
    WorktreeSubmission {
        session: u64,
        result: Result<WorkspaceInfo, String>,
    },
    WorkspaceOnlyResult {
        session: u64,
        result: Result<WorkspaceInfo, String>,
    },
    ManualWorkspaceCreated {
        session: u64,
        workspace: WorkspaceInfo,
    },
    ManualWorkspaceFailed {
        session: u64,
        message: String,
    },
    WorkspacePanesEnsured {
        workspace_id: WorkspaceId,
        complete: bool,
    },
    PaneSpawned {
        summary: PaneSummary,
        select_tab: PaneSelection,
    },
    AssignmentStarted {
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        assignment: crate::assignments::Assignment,
        navigation: u64,
    },
    PaneClosed {
        pane_id: PaneId,
    },
    TerminalCloseFailed {
        pane_id: PaneId,
        session: u64,
        message: String,
    },
    Snapshot(GridSnapshot),
    RecoveredSnapshot {
        pane_id: PaneId,
        snapshot: Option<GridSnapshot>,
    },
    DeferredSnapshot {
        pane_id: PaneId,
        snapshot: Option<GridSnapshot>,
        retry_on_visible: bool,
    },
    ScrollbackLoaded {
        pane_id: PaneId,
        generation: u64,
        total_scrollback: usize,
        page: Option<HistoryPageBounds>,
        rows: Vec<GridRow>,
    },
    ScrollbackFailed {
        pane_id: PaneId,
        generation: u64,
        message: String,
    },
    ScrollbackAt {
        pane_id: PaneId,
        ticket: u64,
        result: Result<AnchoredScrollback, String>,
    },
    SearchFailed {
        pane_id: PaneId,
        generation: u64,
        message: String,
    },
    SearchResults {
        pane_id: PaneId,
        generation: u64,
        total_scrollback: usize,
        matches: Vec<SearchMatch>,
    },
    AgentStateChanged {
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        state: AgentState,
    },
    WorkspaceRuntimeUpdated {
        workspace_id: WorkspaceId,
        bound_ports: Vec<PortMapping>,
        containers: Vec<ContainerHealth>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    },
    ServerEvent(ServerEvent),
    Toast {
        message: String,
        is_error: bool,
    },
}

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
    let mut backoff = INITIAL_BACKOFF;
    let mut spawn_attempted = false;
    let mut starting_daemon = None;

    loop {
        match connect_endpoint(&config.socket_path).await {
            Ok((stream, tunnel)) => {
                backoff = INITIAL_BACKOFF;
                spawn_attempted = false;
                starting_daemon = None;
                let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
                conn.session_id = session_id;
                conn.resize_claims = Arc::clone(&resize_claims);

                // A queue belongs to exactly one connection. Dropping the connection
                // also invalidates commands accepted just before its loss.
                let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
                let initialized = initialize_session(
                    &mut conn,
                    &config,
                    &sink,
                    &mut bootstrapped,
                    &session,
                    cmd_tx,
                )
                .await;
                match initialized {
                    Ok(deferred) => {
                        let endpoint = tunnel
                            .as_ref()
                            .map_or(config.socket_path.as_path(), |tunnel| {
                                tunnel.local_endpoint()
                            });
                        session_loop(
                            &mut conn,
                            &sink,
                            &mut cmd_rx,
                            endpoint,
                            config.auth_token.as_deref(),
                            deferred,
                        )
                        .await;
                    }
                    Err(RpcError::Disconnected) => {}
                    Err(RpcError::TimedOut) => {
                        sink.emit(UiEvent::Toast {
                            message: "Daemon setup timed out. Reconnecting.".into(),
                            is_error: true,
                        });
                    }
                    Err(RpcError::Proto(err)) => {
                        warn!(error = %err, "session initialization RPC failed");
                        sink.emit(UiEvent::Toast {
                            message: format!("Daemon error: {err}"),
                            is_error: true,
                        });
                    }
                }
                session.send_replace(None);
                if cmd_rx.try_recv().is_ok() {
                    sink.emit(UiEvent::Toast {
                        message: "Connection lost. Pending commands were not sent.".into(),
                        is_error: true,
                    });
                }
                sink.emit(UiEvent::Disconnected);
                conn.close().await;
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
            Err(err) => {
                debug!(
                    socket = %config.socket_path.display(),
                    error = %err,
                    "unable to connect to daedalusd"
                );
                if let Some(message) = daemon_startup_error(&mut starting_daemon) {
                    warn!("{message}");
                    sink.emit(UiEvent::Toast {
                        message,
                        is_error: true,
                    });
                }
                if should_auto_spawn_daemon(
                    config.auto_spawn_daemon,
                    spawn_attempted,
                    &config.socket_path,
                ) {
                    spawn_attempted = true;
                    match spawn_daemon_detached(&config.socket_path, config.auth_token.as_deref()) {
                        Ok((bin, child)) => {
                            starting_daemon = Some(child);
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

                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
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
    let local_client = conn.supports("client.sessions.list").then(|| {
        local_client::Lane::start(endpoint, auth_token, conn.session_id, worker_events.clone())
    });
    let mut hydration =
        session_init::start_deferred_hydration(conn, worker_events, endpoint, auth_token, deferred);
    let membership = conn.membership_notifications();
    let mut repo_status = repo_status_lane::RepoStatusLane::new(endpoint, auth_token, sink);
    let mut widgets = widget_lane::WidgetLane::new(endpoint, auth_token, sink);
    let mut terminal_reads = terminal_reads::Lane::new(endpoint, auth_token, sink, conn);
    let mut inspections = inspection::Lane::default();
    let mut agent_board = JoinSet::new();
    let mut action_feed = JoinSet::new();
    let mut recents = JoinSet::new();
    let mut worktrees = JoinSet::new();
    let mut images = JoinSet::new();
    let mut next_image: Option<image_requests::ImageRequest> = None;
    // A queued startup read has no composer session. Explicit refreshes carry the dialog session.
    let mut refresh_recents = (conn.capabilities.recent_projects_supported
        || conn.supports("workspace.recent"))
    .then_some(None);
    let mut recent_session = None;
    loop {
        if recents.is_empty()
            && let Some(session) = refresh_recents.take()
        {
            recent_session = session;
            let request = conn.prepare_background(ClientMessage::ListRecentProjects);
            recent_projects::request(&mut recents, endpoint, auth_token, request);
        }
        if images.is_empty()
            && let Some(request) = next_image.take()
        {
            let message = conn.prepare_background(ClientMessage::PreviewImage {
                workspace_id: request.workspace_id,
                path: request.path,
            });
            image_requests::start(
                &mut images,
                endpoint,
                auth_token,
                message,
                request.pane_id,
                request.token,
            );
        }
        tokio::select! {
            biased;
            _ = conn.disconnected() => {
                return;
            }
            Some(event) = worker_event_rx.recv() => sink.emit(event),
            _ = hydration.join_next(), if !hydration.is_empty() => {}
            _ = widgets.join_next(), if widgets.has_jobs() => {}
            _ = terminal_reads.complete_next(), if terminal_reads.has_jobs() => {}
            result = inspections.complete(), if inspections.has_jobs() => {
                if let Some(event) = result {
                    sink.emit(event);
                }
            }
            _ = repo_status.join_next(), if repo_status.has_job() => {}
            Some(Ok(event)) = agent_board.join_next(), if !agent_board.is_empty() => {
                if let Some(event) = event { sink.emit(event); }
            },
            Some(Ok(event)) = action_feed.join_next(), if !action_feed.is_empty() => sink.emit(event),
            Some(result) = worktrees.join_next(), if !worktrees.is_empty() => {
                if let Ok(event) = result {
                    sink.emit(event);
                }
            }
            Some(result) = images.join_next(), if !images.is_empty() => {
                match result {
                    Ok(event) => sink.emit(event),
                    Err(error) => warn!(%error, "image preview task failed"),
                }
            }
            Some(result) = recents.join_next(), if !recents.is_empty() => {
                let result = result.map_err(|error| error.to_string()).and_then(|result| result);
                if let Err(error) = &result {
                    warn!(%error, "listing recent projects failed");
                }
                if let Some(session) = recent_session.take() {
                    sink.emit(UiEvent::RecentProjectsFinished { session, result });
                } else if let Ok(projects) = result {
                    sink.emit(UiEvent::RecentProjectsLoaded(projects));
                }
            }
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
                if let Some(read) = terminal_reads::Read::prepare(&cmd, conn) {
                    terminal_reads.enqueue(read);
                    continue;
                }
                if inspections.dispatch(&cmd, conn, endpoint, auth_token) {
                    continue;
                }
                if matches!(cmd, UiCommand::DecideLocalAction { .. } | UiCommand::FinishLocalAction { .. }) {
                    if !local_client.as_ref().is_some_and(|local| local.submit(cmd)) {
                        sink.emit(UiEvent::Toast {
                            message: "The local approval connection is unavailable.".into(),
                            is_error: true,
                        });
                    }
                    continue;
                }
                if let UiCommand::RefreshRecentProjects { session } = cmd {
                    if conn.capabilities.recent_projects_supported || conn.supports("workspace.recent") {
                        refresh_recents = Some(Some(session));
                    } else {
                        sink.emit(UiEvent::RecentProjectsFinished { session, result: Ok(Vec::new()) });
                    }
                    continue;
                }
                if let UiCommand::DiscoverWorktrees { session, repo_dir } = cmd {
                    worktrees.abort_all();
                    let request = conn.prepare_background(ClientMessage::DiscoverWorktrees { repo_dir });
                    let endpoint = endpoint.to_owned();
                    let auth_token = auth_token.map(str::to_owned);
                    worktrees.spawn(async move {
                        let operation = background_rpc::request(
                            &endpoint,
                            auth_token.as_deref(),
                            "worktree discovery",
                            request,
                        );
                        let result = match tokio::time::timeout(Duration::from_secs(10), operation).await {
                            Ok(Ok(ResponsePayload::Worktrees(worktrees))) => Ok(worktrees),
                            Ok(Ok(_)) => Err("Unexpected reply when listing worktrees.".into()),
                            Ok(Err(error)) => Err(error),
                            Err(_) => Err("Worktree discovery timed out.".into()),
                        };
                        UiEvent::WorktreesDiscovered { session, result }
                    });
                    continue;
                }
                if let UiCommand::PreviewImage { workspace_id, pane_id, token, path } = cmd {
                    if conn.capabilities.image_preview_supported || conn.supports("terminal.preview_image") {
                        next_image = Some(image_requests::ImageRequest {
                            workspace_id, pane_id, token, path,
                        });
                    } else {
                        sink.emit(UiEvent::ImagePreview {
                            pane_id,
                            token,
                            result: Err("This daemon does not support workspace image previews.".into()),
                        });
                    }
                    continue;
                }
                if let UiCommand::ReadActionEvents { token, after } = cmd {
                    let endpoint = endpoint.to_owned();
                    let auth_token = auth_token.map(str::to_owned);
                    action_feed.spawn(async move {
                        let operation = background_rpc::request(&endpoint, auth_token.as_deref(), "workbench activity", ClientMessage::ReadActionEventsV2 { after });
                        let result = match tokio::time::timeout(Duration::from_secs(5), operation).await {
                            Ok(Ok(ResponsePayload::ActionEventsV2(page))) => Ok(page),
                            Ok(Ok(_)) => Err("Unexpected workbench activity reply.".into()),
                            Ok(Err(error)) => Err(error),
                            Err(_) => Err("Workbench activity timed out.".into()),
                        };
                        UiEvent::ActionFeedPage { token, result }
                    });
                    continue;
                }
                let transport = agent_board::Transport {
                    connection: conn,
                    endpoint,
                    token: auth_token,
                };
                if let UiCommand::AgentPlan { ticket, request, scope } = cmd {
                    if let Some(operation) = transport.managed(ticket, request, scope) {
                        agent_board.spawn(operation.run());
                    }
                    continue;
                }
                if let UiCommand::AgentBoard { workspace_id, ticket, request, check, scope } = cmd {
                    let operation = transport.standalone(workspace_id, ticket, request, check, scope);
                    let sink = Arc::clone(sink);
                    agent_board.spawn(operation.run(move |event| sink.emit(event)));
                    continue;
                }
                let prepare = |request| {
                    match (&cmd, &request) {
                        (
                            UiCommand::Workbench {
                                operation: WorkbenchOperation::WidgetAction { revision, .. },
                                ..
                            },
                            ClientMessage::InvokeWidgetAction { workspace_id, widget, action },
                        ) if conn.supports("widget.invoke") => conn.action_message(
                            daedalus_proto::actions_v2::ActionRequest::WidgetInvoke {
                                workspace_id: *workspace_id,
                                widget: widget.clone(),
                                revision: *revision,
                                action_id: action.clone(),
                            },
                        ),
                        _ => conn.prepare_background(request),
                    }
                };
                if (conn.capabilities.workbench_supported || conn.supports("settings.get"))
                    && (repo_status.dispatch(&cmd, prepare) || widgets.dispatch(&cmd, prepare))
                {
                    continue;
                }
                let close_id = match &cmd {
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
        } => {
            if conn.capabilities.workbench_supported
                || conn.supports("settings.get")
                || matches!(operation, WorkbenchOperation::StatusEdit(_))
            {
                let response = if matches!(*request, ClientMessage::ResolveWorkspaceImport { .. })
                    && !conn.capabilities.resolved_import_preview_supported
                    && !conn.supports("sharing.resolve_import")
                {
                    Err("Upgrade the daemon to review and apply a workspace with conflicts.".into())
                } else {
                    let result = match &operation {
                        WorkbenchOperation::WidgetMutation { action, .. }
                            if conn.supports(action.id()) =>
                        {
                            conn.action((**action).clone())
                                .await
                                .and_then(typed_actions::rpc_value)
                        }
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
                    };
                    match result {
                        Ok(response) => Ok(response),
                        Err(RpcError::Proto(error)) => Err(error.to_string()),
                        Err(error) => return Err(error),
                    }
                };
                sink.emit(UiEvent::Workbench {
                    workspace_id,
                    operation,
                    response: Box::new(response),
                });
            }
        }
        UiCommand::ClearAllPublishedStatuses {
            workspace_id,
            token,
        } => {
            let response = if conn.supports("status.clear") {
                match conn
                    .action(daedalus_proto::actions_v2::ActionRequest::ClearStatus {
                        workspace_id,
                        source: None,
                    })
                    .await
                    .and_then(typed_actions::rpc_value)
                {
                    Ok(response) => Ok(response),
                    Err(RpcError::Proto(error)) => Err(error.to_string()),
                    Err(error) => return Err(error),
                }
            } else {
                Err("Upgrade the daemon to clear all external statuses at once.".into())
            };
            sink.emit(UiEvent::Workbench {
                workspace_id,
                operation: WorkbenchOperation::StatusEdit(token),
                response: Box::new(response),
            });
        }
        UiCommand::AgentBoard { .. } | UiCommand::AgentPlan { .. } => {}
        UiCommand::ReconcileWorkspaceMembership => reconcile_membership(conn, sink).await?,
        UiCommand::CreateWorkspaceOnly {
            session,
            name,
            root_dir,
        } => {
            let result = match conn
                .call(ClientMessage::CreateWorkspace {
                    name,
                    root_dir,
                    env: Default::default(),
                })
                .await
            {
                Ok(ResponsePayload::WorkspaceCreated(workspace)) => Ok(workspace),
                Ok(_) => Err("Unexpected reply to workspace creation.".into()),
                Err(RpcError::Proto(error)) => Err(error.to_string()),
                Err(error) => return Err(error),
            };
            sink.emit(UiEvent::WorkspaceOnlyResult { session, result });
        }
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
        UiCommand::DiscoverWorktrees { .. } => {
            unreachable!("worktree discovery uses a separate session lane")
        }
        UiCommand::CreateWorktreeWorkspace {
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
        UiCommand::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        } => {
            workspace::close_workspace(
                conn,
                sink,
                id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
            )
            .await?;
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
            let command = options.command;
            let request = if old_pane_id.is_some() {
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
            };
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
        UiCommand::ClaimTerminalSize(pane_id) => terminal::claim_resize(conn, pane_id).await?,
        UiCommand::ResizePane {
            pane_id,
            cols,
            rows,
            ticket,
        } => {
            let outcome = match terminal::resize(conn, pane_id, cols.max(1), rows.max(1)).await {
                Ok(true) => TerminalResizeOutcome::Confirmed,
                Ok(false) => TerminalResizeOutcome::Passive,
                Err(RpcError::Proto(error)) => TerminalResizeOutcome::Failed {
                    retryable: matches!(error, ProtoError::IoError(_)),
                    message: format!("Could not resize terminal: {error}"),
                },
                Err(error) => return Err(error),
            };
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
