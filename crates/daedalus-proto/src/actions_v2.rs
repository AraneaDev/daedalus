//! Additive action protocol. The v1 RPC and HTTP representations remain stable.

use crate::{
    Assignment, GridDelta, GridSnapshot, PaneId, PaneRole, PaneSummary, ProjectSetupBaseline,
    ProtoError, ResponsePayload, WorkspaceId,
    actions::{ActionOrigin, PaneProvisionOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
mod agent_bus;
pub mod client_local;
mod openrpc;
pub use openrpc::openrpc;
mod schema;
use crate::{
    ActivityCursor, AgentState, StatusLevel,
    agent_bus::{ApprovalMode, Outcome},
    agent_plan,
    agent_team::{AgentClient, AgentSpec, TeamShape},
    workbench::{
        ConflictChoice, WidgetDefinition, WidgetInstance, WidgetTemplate, WorkspaceCreationPreview,
        WorkspaceDocument, WorkspaceImportSource,
    },
};
use client_local::{ClientSession, DocumentKind, Receipt, Status};
use schema::Shape;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use uuid::Uuid;

pub const VERSION: u32 = 2;
pub const MAX_TERMINAL_GRID_CELLS: u32 = crate::terminal_grid::MAX_TERMINAL_GRID_CELLS as u32;

/// Normalize zero dimensions and enforce the total visible-cell limit.
pub fn terminal_grid_dimensions(cols: u16, rows: u16) -> Result<(u16, u16), ProtoError> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    if u32::from(cols) * u32::from(rows) > MAX_TERMINAL_GRID_CELLS {
        return Err(ProtoError::InvalidRequest(format!(
            "Terminal dimensions are limited to {MAX_TERMINAL_GRID_CELLS} visible cells."
        )));
    }
    Ok((cols, rows))
}

/// Checks a JSON reply against the output shape advertised by the v2 catalog.
pub fn reply_matches_schema(schema: &serde_json::Value, reply: &serde_json::Value) -> bool {
    schema["type"] == "object" && schema::accepts_reply(schema, reply)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionCall {
    pub request_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub request: ActionRequest,
}

impl ActionCall {
    /// Decode JSON with the published schema's strict nested object boundaries.
    pub fn from_json(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let call: Self = serde_json::from_slice(bytes)?;
        let value = serde_json::from_slice(bytes)?;
        let definition = definitions()
            .iter()
            .find(|entry| entry.id == call.request.id());
        if !definition.is_some_and(|entry| schema::accepts(&entry.input_schema, &value))
            || (call.request.kind().is_client_local()
                && !(call.session_id.is_some_and(|id| !id.is_nil())
                    && call.request_id.is_some_and(|id| !id.is_nil())))
        {
            return Err(serde::de::Error::custom(
                "Input does not match the v2 action schema.",
            ));
        }
        if let ActionRequest::LaunchAssignment { cols, rows, .. }
        | ActionRequest::LaunchRunner { cols, rows, .. } = &call.request
        {
            terminal_grid_dimensions(*cols, *rows).map_err(serde::de::Error::custom)?;
        }
        Ok(call)
    }
}

/// Keep the serialized discriminant, advertised ID and mutation classification together.
macro_rules! define_actions {
    (@shape $field_type:ty) => { <$field_type>::shape() };
    (@shape $field_type:ty => $field_shape:path) => { $field_shape() };
    ($( $variant:ident $({ $( $(#[$attr:meta])* $field:ident : $field_type:ty $(=> $field_shape:path)? ),* $(,)? })? => $id:literal, $mutates:literal; )*) => {
        #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "action", deny_unknown_fields)]
        pub enum ActionRequest {
            $(#[serde(rename = $id)] $variant $({ $( $(#[$attr])* $field : $field_type ),* })?,)*
        }

        /// Identity of a v2 action independent of its request fields.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum ActionKind {
            $($variant,)*
        }

        impl std::fmt::Debug for ActionRequest {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                if self.kind().is_client_local() || matches!(self.kind(), ActionKind::ClientRequestStatus | ActionKind::AgentPlanApply | ActionKind::TerminalPasteImage) {
                    return formatter.debug_struct("ActionRequest").field("action", &self.id()).finish_non_exhaustive();
                }
                match self {
                    $(Self::$variant $({ $( $field, )* })? =>
                        formatter.debug_struct(stringify!($variant))
                            $($(.field(stringify!($field), $field))*)?
                            .finish(),)*
                }
            }
        }

        pub const fn action_ids() -> &'static [&'static str] {
            &[$($id),*]
        }

        pub fn catalog() -> Vec<crate::actions::ActionDefinition> {
            definitions().to_vec()
        }

        fn definitions() -> &'static [crate::actions::ActionDefinition] {
            static DEFINITIONS: std::sync::OnceLock<Vec<crate::actions::ActionDefinition>> = std::sync::OnceLock::new();
            DEFINITIONS.get_or_init(|| vec![$({
                let mut properties = serde_json::Map::new();
                properties.insert("action".into(), json!({"const": $id}));
                let required = [
                    Some("action".into()),
                    $($((!<$field_type>::OPTIONAL).then(|| stringify!($field).into()),)*)?
                ].into_iter().flatten().collect();
                $($(properties.insert(stringify!($field).into(), define_actions!(@shape $field_type $(=> $field_shape)?));)*)?
                schema::definition(ActionKind::$variant, schema::object(properties.into(), required))
            }),*])
        }

        impl ActionRequest {
            pub const fn kind(&self) -> ActionKind {
                match self {
                    $(Self::$variant $({ $( $field: _, )* })? => ActionKind::$variant,)*
                }
            }

            pub const fn id(&self) -> &'static str {
                self.kind().id()
            }

            pub const fn mutates(&self) -> bool {
                self.kind().mutates()
            }
        }

        impl ActionKind {
            pub fn from_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub const fn id(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)*
                }
            }

            pub const fn mutates(self) -> bool {
                match self {
                    $(Self::$variant => $mutates,)*
                }
            }
        }
    };
}

define_actions! {
    WorkspaceList {} => "workspace.list", false;
    WorkspaceState { workspace_id: WorkspaceId } => "workspace.state", false;
    InspectWorkspace { workspace_id: WorkspaceId } => "workspace.inspect", false;
    CreateWorkspaceOnly { name: String, root_dir: PathBuf, env: HashMap<String, String> } => "workspace.create", true;
    ListClientSessions {} => "client.sessions.list", false;
    ClientRequestStatus { receipt: Receipt } => "client.request.status", false;
    NotificationShow { event_id: String, title: String, body: String, corner: Option<String>, sound: Option<bool> } => "notification.show", true;
    FeedbackDraft { origin: String, text: String } => "feedback.draft", true;
    PaneView { workspace_id: WorkspaceId, pane_id: PaneId, revision: u64, zoom: Option<bool> } => "pane.view", true;
    ClipboardReadText {} => "clipboard.read_text", true;
    ClipboardWriteText { text: String } => "clipboard.write_text", true;
    PickOpen { kind: DocumentKind } => "file.pick_open", true;
    PickSave { kind: DocumentKind, basename: String, text: String } => "file.pick_save", true;
    OpenUrl { url: String } => "app.open_url", true;
    OpenEditor { path: PathBuf, line: Option<u32>, column: Option<u32> } => "app.open_editor", true;
    InspectSession {} => "session.inspect", false;
    CreateWorkspace { name: String, root_dir: PathBuf, options: PaneProvisionOptions, env: Option<HashMap<String, String>> } => "workspace.create_and_provision", true;
    CreateManualWorkspace { name: String, root_dir: PathBuf } => "workspace.create_manual", true;
    ProvisionWorkspace { workspace_id: WorkspaceId, options: PaneProvisionOptions } => "workspace.provision", true;
    RecentProjects {} => "workspace.recent", false;
    CloseWorkspace { workspace_id: WorkspaceId, compose_down: bool, remove_worktree: bool, force_remove_worktree: bool, remove_clean_team_worktrees: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reviewed_team_worktrees: Option<Vec<crate::agent_team::ReviewedWorktree>>
    } => "workspace.close", true;
    StopWorkspace { workspace_id: WorkspaceId } => "workspace.stop", true;
    StartWorkspace { workspace_id: WorkspaceId, options: PaneProvisionOptions } => "workspace.start", true;
    SetProjectOrder { repositories: Vec<PathBuf> } => "workspace.set_project_order", true;
    DiscoverWorktrees { repo_dir: PathBuf } => "worktree.list", false;
    CreateWorktree { repo_dir: PathBuf, branch: String, intent: BranchIntent, options: PaneProvisionOptions } => "worktree.create", true;
    InspectSetup { root_dir: PathBuf, executables: Vec<String> } => "setup.inspect", false;
    SaveAndLaunch { workspace_id: WorkspaceId, expected: ProjectSetupBaseline, assignments: Vec<Assignment>, launch: Vec<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "setup.save_and_launch", true;
    LaunchReviewed { workspace_id: WorkspaceId, expected: ProjectSetupBaseline, launch: Vec<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "setup.launch_reviewed", true;
    LaunchAssignment { workspace_id: WorkspaceId, expected: Assignment, cols: u16, rows: u16 } => "setup.launch_assignment", true;
    LaunchRunner { workspace_id: WorkspaceId, expected: Assignment, cols: u16, rows: u16 } => "setup.launch_runner", true;
    Install { workspace_id: WorkspaceId, argv: Vec<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "setup.install", true;
    SpawnPane { workspace_id: WorkspaceId, role: PaneRole, command: Option<Vec<String>>, shell: Option<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows, env: HashMap<String,String> } => "terminal.spawn", true;
    ReplaceAgent { workspace_id: WorkspaceId, old_pane_id: Option<PaneId>, command: Option<Vec<String>>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "terminal.replace_agent", true;
    ClosePane { pane_id: PaneId } => "terminal.close", true;
    RecoveryList { workspace_id: WorkspaceId } => "recovery.list", false;
    RecoveryGroup { workspace_id: WorkspaceId, selected: Vec<PaneId>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "recovery.group", true;
    RecoveryOpen { workspace_id: WorkspaceId, pane_id: PaneId, resume: bool, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "recovery.open", true;
    RecoveryDiscard { workspace_id: WorkspaceId, pane_id: PaneId } => "recovery.discard", true;
    RecoveryHistory { workspace_id: WorkspaceId, enabled: bool } => "recovery.history", true;
    RecoveryClear { workspace_id: WorkspaceId } => "recovery.clear", true;
    AutomationSaved { workspace_id: WorkspaceId } => "automation.saved", false;
    AutomationStatus { workspace_id: WorkspaceId } => "automation.status", false;
    AutomationRule { workspace_id: WorkspaceId, rule: AutomationRule } => "automation.rule", true;
    AutomationLifetime { workspace_id: WorkspaceId, helper: PaneId, stop_with_parent: bool } => "automation.lifetime", true;
    TerminalPlacePane { workspace_id: WorkspaceId, pane_id: PaneId, revision: u64, destination: crate::task_tree::PaneDestination } => "terminal.place_pane", true;
    TerminalMovePane { workspace_id: WorkspaceId, pane_id: PaneId, revision: u64, destination: WorkspaceId, destination_revision: u64 } => "terminal.move_pane", true;
    TerminalRecords { workspace_id: WorkspaceId } => "terminal.records", false;
    TerminalSaveRecords { workspace_id: WorkspaceId, revision: u64, pane_id: PaneId, labels: Option<Vec<String>>, kept: Option<bool>, remove: bool } => "terminal.save_records", true;
    TerminalTaskTrees { workspace_id: WorkspaceId } => "terminal.task_trees", false;
    TerminalSaveTaskTrees { workspace_id: WorkspaceId, layout: crate::task_tree::TaskLayout } => "terminal.save_task_trees", true;
    TerminalTasks { workspace_id: WorkspaceId } => "terminal.tasks", false;
    TerminalSaveTasks { workspace_id: WorkspaceId, tasks: TerminalTasks } => "terminal.save_tasks", true;
    TerminalNewShell { workspace_id: WorkspaceId, sibling: Option<PaneId>, cwd: Option<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "terminal.new_shell", true;
    TerminalPasteImage { workspace_id: WorkspaceId, pane_id: PaneId, png: String } => "terminal.paste_image", true;
    TerminalSetPinned { workspace_id: WorkspaceId, pane_id: PaneId, pinned: bool } => "terminal.set_pinned", true;
    TerminalInput { pane_id: PaneId, text: String, submit: bool } => "terminal.input", true;
    TerminalBytes { pane_id: PaneId, data: Vec<u8> } => "terminal.send_bytes", true;
    TerminalPaste { pane_id: PaneId, text: String } => "terminal.paste", true;
    TerminalResize { pane_id: PaneId, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "terminal.resize", true;
    TakeResizeOwnership { pane_id: PaneId } => "terminal.take_resize_ownership", true;
    TerminalSnapshot { pane_id: PaneId } => "terminal.snapshot", false;
    TerminalUpdates { pane_id: PaneId, after: Option<u64> } => "terminal.updates", false;
    TerminalScrollback { pane_id: PaneId, offset_from_bottom: usize, count: usize } => "terminal.scrollback", false;
    TerminalScrollbackAt { pane_id: PaneId, abs_row: u64, history_generation: u64, count: usize } => "terminal.scrollback_at", false;
    SearchPane { pane_id: PaneId, query: String, case_sensitive: bool } => "terminal.search", false;
    FailureTrace { pane_id: PaneId } => "terminal.failure_trace", false;
    ForwardFailure { runner_pane_id: PaneId, agent_pane_id: PaneId } => "terminal.forward_failure", true;
    ListFiles { workspace_id: WorkspaceId, pane_id: PaneId, relative: Option<String>, offset: usize } => "files.list", false;
    PreviewFile { workspace_id: WorkspaceId, pane_id: PaneId, relative: String } => "files.preview", false;
    ListChanges { workspace_id: WorkspaceId, pane_id: PaneId } => "changes.list", false;
    CommitAll { workspace_id: WorkspaceId, pane_id: PaneId, revision: String, message: String, confirmed: bool } => "changes.commit_all", true;
    PreviewDiff { workspace_id: WorkspaceId, pane_id: PaneId, revision: String, path: String, section: DiffSection } => "changes.diff", false;
    PreviewImage { workspace_id: WorkspaceId, path: String } => "terminal.preview_image", false;
    RunWorkspaceAction { workspace_id: WorkspaceId, action_id: String } => "workspace.run_manifest_action", true;
    GetSettings { workspace_id: WorkspaceId } => "settings.get", false;
    UpdateSettings { workspace_id: WorkspaceId, revision: u64, document: WorkspaceDocument, scope: Option<SettingsScope> } => "settings.update", true;
    WidgetCreate { workspace_id: WorkspaceId, revision: u64, widget: WidgetInstance } => "widget.create", true;
    WidgetUpdate { workspace_id: WorkspaceId, revision: u64, widget: WidgetInstance } => "widget.update", true;
    WidgetDuplicate { workspace_id: WorkspaceId, revision: u64, widget_id: String, new_id: String } => "widget.duplicate", true;
    WidgetRemove { workspace_id: WorkspaceId, revision: u64, widget_id: String } => "widget.remove", true;
    WidgetMove { workspace_id: WorkspaceId, revision: u64, widget_id: String, position: usize } => "widget.move", true;
    WidgetPin { workspace_id: WorkspaceId, revision: u64, widget_id: String, pinned: bool } => "widget.pin", true;
    WidgetPreview { workspace_id: WorkspaceId, name: String, definition: WidgetDefinition } => "widget.preview", false;
    WidgetResults { workspace_id: WorkspaceId } => "widget.results", false;
    WidgetRefresh { workspace_id: WorkspaceId, widget: String } => "widget.refresh", true;
    WidgetInvoke { workspace_id: WorkspaceId, widget: String, revision: u64, action_id: String } => "widget.invoke", true;
    WidgetActivate { workspace_id: WorkspaceId, widget: String, revision: u64, action_id: Option<String>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "widget.activate", true;
    ListTemplates {} => "widget.template.list", false;
    UpdateTemplates { revision: u64, templates: Vec<WidgetTemplate> } => "widget.template.update", true;
    DecodeTemplate { text: String } => "widget.template.decode", false;
    EncodeTemplate { template: WidgetTemplate } => "widget.template.encode", false;
    PreviewImport { workspace_id: WorkspaceId, source: WorkspaceImportSource, linked: bool } => "sharing.preview_import", false;
    ResolveImport { workspace_id: WorkspaceId, revision: u64, incoming: WorkspaceDocument, linked: bool, resolutions: BTreeMap<String, ConflictChoice> } => "sharing.resolve_import", false;
    ApplyImport { workspace_id: WorkspaceId, revision: u64, expected_assignments: Vec<Assignment>, incoming: WorkspaceDocument, linked: bool, resolutions: BTreeMap<String, ConflictChoice> } => "sharing.apply_import", true;
    ExportWorkspace { workspace_id: WorkspaceId } => "sharing.export", false;
    PreviewCreation { root_dir: PathBuf, source: WorkspaceImportSource, linked: bool } => "sharing.preview_creation", false;
    ApplyCreation { preview: WorkspaceCreationPreview } => "sharing.apply_creation", true;
    RepoStatus { workspace_id: WorkspaceId } => "sharing.repo_status", false;
    AgentJoin { workspace_id: WorkspaceId, name: String, pane: PaneId, model: Option<String>, client: Option<String>, deliver_brief: Option<bool> } => "agent.join", true;
    AgentLeave { workspace_id: WorkspaceId, name: String } => "agent.leave", true;
    AgentSelectOrchestrator { workspace_id: WorkspaceId, name: String } => "agent.select_orchestrator", true;
    AgentList { workspace_id: WorkspaceId } => "agent.list", false;
    AgentBoard { workspace_id: WorkspaceId } => "agent.board", false;
    AgentPlanGet { workspace_id: WorkspaceId } => "agent.plan.get", false;
    AgentPlanApply { workspace_id: WorkspaceId, command: agent_plan::Command } => "agent.plan.apply", true;
    AgentSetApprovalMode { workspace_id: WorkspaceId, mode: ApprovalMode } => "agent.set_approval_mode", true;
    AgentDispatch { workspace_id: WorkspaceId, from: String, to: String, goal: String, done_when: String, artifacts: Vec<String> } => "agent.dispatch", true;
    AgentDispatchChecked { workspace_id: WorkspaceId, from: String, to: String, goal: String, done_when: String, artifacts: Vec<String>, expected_mode: ApprovalMode } => "agent.dispatch_checked", true;
    AgentApprove { workspace_id: WorkspaceId, task: Uuid } => "agent.approve", true;
    AgentReject { workspace_id: WorkspaceId, task: Uuid } => "agent.reject", true;
    AgentClaim { workspace_id: WorkspaceId, name: String } => "agent.claim", true;
    AgentFinish { workspace_id: WorkspaceId, name: String, task: Uuid, outcome: Outcome, result: String } => "agent.finish", true;
    AgentCancel { workspace_id: WorkspaceId, from: String, task: Uuid } => "agent.cancel", true;
    AgentSend { workspace_id: WorkspaceId, from: String, to: String, text: String } => "agent.send", true;
    AgentPeekInbox { workspace_id: WorkspaceId, pane: PaneId } => "agent.peek_inbox", false;
    AgentInbox { workspace_id: WorkspaceId, name: String, after: u64 } => "agent.inbox", false;
    AgentTimeline { workspace_id: WorkspaceId, after: u64 } => "agent.timeline", false;
    AgentSetNudges { workspace_id: WorkspaceId, name: String, enabled: bool } => "agent.set_nudges", true;
    AgentReadInbox { workspace_id: WorkspaceId, name: String } => "agent.read_inbox", true;
    TeamStart { workspace_id: WorkspaceId, name: String, agents: Vec<AgentSpec>, goal: Option<String>, extra_agents: u8, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "team.start", true;
    TeamStop { workspace_id: WorkspaceId } => "team.stop", true;
    AgentStart { workspace_id: WorkspaceId, agents: Vec<AgentSpec>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "agent.start", true;
    AgentRequest { workspace_id: WorkspaceId, from: String, role: String, client: AgentClient, model: Option<String>, reason: String } => "agent.request", true;
    AgentRequestStart { workspace_id: WorkspaceId, request: Uuid, agent: Option<AgentSpec>, cols: u16 => schema::terminal_cols, rows: u16 => schema::terminal_rows } => "agent.request.start", true;
    AgentRequestDecline { workspace_id: WorkspaceId, request: Uuid, reason: Option<String> } => "agent.request.decline", true;
    TeamWorktrees { workspace_id: WorkspaceId } => "team.worktrees", false;
    TeamWorktreeRemove { workspace_id: WorkspaceId, path: PathBuf, confirmed_changes: Vec<String>, close_agent: bool, delete_branch: bool, confirm_unmerged: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reviewed_worktree: Option<crate::agent_team::ReviewedWorktree>
    } => "team.worktree.remove", true;
    TeamWorktreeRemoveClean { workspace_id: WorkspaceId } => "team.worktree.remove_clean", true;
    TeamShapes {} => "team.shapes", false;
    TeamShapeSave { shape: TeamShape } => "team.shape.save", true;
    TeamShapeDelete { name: String } => "team.shape.delete", true;
    PublishStatus { workspace_id: WorkspaceId, source: String, level: StatusLevel, label: String, detail: Option<String> } => "status.publish", true;
    ClearStatus { workspace_id: WorkspaceId, source: Option<String> } => "status.clear", true;
    SetAgentStatus { pane_id: PaneId, state: AgentState } => "status.set_agent", true;
    ReadActivity { workspace_id: WorkspaceId, after: Option<ActivityCursor> } => "workspace.activity", false;
}

impl ActionKind {
    pub const fn is_client_local(self) -> bool {
        matches!(
            self,
            Self::ClipboardReadText
                | Self::ClipboardWriteText
                | Self::PickOpen
                | Self::PickSave
                | Self::OpenUrl
                | Self::OpenEditor
                | Self::PaneView
                | Self::NotificationShow
                | Self::FeedbackDraft
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsScope {
    Layout,
    PaneWidgets,
    Widgets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchIntent {
    Create,
    Existing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventCursor {
    pub epoch: Uuid,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEvent {
    pub cursor: EventCursor,
    pub workspace_id: Option<WorkspaceId>,
    pub action: String,
    pub origin: ActionOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPage {
    pub cursor: EventCursor,
    pub gap: bool,
    pub events: Vec<ActionEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionReply {
    pub result: ActionValue,
    pub cursor: EventCursor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ActionValue {
    Rpc(Box<ResponsePayload>),
    Workspace(Box<WorkspaceInspection>),
    Session(SessionInspection),
    ClientSessions(Vec<ClientSession>),
    ClientReceipt(Receipt),
    ClientStatus(Status),
    Provisioned(ProvisionedWorkspace),
    Setup(SetupLaunch),
    Recovery(RecoveryState),
    Recovered(Vec<RecoveryOutcome>),
    Records(TerminalRecords),
    Tasks(TerminalTasks),
    Files(FilePage),
    Changes(ChangeSet),
    Committed(String),
    FilePreview(FilePreview),
    PanePlaced { workspace_id: WorkspaceId },
    TaskTrees(crate::task_tree::TaskLayout),
    Automation(AutomationState),
    Terminal(TerminalUpdate),
    ResizeOwner { owner: Option<Uuid> },
    Forwarded { exit_code: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePage {
    /// Workspace-relative path. The empty string is the workspace root.
    pub relative: String,
    pub fallback: bool,
    pub entries: Vec<FileEntry>,
    pub next_offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePreview {
    /// Binary content is never sent.
    pub text: Option<String>,
    pub truncated: bool,
    pub size: u64,
}

/// Recovery data is returned only on explicit request, outside shared settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryState {
    /// Read-only history indexed by the replacement pane ID. Absent on older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened: Option<BTreeMap<String, String>>,
    pub history_enabled: bool,
    pub entries: Vec<RecoveryEntry>,
    /// Older daemons only support individual offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Box<TerminalTasks>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryOutcome {
    pub pane_id: PaneId,
    pub pane: Option<PaneSummary>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryEntry {
    /// Identifies a previous terminal. A successful restore creates a new pane ID.
    pub pane_id: PaneId,
    pub role: PaneRole,
    pub name: String,
    pub cwd: String,
    pub available: bool,
    pub history: String,
    /// Descriptive label only. Clients cannot supply a command or session identifier.
    pub resume: Option<String>,
}

/// Only user-entered aliases and labels accompany the daemon's exit metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalRecords {
    pub revision: u64,
    pub labels: BTreeMap<String, Vec<String>>,
    pub finished: Vec<FinishedTerminal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishedTerminal {
    pub pane_id: PaneId,
    pub role: PaneRole,
    pub code: Option<i32>,
    pub alias: Option<String>,
    pub labels: Vec<String>,
    pub kept: bool,
}

/// Shared terminal organization. Selected tab, focus and zoom belong to a viewer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalTasks {
    pub revision: u64,
    pub tabs: Vec<TerminalTask>,
    pub parked: Vec<PaneId>,
    /// Display names keyed by the canonical pane UUID.
    pub names: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalTask {
    pub id: Uuid,
    pub name: String,
    pub panes: Vec<PaneId>,
    /// Stack panes from top to bottom when true, left to right otherwise.
    pub vertical: bool,
    /// First pane's percentage of the split axis.
    pub ratio: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedScope {
    pub provider: Option<String>,
    pub condition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedScope>,
    pub id: uuid::Uuid,
    pub source: PaneId,
    pub trigger: String,
    pub action: String,
    pub target: Option<PaneId>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationReport {
    pub rule: uuid::Uuid,
    pub at_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelperLink {
    pub parent: PaneId,
    pub parent_name: String,
    pub helper: PaneId,
    pub name: String,
    pub stop_with_parent: bool,
    pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationState {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saving_available: bool,
    pub rules: Vec<AutomationRule>,
    pub reports: Vec<AutomationReport>,
    pub helpers: Vec<HelperLink>,
}

impl From<ResponsePayload> for ActionValue {
    fn from(value: ResponsePayload) -> Self {
        Self::Rpc(Box::new(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionedWorkspace {
    pub workspace_id: WorkspaceId,
    pub outcomes: Vec<crate::actions::PaneProvisionOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupLaunch {
    pub committed: bool,
    pub baseline: ProjectSetupBaseline,
    pub outcomes: Vec<AssignmentOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignmentOutcome {
    pub assignment_id: String,
    pub role: PaneRole,
    pub pane: Option<PaneSummary>,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalUpdate {
    pub snapshot: Option<GridSnapshot>,
    pub deltas: Vec<GridDelta>,
    pub resize_owner: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInspection {
    pub workspace: crate::WorkspaceInfo,
    pub workbench_revision: u64,
    pub board: BoardSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardSummary {
    pub orchestrator: Option<String>,
    pub approval_mode: crate::agent_bus::ApprovalMode,
    pub participants: usize,
    pub proposals: usize,
    pub tasks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInspection {
    pub session_id: Uuid,
    pub origin: ActionOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistence_health: Option<crate::PersistenceHealth>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub relative: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub revision: String,
    pub entries: Vec<ChangedPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedPath {
    pub conflicted: bool,
    pub path: String,
    pub old_path: Option<String>,
    pub index: String,
    pub worktree: String,
    pub staged: Option<LineCounts>,
    pub unstaged: Option<LineCounts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineCounts {
    pub added: u64,
    pub deleted: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSection {
    Staged,
    Unstaged,
    Untracked,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_workspace_review_is_optional_and_strict() {
        let mut call = json!({
            "request_id": Uuid::new_v4(),
            "request": {
                "action": "workspace.close", "workspace_id": WorkspaceId::new(),
                "compose_down": false, "remove_worktree": false, "force_remove_worktree": false,
                "remove_clean_team_worktrees": true
            }
        });
        let decode =
            |call: &serde_json::Value| ActionCall::from_json(&serde_json::to_vec(call).unwrap());
        let legacy = serde_json::to_value(decode(&call).unwrap()).unwrap();
        assert_eq!(legacy["request"], call["request"]);
        call["request"]["reviewed_team_worktrees"] = json!([]);
        assert!(
            matches!(decode(&call).unwrap().request, ActionRequest::CloseWorkspace {
            reviewed_team_worktrees: Some(rows), ..
        } if rows.is_empty())
        );
        call["request"]["reviewed_team_worktrees"] = json!([{
            "agent": "builder", "path": "/w", "branch": "team/builder",
            "base_branch": "main", "created_at_ms": 42
        }]);
        assert_eq!(
            serde_json::to_value(decode(&call).unwrap()).unwrap()["request"],
            call["request"]
        );
        call["request"]["reviewed_team_worktrees"][0]["force"] = json!(true);
        assert!(decode(&call).is_err());
    }

    fn reply_schema(id: &str) -> &serde_json::Value {
        &definitions()
            .iter()
            .find(|action| action.id == id)
            .unwrap()
            .output_schema
    }

    fn wire_reply(result: ActionValue) -> serde_json::Value {
        serde_json::to_value(ActionReply {
            result,
            cursor: EventCursor {
                epoch: Uuid::new_v4(),
                sequence: 1,
            },
        })
        .unwrap()
    }

    #[test]
    fn recovery_schema_validates_history_and_optional_resume_label() {
        let schema = reply_schema("recovery.list");
        let mut reply = wire_reply(ActionValue::Recovery(RecoveryState {
            reopened: None,
            tasks: None,
            history_enabled: true,
            entries: vec![RecoveryEntry {
                pane_id: PaneId::new(),
                role: PaneRole::Agent,
                name: "Review".into(),
                cwd: "/project".into(),
                available: true,
                history: "earlier output".into(),
                resume: None,
            }],
        }));
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["reopened"] =
            json!({ Uuid::new_v4().to_string(): "previous output" });
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["entries"][0]["resume"] = json!("Claude Code session");
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["entries"][0]["history"] = json!([27]);
        assert!(!schema::accepts(schema, &reply));
    }

    #[test]
    fn saved_assignment_reply_schema_accepts_optional_session_name() {
        let schema = reply_schema("setup.launch_assignment");
        let mut reply = json!({
            "result": {"type": "rpc", "value": {"PaneSpawned": {
                "id": Uuid::new_v4(),
                "workspace_id": Uuid::new_v4(),
                "role": "agent",
                "status": "idle",
                "cols": 80,
                "rows": 24,
                "cwd": null,
                "last_exit_code": null,
                "has_failure_trace": false,
                "agent_state": null
            }}},
            "cursor": {"epoch": Uuid::new_v4(), "sequence": 1}
        });
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["PaneSpawned"]["session_name"] = json!("Coding Agent");
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["PaneSpawned"]["session_name"] = json!(17);
        assert!(!schema::accepts(schema, &reply));
    }

    #[test]
    fn resize_claim_and_preview_schemas_preserve_success_invariants() {
        let schema = reply_schema("terminal.take_resize_ownership");
        let mut reply = wire_reply(ActionValue::ResizeOwner {
            owner: Some(Uuid::new_v4()),
        });
        assert!(schema::accepts(schema, &reply));
        reply["result"]["value"]["owner"] = json!(null);
        assert!(!schema::accepts(schema, &reply));

        let schema = reply_schema("terminal.preview_image");
        let mut reply = wire_reply(
            ResponsePayload::ImagePreview(crate::rpc::ImagePreview {
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            })
            .into(),
        );
        assert!(schema::accepts(schema, &reply));
        for width in [0, crate::rpc::ImagePreview::MAX_EDGE + 1] {
            reply["result"]["value"]["ImagePreview"]["width"] = json!(width);
            assert!(!schema::accepts(schema, &reply));
        }
    }

    #[test]
    fn workbench_replies_describe_fields_emitted_even_when_defaulted() {
        use crate::workbench::{
            CommandOutput, NamedSource, PaneWidgets, WidgetDefinition, WidgetResult, WidgetSource,
            WidgetTemplate, WorkbenchState, WorkspaceCommand,
        };

        let mut document = WorkspaceDocument::new("Fixture".into());
        document.pane_widgets = Some(PaneWidgets::default());
        document.templates.push(WidgetTemplate {
            id: "fixture".into(),
            name: "Fixture widget".into(),
            definition: WidgetDefinition {
                sources: vec![NamedSource {
                    id: "fixture".into(),
                    source: WidgetSource::Command {
                        command: WorkspaceCommand {
                            argv: vec!["printf".into(), "ready".into()],
                            env: vec![],
                            timeout_seconds: None,
                        },
                        refresh: Default::default(),
                        output: CommandOutput::Text { contains: None },
                    },
                }],
                ..WidgetDefinition::default()
            },
        });
        let state = WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        };
        let schema = reply_schema("settings.update");
        for reply in [
            ResponsePayload::Workbench(state.clone()),
            ResponsePayload::WorkbenchConflict(state),
        ] {
            let value = wire_reply(reply.into());
            assert!(reply_matches_schema(schema, &value));
            for (path, field) in [
                ("/document", "assignments"),
                ("/document/pane_widgets", "service"),
                ("/document/pane_widgets/service", "preset"),
                ("/document/templates/0/definition", "sources"),
                ("/document/templates/0/definition/display", "summary"),
                ("/document/templates/0/definition/sources/0", "refresh"),
                ("/document/templates/0/definition/sources/0/command", "env"),
                (
                    "/document/templates/0/definition/sources/0/output",
                    "contains",
                ),
            ] {
                let mut malformed = value.clone();
                let reply = malformed["result"]["value"]
                    .as_object_mut()
                    .unwrap()
                    .values_mut()
                    .next()
                    .unwrap();
                assert!(
                    reply
                        .pointer_mut(path)
                        .unwrap()
                        .as_object_mut()
                        .unwrap()
                        .remove(field)
                        .is_some()
                );
                assert!(!reply_matches_schema(schema, &malformed), "{path}/{field}");
            }
        }

        let schema = reply_schema("widget.preview");
        let mut value = wire_reply(
            ResponsePayload::WidgetResult(WidgetResult {
                label: "Fixture".into(),
                level: crate::StatusLevel::Info,
                details: vec![],
                observed_keys: Default::default(),
                element_values: Default::default(),
            })
            .into(),
        );
        assert!(schema::accepts(schema, &value));
        value["result"]["value"]["WidgetResult"]
            .as_object_mut()
            .unwrap()
            .remove("details");
        assert!(!schema::accepts(schema, &value));

        let request = json!({
            "request_id": Uuid::new_v4(),
            "request": {
                "action": "settings.update", "workspace_id": WorkspaceId::new(),
                "revision": 1, "document": {
                    "version": 1, "name": "Fixture", "pane_widgets": {},
                    "templates": [{"id": "fixture", "name": "Fixture widget", "definition": {}}]
                }
            }
        });
        assert!(ActionCall::from_json(request.to_string().as_bytes()).is_ok());
    }

    #[test]
    fn reply_validation_rejects_invalid_cursors_and_truncated_detail_pairs() {
        use crate::workbench::WidgetResult;

        let schema = reply_schema("widget.preview");
        let actual = wire_reply(
            ResponsePayload::WidgetResult(WidgetResult {
                label: "Fixture".into(),
                level: crate::StatusLevel::Info,
                details: vec![("Status".into(), "Ready".into())],
                observed_keys: Default::default(),
                element_values: Default::default(),
            })
            .into(),
        );
        assert!(reply_matches_schema(schema, &actual));
        assert!(!reply_matches_schema(&json!({}), &actual));

        let mut malformed_cursor = actual.clone();
        malformed_cursor["cursor"]["epoch"] = json!("not-a-uuid");
        assert!(!reply_matches_schema(schema, &malformed_cursor));

        let mut short_tuple = actual;
        short_tuple["result"]["value"]["WidgetResult"]["details"][0] = json!(["Status"]);
        assert!(!reply_matches_schema(schema, &short_tuple));
    }

    #[test]
    fn session_inspection_accepts_older_responses_without_persistence_health() {
        let legacy = serde_json::json!({"session_id": Uuid::nil(), "origin": "http"});
        let decoded: SessionInspection = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(decoded.persistence_health, None);
        assert_eq!(serde_json::to_value(decoded).unwrap(), legacy);
    }
}
