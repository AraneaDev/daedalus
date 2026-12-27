use crate::terminal_grid::{GridDelta, GridRow, GridSnapshot, SearchMatch};
use crate::types::{
    AgentState, ContainerHealth, ExternalStatus, FailureTrace, GitWorkspaceStatus, GitWorktreeInfo,
    PaneId, PaneRole, PaneStatus, PaneSummary, PortMapping, StatusLevel, WorkspaceId,
    WorkspaceInfo,
};
use crate::workbench::{
    ConflictChoice, WidgetActionResult, WidgetDefinition, WidgetLibrary, WidgetResult,
    WidgetSnapshot, WidgetTemplate, WorkbenchEdit, WorkbenchState, WorkspaceCreationPreview,
    WorkspaceDocument, WorkspaceImportPreview, WorkspaceImportSource,
};
use crate::{ActivityCursor, ActivityPage, Assignment, ProjectSetupBaseline, RecentProject};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use thiserror::Error;

/// Inputs interpreted on the daemon host. An exact path replaces the parent preference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeTarget {
    pub base: Option<String>,
    pub path: Option<PathBuf>,
    pub parent: Option<PathBuf>,
    pub intent: crate::actions_v2::BranchIntent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeTargetPreview {
    /// Canonical Git checkout from which the daemon resolved the starting commit.
    pub source_root: PathBuf,
    pub path: PathBuf,
    pub commit: String,
}

/// An exact review of the registrations and terminals a group close would stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseGroupPreview {
    pub epoch: uuid::Uuid,
    pub primary: WorkspaceId,
    pub members: Vec<CloseGroupMember>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseGroupMember {
    pub id: WorkspaceId,
    pub name: String,
    pub root: PathBuf,
    pub deferred: bool,
    pub panes: Vec<CloseGroupPane>,
    pub team: Option<crate::agent_team::Team>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseGroupPane {
    pub root_pid: Option<u32>,
    pub id: PaneId,
    pub role: PaneRole,
    pub status: PaneStatus,
}

/// A desktop-selected parent and the daemon path the person reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeDestination {
    pub parent: Option<PathBuf>,
    pub expected: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePreview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl ImagePreview {
    pub const MAX_EDGE: u32 = 192;

    pub fn valid(&self) -> bool {
        (1..=Self::MAX_EDGE).contains(&self.width)
            && (1..=Self::MAX_EDGE).contains(&self.height)
            && self.rgba.len() == self.width as usize * self.height as usize * 4
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub payload: ClientMessage,
}

/// Read-only discovery on the daemon host. Commands retain their argument boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupInspection {
    pub commands: Vec<(PaneRole, Vec<String>)>,
    pub available: Vec<String>,
    #[serde(default)]
    pub dependency_install: Option<Vec<String>>,
    pub host: String,
    pub platform: String,
    /// Install argv per missing tool. `None` from daemons that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_commands: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// Official setup guide URL per missing tool. `None` from daemons that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guides: Option<std::collections::BTreeMap<String, String>>,
}

/// Private publisher credentials. Never include these in snapshots or events.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusPublisher {
    pub pane_id: Option<PaneId>,
    pub source_token: String,
    pub sequence: u64,
    pub ttl_ms: Option<u64>,
}

impl std::fmt::Debug for StatusPublisher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusPublisher")
            .field("pane_id", &self.pane_id)
            .field("sequence", &self.sequence)
            .field("ttl_ms", &self.ttl_ms)
            .finish_non_exhaustive()
    }
}

/// Additional proof for private inbox reads. It grants no daemon capabilities.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InboxCredential(pub String);

impl std::fmt::Debug for InboxCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InboxCredential([redacted])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InboxReceipt {
    Board { task_id: uuid::Uuid, sequence: u64 },
    Done { pane_id: PaneId, revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
pub enum InboxRead {
    #[serde(rename = "inbox.read.list")]
    List { workspace_id: WorkspaceId },
    #[serde(rename = "inbox.read.mark")]
    Mark {
        workspace_id: WorkspaceId,
        receipt: InboxReceipt,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboxReads {
    pub revision: u64,
    pub receipts: Vec<InboxReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMessage {
    InboxRead {
        credential: InboxCredential,
        request: InboxRead,
    },
    StartShellAgent {
        pane_id: PaneId,
        alias: String,
        argv: Vec<String>,
        timeout_ms: u64,
    },
    ResolveShellAgent {
        alias: String,
    },
    SendObserved {
        pane_id: PaneId,
        expected: AgentState,
        text: String,
        keys: Vec<String>,
        generation: Option<uuid::Uuid>,
    },
    ObserveTurn {
        pane_id: PaneId,
        turn: uuid::Uuid,
    },
    MachineFile(crate::machine_file::Request),
    ExecuteActionV2(Box<crate::actions_v2::ActionCall>),
    RegisterDesktopClient {
        session_id: uuid::Uuid,
    },
    LocalClient(crate::actions_v2::client_local::ClientCommand),
    ReadActionEventsV2 {
        after: Option<crate::actions_v2::EventCursor>,
    },
    ExecuteAction(crate::actions::ActionRequest),
    ExecuteActionFrom {
        request: crate::actions::ActionRequest,
        source: crate::actions::ClientActionSource,
    },
    ReadActionEvents {
        after: u64,
    },
    AgentBus {
        workspace_id: WorkspaceId,
        request: crate::agent_bus::Request,
    },
    Ping,
    Authenticate {
        token: String,
    },
    InspectSetup {
        root_dir: PathBuf,
        executables: Vec<String>,
    },
    CreateManualWorkspace {
        name: String,
        root_dir: PathBuf,
    },
    CreateWorkspace {
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
    },
    PreviewWorktreeV2 {
        repo_dir: PathBuf,
        branch: String,
        target: WorktreeTarget,
    },
    CreatePreviewedWorktreeV2 {
        repo_dir: PathBuf,
        branch: String,
        target: WorktreeTarget,
        preview: WorktreeTargetPreview,
        options: Option<crate::actions::PaneProvisionOptions>,
        env: HashMap<String, String>,
    },
    PreviewWorktree {
        repo_dir: PathBuf,
        branch: String,
        parent: Option<PathBuf>,
    },
    CreatePreviewedWorktree {
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        destination: WorktreeDestination,
        options: crate::actions::PaneProvisionOptions,
    },
    DiscoverWorktrees {
        repo_dir: PathBuf,
    },
    CreateWorktreeWorkspace {
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        env: HashMap<String, String>,
    },
    ListWorkspaces,
    WatchWorkspaceMembership,
    ReadActivity {
        workspace_id: WorkspaceId,
        cursor: Option<ActivityCursor>,
    },
    ResolveWorkspaceDirectory {
        root_dir: PathBuf,
    },
    PreviewCloseGroup {
        id: WorkspaceId,
    },
    CloseWorkspaceGroup {
        preview: CloseGroupPreview,
    },
    CloseWorkspace {
        id: WorkspaceId,
        #[serde(default)]
        compose_down: bool,
        #[serde(default)]
        remove_worktree: bool,
        #[serde(default)]
        force_remove_worktree: bool,
        /// Removes the clean worktrees a team made in this workspace once it is closed.
        #[serde(default)]
        remove_clean_team_worktrees: bool,
    },
    SetAgentState {
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        state: AgentState,
    },
    PublishScopedStatus {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        publisher: StatusPublisher,
        level: StatusLevel,
        label: String,
        detail: Option<String>,
    },
    ClearScopedStatus {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        publisher: StatusPublisher,
    },
    PublishExternalStatus {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        level: StatusLevel,
        label: String,
        detail: Option<String>,
    },
    ClearExternalStatus {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
    },
    SpawnLabeledPane {
        labels: Vec<String>,
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        env: HashMap<String, String>,
    },
    SpawnPane {
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        env: HashMap<String, String>,
    },
    /// Initializes one default role exactly once per workspace lifetime.
    EnsureDefaultPane {
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
    },
    /// Replaces the expected Agent pane after the new process starts.
    ReplaceAgentPane {
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
    },
    ClosePane {
        pane_id: PaneId,
    },
    SendInput {
        pane_id: PaneId,
        data: Vec<u8>,
    },
    LaunchRunnerAssignment {
        workspace_id: WorkspaceId,
        assignment_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Assignment>,
        cols: u16,
        rows: u16,
    },
    Paste {
        pane_id: PaneId,
        data: Vec<u8>,
    },
    ResizePane {
        pane_id: PaneId,
        cols: u16,
        rows: u16,
    },
    GetSnapshot {
        pane_id: PaneId,
    },
    GetScrollback {
        pane_id: PaneId,
        offset_from_bottom: usize,
        count: usize,
    },
    SearchPane {
        pane_id: PaneId,
        query: String,
        case_sensitive: bool,
    },
    GetFailureTrace {
        pane_id: PaneId,
    },
    Subscribe {
        pane_ids: Option<Vec<PaneId>>,
        #[serde(default)]
        project_setup_events: bool,
    },
    PreviewImage {
        workspace_id: WorkspaceId,
        path: String,
    },
    ListRecentProjects,
    SetProjectSetup {
        workspace_id: WorkspaceId,
        assignments: Vec<Assignment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<ProjectSetupBaseline>,
    },
    Unsubscribe,
    RunWorkspaceAction {
        workspace_id: WorkspaceId,
        action_id: String,
    },
    GetWorkbench {
        workspace_id: WorkspaceId,
    },
    WatchWorkbench {
        workspace_id: WorkspaceId,
    },
    UpdateWorkbench {
        workspace_id: WorkspaceId,
        revision: u64,
        document: WorkspaceDocument,
        /// Preserve all settings outside the layout, including revision-zero defaults.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        layout_only: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edit: Option<WorkbenchEdit>,
    },
    SeedLegacyWorkbench {
        workspace_id: WorkspaceId,
        document: WorkspaceDocument,
    },
    ListWidgetTemplates,
    UpdateWidgetTemplates {
        revision: u64,
        templates: Vec<WidgetTemplate>,
    },
    PreviewWorkspaceImport {
        workspace_id: WorkspaceId,
        source: WorkspaceImportSource,
        linked: bool,
    },
    ApplyWorkspaceImport {
        workspace_id: WorkspaceId,
        revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_assignments: Option<Vec<Assignment>>,
        incoming: WorkspaceDocument,
        linked: bool,
        resolutions: std::collections::BTreeMap<String, ConflictChoice>,
    },
    ExportWorkspace {
        workspace_id: WorkspaceId,
    },
    PreviewWorkspaceCreation {
        root_dir: PathBuf,
        source: WorkspaceImportSource,
        linked: bool,
    },
    ApplyWorkspaceCreation {
        preview: WorkspaceCreationPreview,
    },
    CheckWorkspaceRepo {
        workspace_id: WorkspaceId,
    },
    DecodeWidgetTemplate {
        text: String,
    },
    EncodeWidgetTemplate {
        template: WidgetTemplate,
    },
    PreviewWidget {
        workspace_id: WorkspaceId,
        name: String,
        definition: WidgetDefinition,
    },
    GetWidgetResults {
        workspace_id: WorkspaceId,
        refresh: Option<String>,
    },
    InvokeWidgetAction {
        workspace_id: WorkspaceId,
        widget: String,
        action: String,
    },
    ActivateWidget {
        workspace_id: WorkspaceId,
        widget: String,
        revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// Recompute the proposal with the user's choices without applying it.
    ResolveWorkspaceImport {
        workspace_id: WorkspaceId,
        revision: u64,
        incoming: WorkspaceDocument,
        linked: bool,
        resolutions: std::collections::BTreeMap<String, ConflictChoice>,
    },
    GuardedInput {
        pane_id: PaneId,
        expected: AgentState,
        text: String,
        keys: Vec<String>,
    },
    AgentTurn {
        pane_id: PaneId,
        turn: uuid::Uuid,
        acknowledge: bool,
    },
    ReviewMachineCommand(MachineCommand),
    ConfirmMachineCommand {
        challenge: uuid::Uuid,
    },
    ExplainDetection {
        pane_id: PaneId,
    },
    ReloadDetectionRules,
    FetchDetectionRules,
    GetDetectionWindow {
        pane_id: PaneId,
    },
    Job(crate::JobRequest),
    ReviewMachineCommit {
        machine: String,
        workspace: WorkspaceId,
        pane: PaneId,
        revision: String,
        message: String,
    },
    ConfirmMachineCommit {
        challenge: uuid::Uuid,
    },
    ReviewMachineStream(MachineCommand),
    ConfirmMachineStream {
        challenge: uuid::Uuid,
    },
    ReviewForward {
        machine: String,
        local: u16,
        remote: u16,
    },
    ConfirmForward {
        challenge: uuid::Uuid,
    },
}

#[derive(Serialize, Deserialize)]
pub enum ForwardFrame {
    Open(u32),
    Data(u32, #[serde(with = "stream_bytes")] Vec<u8>),
    Eof(u32),
    Close(u32),
    Stop,
    /// Return one of the eight per-direction credits after a successful TCP write.
    Ready(u32),
    /// Session-wide round trip, independent of stream activity and credits.
    Ping(u64),
    Pong(u64),
}

/// Exclusive streams use a MessagePack binary value and a small envelope.
pub const STREAM_CHUNK: usize = 32 * 1024;
pub const STREAM_FRAME_LIMIT: usize = STREAM_CHUNK + 64;

mod stream_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(bytes)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let bytes = <&[u8]>::deserialize(d)?;
        if bytes.is_empty() || bytes.len() > super::STREAM_CHUNK {
            return Err(D::Error::custom("Invalid stream chunk length"));
        }
        Ok(bytes.to_vec())
    }
}

#[derive(Serialize, Deserialize)]
pub enum StreamInput {
    Data(#[serde(with = "stream_bytes")] Vec<u8>),
    Eof,
    Cancel,
}

#[derive(Serialize, Deserialize)]
pub enum StreamOutput {
    /// One initial Data frame is permitted. Wait for this before the next
    /// Data or Eof so a blocked child cannot hide a transport disconnect.
    InputReady,
    Stdout(#[serde(with = "stream_bytes")] Vec<u8>),
    Stderr(#[serde(with = "stream_bytes")] Vec<u8>),
    Exit {
        code: Option<i32>,
        timed_out: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineCommand {
    pub machine: String,
    pub argv: Vec<String>,
    pub timeout_seconds: u32,
    #[serde(default = "default_command_directory")]
    pub directory: String,
}

fn default_command_directory() -> String {
    "/".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum ServerMessage {
    Response {
        id: u64,
        result: Result<ResponsePayload, ProtoError>,
    },
    Event(ServerEvent),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PersistenceHealth {
    Durable,
    TemporarySnapshotRejected,
    NotConfigured,
}

impl PersistenceHealth {
    pub const ALL: [Self; 3] = [
        Self::Durable,
        Self::TemporarySnapshotRejected,
        Self::NotConfigured,
    ];

    /// Shown when the daemon reports no persistence health.
    pub const UNAVAILABLE: &'static str = "Workspace persistence health is unavailable.";

    /// What this health means for the workspace, as diagnostics show it.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Durable => "Workspace changes are saved.",
            Self::TemporarySnapshotRejected => {
                "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon."
            }
            Self::NotConfigured => "Workspace persistence is not configured.",
        }
    }

    /// The description, for the one health that warrants a warning.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::TemporarySnapshotRejected => Some(self.description()),
            Self::Durable | Self::NotConfigured => None,
        }
    }
}

/// Daemon metadata and features negotiated by the Ping RPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PongInfo {
    pub version: String,
    pub vt_backend: String,
    pub isolation_mode: String,
    #[serde(default)]
    pub journal_supported: bool,
    #[serde(default)]
    pub inspect_setup_supported: bool,
    #[serde(default)]
    pub recent_projects_supported: bool,
    #[serde(default)]
    pub project_setup_supported: bool,
    #[serde(default)]
    pub image_preview_supported: bool,
    #[serde(default)]
    pub paste_supported: bool,
    #[serde(default)]
    pub workbench_supported: bool,
    #[serde(default)]
    pub workspace_membership_supported: bool,
    #[serde(default)]
    pub runner_assignment_supported: bool,
    #[serde(default)]
    pub guarded_runner_assignment_supported: bool,
    #[serde(default)]
    pub home_dir: Option<PathBuf>,
    #[serde(default)]
    pub resolved_import_preview_supported: bool,
    #[serde(default)]
    pub agent_launch_metadata_supported: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_pane_fallback_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistence_health: Option<PersistenceHealth>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_board_supported: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_preview_supported: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub close_group_supported: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_target_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_api_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_v2_ids: Vec<String>,
    /// Narrow history pages can use offsets beyond the number of retained rows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bounded_scrollback_offsets_supported: bool,
    /// Dedicated private read receipts are supported, subject to personal authentication.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inbox_reads_supported: bool,
    /// Identity of this daemon process, negotiated on the terminal connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_epoch: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_supported: bool,
    /// Machine ID offered to the authenticated owner over private IPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum ResponsePayload {
    InboxReads(InboxReads),
    ShellAgent {
        pane_id: PaneId,
        generation: uuid::Uuid,
    },
    ObservedTurn {
        turn: uuid::Uuid,
        state: ObservedTurn,
    },
    MachineFile(crate::machine_file::Reply),
    ActionV2(Box<crate::actions_v2::ActionReply>),
    LocalClient(crate::actions_v2::client_local::ClientReply),
    ActionEventsV2(crate::actions_v2::EventPage),
    Action(crate::actions::ActionResult),
    ActionEvents(crate::actions::ActionEventPage),
    AgentBus(crate::agent_bus::Reply),
    AgentPlan(crate::agent_plan::Reply),
    AgentTeam(crate::agent_team::Reply),
    Pong(PongInfo),
    ImagePreview(ImagePreview),
    RecentProjects(Vec<RecentProject>),
    ProjectSetupConflict(ProjectSetupBaseline),
    SetupInspection(SetupInspection),
    Activity(ActivityPage),
    WorkspaceCreated(WorkspaceInfo),
    WorkspaceResolved(WorkspaceInfo),
    Workspaces(Vec<WorkspaceInfo>),
    Worktrees(Vec<GitWorktreeInfo>),
    WorktreePreview(PathBuf),
    WorktreePreviewV2(WorktreeTargetPreview),
    WorktreeProvisioned(crate::actions_v2::ProvisionedWorkspace),
    PaneSpawned(PaneSummary),
    /// An ensure request reused a pane, or found a role the user left closed.
    DefaultPaneExisting(Option<PaneSummary>),
    Snapshot(GridSnapshot),
    ScrollbackRows {
        pane_id: PaneId,
        total_scrollback: usize,
        rows: Vec<GridRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<crate::HistoryPageBounds>,
    },
    ScrollbackAt {
        pane_id: PaneId,
        history_generation: u64,
        total_scrollback: usize,
        offset_from_bottom: Option<usize>,
        rows: Vec<GridRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<crate::HistoryPageBounds>,
    },
    SearchMatches {
        pane_id: PaneId,
        total_scrollback: usize,
        matches: Vec<SearchMatch>,
    },
    FailureTrace(Option<FailureTrace>),
    CloseGroupPreview(Option<CloseGroupPreview>),
    /// Registrations were closed, but terminal process termination was not confirmed.
    CloseGroupWarning(String),
    Ok,
    Workbench(WorkbenchState),
    WorkbenchConflict(WorkbenchState),
    WidgetLibrary(WidgetLibrary),
    WidgetLibraryConflict(WidgetLibrary),
    WorkspaceImportPreview(WorkspaceImportPreview),
    WorkspaceCreationPreview(WorkspaceCreationPreview),
    WorkbenchCreated(WorkspaceInfo),
    WorkbenchToml(String),
    WorkspaceRepoStatus(Option<bool>),
    WidgetTemplate(WidgetTemplate),
    WidgetResult(WidgetResult),
    WidgetResults(Vec<WidgetSnapshot>),
    WidgetAction(WidgetActionResult),
    AgentTurn {
        turn: uuid::Uuid,
        complete: bool,
    },
    MachineCommandReview {
        challenge: uuid::Uuid,
        command: MachineCommand,
    },
    MachineCommandOutput(CommandOutput),
    DetectorReport(String),
    DetectionWindow {
        pane_id: PaneId,
        text: String,
    },
    JobStarted(crate::JobKey),
    JobPage(crate::JobPage),
    MachineCommitReview {
        challenge: uuid::Uuid,
        checkout: PathBuf,
        changes: crate::actions_v2::ChangeSet,
        patches: Vec<(
            String,
            crate::actions_v2::DiffSection,
            crate::actions_v2::FilePreview,
        )>,
    },
    MachineCommitted {
        id: String,
    },
    ForwardReview {
        challenge: uuid::Uuid,
        local: u16,
        remote: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerEvent {
    GridDelta(GridDelta),
    PaneStatusChanged {
        pane_id: PaneId,
        status: PaneStatus,
        cwd: Option<PathBuf>,
    },
    CommandFinished {
        pane_id: PaneId,
        command: Option<String>,
        exit_code: i32,
        has_failure_trace: bool,
    },
    PaneExited {
        pane_id: PaneId,
        exit_code: Option<i32>,
    },
    ResyncRequired {
        pane_id: PaneId,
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
        #[serde(default)]
        git_status: Option<GitWorkspaceStatus>,
        #[serde(default)]
        git_branch: Option<String>,
    },
    ExternalStatusUpdated {
        workspace_id: WorkspaceId,
        status: ExternalStatus,
    },
    ProjectSetupChanged {
        root_dir: PathBuf,
        assignments: Vec<Assignment>,
    },
    WorkspaceMembershipChanged,
    WorkbenchChanged {
        workspace_id: WorkspaceId,
        revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum ProtoError {
    #[error("workspace not found: {0}")]
    WorkspaceNotFound(WorkspaceId),
    #[error("pane not found: {0}")]
    PaneNotFound(PaneId),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("failed to spawn process: {0}")]
    SpawnFailed(String),
    #[error("i/o error: {0}")]
    IoError(String),
    #[error("internal daemon error: {0}")]
    Internal(String),
}

/// Output observed after a guarded write. Independent of explicit acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObservedTurn {
    Pending,
    Complete,
    Blocked,
    Replaced,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_reads_wire_contract() {
        let workspace_id = WorkspaceId::new();
        let credential = InboxCredential("never-log-this".into());
        let receipt = InboxReceipt::Board {
            task_id: uuid::Uuid::new_v4(),
            sequence: 5,
        };
        let request = InboxRead::Mark {
            workspace_id,
            receipt,
        };
        let mut forged = serde_json::to_value(&request).unwrap();
        assert_eq!(forged["action"], "inbox.read.mark");
        forged["user"] = "other".into();
        assert!(serde_json::from_value::<InboxRead>(forged).is_err());
        let message = ClientMessage::InboxRead {
            credential,
            request,
        };
        assert!(!format!("{message:?}").contains("never-log-this"));
        let bytes = rmp_serde::to_vec_named(&message).unwrap();
        assert_eq!(
            rmp_serde::from_slice::<ClientMessage>(&bytes).unwrap(),
            message
        );
        let reply = InboxReads {
            revision: 1,
            receipts: vec![receipt],
        };
        assert_eq!(
            serde_json::to_value(reply).unwrap(),
            serde_json::json!({"revision":1,"receipts":[receipt]})
        );
    }

    #[test]
    fn terminal_cells_decode_in_both_messagepack_forms() {
        use crate::{Cell, CellFlags, Color};
        #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
        struct PreviousCell {
            text: String,
            fg: Color,
            bg: Color,
            flags: CellFlags,
            width: u8,
        }
        let named = PreviousCell {
            text: "界".into(),
            fg: Color::Rgb(224, 172, 245),
            bg: Color::Indexed(9),
            flags: CellFlags::BOLD,
            width: 2,
        };
        let before = rmp_serde::to_vec_named(&named).unwrap();
        let cell: Cell = rmp_serde::from_slice(&before).unwrap();
        let after = rmp_serde::to_vec_named(&cell).unwrap();
        assert_eq!(
            rmp_serde::from_slice::<PreviousCell>(&after).unwrap(),
            named
        );
        assert!(after.len() < before.len());
        assert_eq!(
            serde_json::to_value(named).unwrap(),
            serde_json::to_value(cell).unwrap()
        );
    }

    #[test]
    fn widget_snapshot_revisions_are_optional_on_the_wire() {
        use crate::workbench::{WidgetResult, WidgetSnapshot};
        #[derive(Debug, Serialize, Deserialize)]
        struct PreviousSnapshot {
            id: String,
            result: WidgetResult,
        }
        let mut snapshot = WidgetSnapshot {
            id: "fixture".into(),
            result: WidgetResult {
                label: "Ready".into(),
                level: crate::StatusLevel::Ok,
                details: Vec::new(),
                element_values: Default::default(),
                observed_keys: Default::default(),
            },
            workbench_revision: Some(5),
        };
        let bytes = rmp_serde::to_vec_named(&snapshot).unwrap();
        let previous: PreviousSnapshot = rmp_serde::from_slice(&bytes).unwrap();
        snapshot.workbench_revision = None;
        let bytes = rmp_serde::to_vec_named(&previous).unwrap();
        assert_eq!(
            rmp_serde::from_slice::<WidgetSnapshot>(&bytes).unwrap(),
            snapshot
        );
    }

    #[test]
    fn named_pong_matches_the_previous_wire_variant() {
        #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
        enum PreviousPayload {
            Pong {
                version: String,
                vt_backend: String,
                isolation_mode: String,
                #[serde(default)]
                journal_supported: bool,
                #[serde(default)]
                inspect_setup_supported: bool,
                #[serde(default)]
                recent_projects_supported: bool,
                #[serde(default)]
                project_setup_supported: bool,
                #[serde(default)]
                image_preview_supported: bool,
                #[serde(default)]
                paste_supported: bool,
                #[serde(default)]
                workbench_supported: bool,
                #[serde(default)]
                workspace_membership_supported: bool,
                #[serde(default)]
                runner_assignment_supported: bool,
                #[serde(default)]
                guarded_runner_assignment_supported: bool,
                #[serde(default)]
                home_dir: Option<PathBuf>,
                #[serde(default)]
                resolved_import_preview_supported: bool,
                #[serde(default)]
                agent_launch_metadata_supported: bool,
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                default_pane_fallback_supported: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                persistence_health: Option<PersistenceHealth>,
            },
        }
        for advertised in [false, true] {
            let old = PreviousPayload::Pong {
                version: "0.0.23".into(),
                vt_backend: "builtin".into(),
                isolation_mode: "local".into(),
                journal_supported: advertised,
                inspect_setup_supported: true,
                recent_projects_supported: advertised,
                project_setup_supported: true,
                image_preview_supported: advertised,
                paste_supported: true,
                workbench_supported: advertised,
                workspace_membership_supported: true,
                runner_assignment_supported: advertised,
                guarded_runner_assignment_supported: true,
                home_dir: advertised.then(|| PathBuf::from("fixture-home")),
                resolved_import_preview_supported: advertised,
                agent_launch_metadata_supported: true,
                default_pane_fallback_supported: advertised,
                persistence_health: advertised.then_some(PersistenceHealth::Durable),
            };

            let old_bytes = rmp_serde::to_vec_named(&old).unwrap();
            let current: ResponsePayload = rmp_serde::from_slice(&old_bytes).unwrap();
            let ResponsePayload::Pong(info) = &current else {
                panic!("expected Pong");
            };
            assert_eq!(info.journal_supported, advertised);
            assert_eq!(info.default_pane_fallback_supported, advertised);
            assert!(!info.bounded_scrollback_offsets_supported);
            let current_bytes = rmp_serde::to_vec_named(&current).unwrap();
            assert_eq!(current_bytes, old_bytes);
            assert_eq!(
                rmp_serde::from_slice::<PreviousPayload>(&current_bytes).unwrap(),
                old
            );
        }
    }

    #[test]
    fn pong_without_new_fields_decodes_with_defaults() {
        #[derive(Serialize)]
        enum OldPayload {
            Pong {
                version: String,
                vt_backend: String,
                isolation_mode: String,
            },
        }
        let bytes = rmp_serde::to_vec_named(&OldPayload::Pong {
            version: "0.0.1".into(),
            vt_backend: "vt".into(),
            isolation_mode: "none".into(),
        })
        .unwrap();
        let decoded: ResponsePayload = rmp_serde::from_slice(&bytes).unwrap();
        match decoded {
            ResponsePayload::Pong(PongInfo {
                recent_projects_supported,
                project_setup_supported,
                paste_supported,
                workspace_membership_supported,
                runner_assignment_supported,
                resolved_import_preview_supported,
                agent_launch_metadata_supported,
                default_pane_fallback_supported,
                persistence_health,
                home_dir,
                ..
            }) => {
                assert!(!recent_projects_supported);
                assert!(!project_setup_supported);
                assert!(!paste_supported);
                assert!(!workspace_membership_supported);
                assert!(!runner_assignment_supported);
                assert!(!resolved_import_preview_supported);
                assert!(!agent_launch_metadata_supported);
                assert!(!default_pane_fallback_supported);
                assert_eq!(home_dir, None);
                assert_eq!(persistence_health, None);
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    #[test]
    fn subscribe_without_opt_in_defaults_to_no_project_events() {
        #[derive(Serialize)]
        enum OldMessage {
            Subscribe { pane_ids: Option<Vec<PaneId>> },
        }
        let bytes = rmp_serde::to_vec_named(&OldMessage::Subscribe { pane_ids: None }).unwrap();
        let decoded: ClientMessage = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(
            decoded,
            ClientMessage::Subscribe {
                pane_ids: None,
                project_setup_events: false,
            }
        );
    }

    #[test]
    fn workspace_info_without_setup_decodes() {
        #[derive(Serialize)]
        #[serde(rename = "WorkspaceInfo")]
        struct WithoutSetup {
            id: WorkspaceId,
            name: String,
            root_dir: PathBuf,
            slot_index: u16,
            injected_env: HashMap<String, String>,
            panes: Vec<PaneSummary>,
        }
        let stripped = rmp_serde::to_vec_named(&WithoutSetup {
            id: WorkspaceId::new(),
            name: "w".into(),
            root_dir: PathBuf::from("/tmp/w"),
            slot_index: 0,
            injected_env: HashMap::new(),
            panes: Vec::new(),
        })
        .unwrap();
        let decoded: WorkspaceInfo = rmp_serde::from_slice(&stripped).unwrap();
        assert_eq!(decoded.setup, None);
    }

    #[test]
    fn assignment_round_trips() {
        let assignment = Assignment {
            id: "setup-runner".into(),
            name: "Setup".into(),
            role: PaneRole::Runner,
            argv: vec!["make".into(), "test".into()],
        };
        let bytes = rmp_serde::to_vec_named(&assignment).unwrap();
        let decoded: Assignment = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(decoded, assignment);
    }
}
