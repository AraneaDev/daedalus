//! Additive action protocol. The v1 RPC and HTTP representations remain stable.

use crate::{
    Assignment, GridDelta, GridSnapshot, PaneId, PaneRole, PaneSummary, ProjectSetupBaseline,
    ResponsePayload, WorkspaceId,
    actions::{ActionOrigin, PaneProvisionOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
mod schema;
use schema::Shape;
use std::collections::HashMap;
use std::path::PathBuf;
use uuid::Uuid;

pub const VERSION: u32 = 2;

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
        if definition.is_some_and(|entry| schema::accepts(&entry.input_schema, &value)) {
            Ok(call)
        } else {
            Err(serde::de::Error::custom(
                "Input does not match the v2 action schema.",
            ))
        }
    }
}

/// Keep the serialized discriminant, advertised ID and mutation classification together.
macro_rules! define_actions {
    ($( $variant:ident $({ $( $field:ident : $field_type:ty ),* $(,)? })? => $id:literal, $mutates:literal; )*) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "action", deny_unknown_fields)]
        pub enum ActionRequest {
            $(#[serde(rename = $id)] $variant $({ $( $field : $field_type ),* })?,)*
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
                $($(properties.insert(stringify!($field).into(), <$field_type>::shape());)*)?
                schema::definition($id, $mutates, schema::object(properties.into(), required))
            }),*])
        }

        impl ActionRequest {
            pub const fn id(&self) -> &'static str {
                match self {
                    $(Self::$variant $({ $( $field: _, )* })? => $id,)*
                }
            }

            pub const fn mutates(&self) -> bool {
                match self {
                    $(Self::$variant $({ $( $field: _, )* })? => $mutates,)*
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
    InspectSession {} => "session.inspect", false;
    CreateWorkspace { name: String, root_dir: PathBuf, options: PaneProvisionOptions, env: Option<HashMap<String, String>> } => "workspace.create_and_provision", true;
    CreateManualWorkspace { name: String, root_dir: PathBuf } => "workspace.create_manual", true;
    ProvisionWorkspace { workspace_id: WorkspaceId, options: PaneProvisionOptions } => "workspace.provision", true;
    RecentProjects {} => "workspace.recent", false;
    CloseWorkspace { workspace_id: WorkspaceId, compose_down: bool, remove_worktree: bool, force_remove_worktree: bool } => "workspace.close", true;
    DiscoverWorktrees { repo_dir: PathBuf } => "worktree.list", false;
    CreateWorktree { repo_dir: PathBuf, branch: String, intent: BranchIntent, options: PaneProvisionOptions } => "worktree.create", true;
    InspectSetup { root_dir: PathBuf, executables: Vec<String> } => "setup.inspect", false;
    SaveAndLaunch { workspace_id: WorkspaceId, expected: ProjectSetupBaseline, assignments: Vec<Assignment>, launch: Vec<String>, cols: u16, rows: u16 } => "setup.save_and_launch", true;
    LaunchReviewed { workspace_id: WorkspaceId, expected: ProjectSetupBaseline, launch: Vec<String>, cols: u16, rows: u16 } => "setup.launch_reviewed", true;
    LaunchRunner { workspace_id: WorkspaceId, expected: Assignment, cols: u16, rows: u16 } => "setup.launch_runner", true;
    Install { workspace_id: WorkspaceId, argv: Vec<String>, cols: u16, rows: u16 } => "setup.install", true;
    SpawnPane { workspace_id: WorkspaceId, role: PaneRole, command: Option<Vec<String>>, shell: Option<String>, cols: u16, rows: u16, env: HashMap<String,String> } => "terminal.spawn", true;
    ReplaceAgent { workspace_id: WorkspaceId, old_pane_id: Option<PaneId>, command: Option<Vec<String>>, cols: u16, rows: u16 } => "terminal.replace_agent", true;
    ClosePane { pane_id: PaneId } => "terminal.close", true;
    TerminalInput { pane_id: PaneId, text: String, submit: bool } => "terminal.input", true;
    TerminalBytes { pane_id: PaneId, data: Vec<u8> } => "terminal.send_bytes", true;
    TerminalPaste { pane_id: PaneId, text: String } => "terminal.paste", true;
    TerminalResize { pane_id: PaneId, cols: u16, rows: u16 } => "terminal.resize", true;
    TakeResizeOwnership { pane_id: PaneId } => "terminal.take_resize_ownership", true;
    TerminalSnapshot { pane_id: PaneId } => "terminal.snapshot", false;
    TerminalUpdates { pane_id: PaneId, after: Option<u64> } => "terminal.updates", false;
    TerminalScrollback { pane_id: PaneId, offset_from_bottom: usize, count: usize } => "terminal.scrollback", false;
    SearchPane { pane_id: PaneId, query: String, case_sensitive: bool } => "terminal.search", false;
    FailureTrace { pane_id: PaneId } => "terminal.failure_trace", false;
    ForwardFailure { runner_pane_id: PaneId, agent_pane_id: PaneId } => "terminal.forward_failure", true;
    PreviewImage { workspace_id: WorkspaceId, path: String } => "terminal.preview_image", false;
    RunWorkspaceAction { workspace_id: WorkspaceId, action_id: String } => "workspace.run_manifest_action", true;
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
    Provisioned(ProvisionedWorkspace),
    Setup(SetupLaunch),
    Terminal(TerminalUpdate),
    ResizeOwner { owner: Option<Uuid> },
    Forwarded { exit_code: i32 },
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
}
