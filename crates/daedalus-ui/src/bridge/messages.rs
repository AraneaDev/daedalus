//! Plain message and report types exchanged between the UI thread and `DaemonBridge`.

use std::path::PathBuf;

use daedalus_proto::{
    AgentState, ClientMessage, ContainerHealth, GitWorkspaceStatus, GridRow, GridSnapshot,
    HistoryPageBounds, PaneId, PaneSummary, PortMapping, ResponsePayload, SearchMatch, ServerEvent,
    WorkspaceId, WorkspaceInfo, WorkspaceManifest,
};

use super::AgentBoardCheck;
use crate::agent_preset::AgentPreset;
use crate::workbench_operation::{PresetLaunchResult, WorkbenchOperation};

#[derive(Debug, Clone)]
pub enum TerminalResizeOutcome {
    Confirmed,
    Passive,
    Failed { retryable: bool, message: String },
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

#[derive(Debug, Clone)]
pub enum FileReply {
    Page(daedalus_proto::actions_v2::FilePage),
    Changes(daedalus_proto::actions_v2::ChangeSet),
    Committed(String),
    MachineReview {
        checkout: PathBuf,
        changes: daedalus_proto::actions_v2::ChangeSet,
        patches: Vec<(
            String,
            daedalus_proto::actions_v2::DiffSection,
            daedalus_proto::actions_v2::FilePreview,
        )>,
    },
    Preview(daedalus_proto::actions_v2::FilePreview),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeReview {
    Destination(daedalus_proto::WorktreeDestination),
    Target {
        target: daedalus_proto::WorktreeTarget,
        preview: daedalus_proto::WorktreeTargetPreview,
    },
}

/// Viewer-local action to apply only after a successful, still-current reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSelection {
    Inbox(uuid::Uuid),
    Focus(Option<uuid::Uuid>, Option<PaneId>),
    RevealSplit {
        task: uuid::Uuid,
        focus: Option<PaneId>,
        other: Option<PaneId>,
    },
}

/// Commands sent from the UI thread to `DaemonBridge`.
#[derive(Debug, Clone)]
pub enum UiCommand {
    InboxRead {
        connection: uuid::Uuid,
        ticket: uuid::Uuid,
        credential: std::sync::Weak<daedalus_proto::rpc::InboxCredential>,
        request: daedalus_proto::rpc::InboxRead,
    },
    PasteImage(std::sync::Arc<crate::state::ImageUpload>),
    TerminalTasks {
        request: Box<daedalus_proto::actions_v2::ActionRequest>,
        navigation: u64,
        select: Option<TaskSelection>,
    },
    Automation {
        request: Box<daedalus_proto::actions_v2::ActionRequest>,
        session: u64,
        connection: uuid::Uuid,
    },
    Recovery {
        request: Box<daedalus_proto::actions_v2::ActionRequest>,
        session: u64,
        navigation: u64,
    },
    SetPinned {
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        pinned: bool,
    },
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
        scope: crate::ui_commands::WorkspaceScope,
    },
    AgentPlan {
        ticket: uuid::Uuid,
        request: daedalus_proto::actions_v2::ActionRequest,
        scope: crate::ui_commands::WorkspaceScope,
    },
    /// A team action: start, grow or stop a team, or read and change the saved shapes.
    AgentTeam {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        request: daedalus_proto::actions_v2::ActionRequest,
        scope: crate::ui_commands::WorkspaceScope,
    },
    PreviewCloseGroup {
        id: WorkspaceId,
        ticket: uuid::Uuid,
    },
    CloseWorkspaceGroup {
        preview: daedalus_proto::CloseGroupPreview,
    },
    /// What the close dialog says about a workspace's team: whether one runs, and the
    /// worktrees it made. Reads only.
    CloseWorkspaceTeam {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
    },
    /// The text rows of an agent's terminal, for the agent drawer's tail. A plain read: it
    /// claims no size and moves no focus.
    AgentTerminalTail {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        pane_id: PaneId,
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
    ReviewMachineCommit {
        ticket: uuid::Uuid,
        session: uuid::Uuid,
        machine: String,
        workspace: WorkspaceId,
        pane: PaneId,
        revision: String,
        message: String,
    },
    ConfirmMachineCommit {
        ticket: uuid::Uuid,
    },
    CancelMachineCommit {
        ticket: uuid::Uuid,
    },
    ReadFiles {
        ticket: uuid::Uuid,
        request: Box<daedalus_proto::actions_v2::ActionRequest>,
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
    PreviewWorktree {
        ticket: u64,
        repo_dir: PathBuf,
        branch: String,
        parent: Option<PathBuf>,
        target: Option<daedalus_proto::WorktreeTarget>,
    },
    DiscoverWorktrees {
        session: u64,
        repo_dir: PathBuf,
    },
    CreateWorktreeWorkspace {
        preview: Option<WorktreeReview>,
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
    /// Store the sidebar order of project repositories on the daemon.
    SetProjectOrder {
        repositories: Vec<std::path::PathBuf>,
    },
    CloseWorkspace {
        id: WorkspaceId,
        compose_down: bool,
        remove_worktree: bool,
        force_remove_worktree: bool,
        /// Removes the team's clean worktrees once the workspace is closed.
        reviewed_team_worktrees: Vec<daedalus_proto::agent_team::ReviewedWorktree>,
    },
    /// Stop every terminal and the Compose containers of a workspace, keeping it listed.
    StopWorkspace {
        workspace_id: WorkspaceId,
        /// The confirmation dialog session a failure is reported back to.
        session: u64,
    },
    /// Start a stopped workspace's Compose containers and terminals.
    StartWorkspace {
        workspace_id: WorkspaceId,
        default_agent: AgentPreset,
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
        options: crate::ui_commands::TerminalLaunchOptions,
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
    ApplyPaneView {
        prompt: Box<daedalus_proto::actions_v2::client_local::Prompt>,
        deadline: std::time::Instant,
        registration: std::sync::Weak<()>,
    },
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
    PasteImageCapability(Option<uuid::Uuid>),
    ImagePasted {
        session: uuid::Uuid,
        pane_id: PaneId,
        result: Result<(), String>,
    },
    RecordsCapability(bool),
    TerminalRecords {
        workspace_id: WorkspaceId,
        navigation: u64,
        saved: bool,
        result: Result<daedalus_proto::actions_v2::TerminalRecords, String>,
    },
    TasksCapability(bool),
    MovePaneCapability(bool),
    PlacePaneCapability(bool),
    TaskTreesCapability(bool),
    TerminalTaskTrees {
        workspace_id: WorkspaceId,
        navigation: u64,
        select: Option<TaskSelection>,
        layout: daedalus_proto::task_tree::TaskLayout,
    },
    TerminalTasks {
        workspace_id: WorkspaceId,
        navigation: u64,
        select: Option<TaskSelection>,
        result: Result<daedalus_proto::actions_v2::TerminalTasks, String>,
    },
    TaskShell {
        workspace_id: WorkspaceId,
        navigation: u64,
        task: Option<uuid::Uuid>,
        result: Result<PaneId, String>,
    },
    AutomationCapability(Option<uuid::Uuid>),
    Automation {
        workspace_id: WorkspaceId,
        session: u64,
        connection: uuid::Uuid,
        result: Result<daedalus_proto::actions_v2::AutomationState, String>,
    },
    RecoveryCapability(bool),
    Recovery {
        workspace_id: WorkspaceId,
        session: u64,
        result: Result<daedalus_proto::actions_v2::RecoveryState, String>,
        notice: Option<String>,
    },
    AgentPlanCapability(bool),
    InboxCapability(Option<crate::state::inbox::InboxConnection>),
    InboxReads {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Result<daedalus_proto::rpc::InboxReads, crate::state::inbox::ReadError>,
    },
    PinCapability(bool),
    /// An agent terminal's rows, top to bottom, or why they could not be read.
    AgentTerminalTail {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Result<Vec<String>, String>,
    },
    AgentPlan {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Box<Result<daedalus_proto::agent_plan::Board, String>>,
    },
    AgentTeam {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        result: Box<Result<daedalus_proto::agent_team::Reply, String>>,
    },
    CloseGroupCapability(bool),
    CloseGroupPreview {
        ticket: uuid::Uuid,
        result: Result<Option<daedalus_proto::CloseGroupPreview>, String>,
    },
    /// The close dialog's read of a workspace's team. A board that could not be read counts
    /// as no team running.
    CloseWorkspaceTeam {
        workspace_id: WorkspaceId,
        ticket: uuid::Uuid,
        team_running: Option<bool>,
        worktrees: Box<Result<Vec<daedalus_proto::agent_team::WorktreeStatus>, String>>,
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
    FilesCapability(bool),
    ChangesCapability(bool),
    CommitCapability(bool),
    MachineCommitCapability(Option<(uuid::Uuid, String)>),
    FilesRead {
        ticket: uuid::Uuid,
        result: Result<FileReply, String>,
    },
    JournalCapability(bool),
    TerminalResizeOwnershipCapability(bool),
    AnchoredScrollbackCapability(bool),
    TerminalResizeFinished {
        pane_id: PaneId,
        ticket: u64,
        outcome: TerminalResizeOutcome,
    },
    WorktreePreviewCapability(bool),
    WorktreeTargetCapability(bool),
    WorktreePreview {
        ticket: u64,
        result: Result<WorktreeReview, String>,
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
    ActionFeedCapability(bool, Option<uuid::Uuid>),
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
    /// Stop workspace failed; shown in the confirmation dialog of `session`.
    WorkspaceStopFailed {
        workspace_id: WorkspaceId,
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
    /// The connection dropped with other commands still queued.
    UnsentCommands,
    Toast {
        message: String,
        is_error: bool,
    },
}
