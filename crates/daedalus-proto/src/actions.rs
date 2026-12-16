//! Versioned workbench actions shared by interactive and programmatic clients.

use crate::{PaneId, PaneRole, ProtoError, SearchMatch, WorkspaceId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

pub const VERSION: u32 = 1;
pub const MIN_TERMINAL_DIMENSION: u16 = 1;
pub const MAX_TERMINAL_COLS: u16 = 320;
pub const MAX_TERMINAL_ROWS: u16 = 120;
const WORKSPACE_STATE: &str = "workspace.state";
const PROVISION_WORKSPACE: &str = "workspace.provision";
const CREATE_WORKSPACE: &str = "workspace.create_and_provision";
const CLOSE_PANE: &str = "terminal.close";
const SEARCH_PANE: &str = "terminal.search";
const SNAPSHOT: &str = "terminal.snapshot";
const TERMINAL_INPUT: &str = "terminal.input";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
pub enum ActionRequest {
    #[serde(rename = "workspace.state")]
    WorkspaceState { workspace_id: WorkspaceId },
    #[serde(rename = "workspace.provision")]
    ProvisionWorkspace {
        workspace_id: WorkspaceId,
        options: PaneProvisionOptions,
    },
    #[serde(rename = "workspace.create_and_provision")]
    CreateWorkspace {
        name: String,
        root_dir: PathBuf,
        options: PaneProvisionOptions,
    },
    #[serde(rename = "terminal.close")]
    ClosePane { pane_id: PaneId },
    #[serde(rename = "terminal.snapshot")]
    TerminalSnapshot { pane_id: PaneId },
    #[serde(rename = "terminal.input")]
    TerminalInput {
        pane_id: PaneId,
        text: String,
        submit: bool,
    },
    #[serde(rename = "terminal.search")]
    SearchPane {
        pane_id: PaneId,
        query: String,
        case_sensitive: bool,
    },
}

impl ActionRequest {
    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::CreateWorkspace { .. }
                | Self::ProvisionWorkspace { .. }
                | Self::ClosePane { .. }
                | Self::TerminalInput { .. }
        )
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::WorkspaceState { .. } => WORKSPACE_STATE,
            Self::ProvisionWorkspace { .. } => PROVISION_WORKSPACE,
            Self::CreateWorkspace { .. } => CREATE_WORKSPACE,
            Self::ClosePane { .. } => CLOSE_PANE,
            Self::SearchPane { .. } => SEARCH_PANE,
            Self::TerminalSnapshot { .. } => SNAPSHOT,
            Self::TerminalInput { .. } => TERMINAL_INPUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaneProvisionOptions {
    pub agent: DefaultAgent,
    pub cols: u16,
    pub rows: u16,
    pub launch_project_commands: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultAgent {
    Agy,
    Claude,
    Codex,
    Shell,
}

/// The single list of agent CLIs that Daedalus knows by name. The UI presets, the setup
/// detection, the action schemas and the browser tables are all derived from or checked
/// against this enum, so adding a CLI starts here.
impl DefaultAgent {
    /// Every agent in wire and schema order.
    pub const ALL: [Self; 4] = [Self::Agy, Self::Claude, Self::Codex, Self::Shell];

    /// The CLIs setup looks for, in order of preference, when a project declares no agent.
    pub const DETECTION_ORDER: [Self; 3] = [Self::Codex, Self::Claude, Self::Agy];

    /// The wire id, which is also the preset name and, except for `shell`, the executable.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Shell => "shell",
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.id()
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Agy => "Antigravity",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Shell => "Shell",
        }
    }

    /// The first CLI in `DETECTION_ORDER` that `installed` reports, or Codex when none is.
    pub fn detect(mut installed: impl FnMut(&str) -> bool) -> Self {
        Self::DETECTION_ORDER
            .into_iter()
            .find(|agent| installed(agent.id()))
            .unwrap_or(Self::Codex)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneProvisionOutcome {
    pub role: PaneRole,
    pub pane_id: Option<PaneId>,
    pub state: ProvisionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionState {
    Started,
    StartedFallbackShell,
    Existing,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum ActionResult {
    #[serde(rename = "workspace.state")]
    WorkspaceState {
        workspace_id: WorkspaceId,
        name: String,
        root_dir: PathBuf,
        pane_ids: Vec<PaneId>,
        provision_pending: bool,
    },
    #[serde(rename = "workspace.provision")]
    WorkspaceProvisioned {
        workspace_id: WorkspaceId,
        outcomes: Vec<PaneProvisionOutcome>,
    },
    #[serde(rename = "workspace.create_and_provision")]
    WorkspaceCreated {
        workspace_id: WorkspaceId,
        outcomes: Vec<PaneProvisionOutcome>,
    },
    #[serde(rename = "terminal.close")]
    PaneClosed { pane_id: PaneId },
    #[serde(rename = "terminal.snapshot")]
    TerminalSnapshot { pane_id: PaneId, rows: Vec<String> },
    #[serde(rename = "terminal.input")]
    TerminalInputAccepted { pane_id: PaneId },
    #[serde(rename = "terminal.search")]
    SearchMatches {
        pane_id: PaneId,
        total_scrollback: usize,
        matches: Vec<SearchMatch>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionDefinition {
    pub id: String,
    pub description: String,
    pub mutates: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

/// Origins distinguish authenticated credentials from transport and client declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOrigin {
    DaemonRpc,
    DesktopDeclared,
    CliDeclared,
    Http,
    HumanAuthenticated,
    AutomationAuthenticated,
    DaemonBackground,
    LocalHook,
}

impl ActionOrigin {
    pub fn is_authenticated_role(self) -> bool {
        matches!(
            self,
            Self::HumanAuthenticated | Self::AutomationAuthenticated
        )
    }

    /// The wording every client shows for this origin. The browser keeps a copy
    /// in `workbench-diagnostics-report.js`, checked by a daemon test.
    pub fn label(self) -> &'static str {
        match self {
            Self::DaemonRpc => "Daemon RPC",
            Self::DesktopDeclared => "Desktop (declared)",
            Self::CliDeclared => "CLI (declared)",
            Self::Http => "HTTP",
            Self::HumanAuthenticated => "Human (authenticated)",
            Self::AutomationAuthenticated => "Automation (authenticated)",
            Self::DaemonBackground => "Daemon (background)",
            Self::LocalHook => "Local status hook",
        }
    }
}

/// Activity-feed wording for action ids. The browser keeps a copy in
/// `workbench-diagnostics-report.js`, checked by a daemon test.
pub const ACTION_LABELS: &[(&str, &str)] = &[
    ("workspace.create_manual", "Opened workspace"),
    ("workspace.create", "Opened workspace"),
    ("workspace.create_and_provision", "Created workspace"),
    ("workspace.close", "Closed workspace"),
    ("workspace.stop", "Stopped workspace"),
    ("workspace.start", "Started workspace"),
    ("workspace.set_project_order", "Reordered projects"),
    ("workspace.provision", "Started default terminals"),
    ("worktree.create", "Opened worktree"),
    ("setup.save_and_launch", "Saved terminal setup"),
    ("setup.launch_assignment", "Started saved terminal"),
    ("setup.launch_reviewed", "Launched terminal assignments"),
    ("setup.launch_runner", "Started saved runner"),
    ("setup.install", "Started installer"),
    ("recovery.group", "Recovered terminals"),
    ("recovery.open", "Recovered terminal"),
    ("recovery.discard", "Discarded saved terminal"),
    ("recovery.history", "Changed terminal history recording"),
    ("recovery.clear", "Cleared saved terminal history"),
    ("automation.rule", "Updated automation rule"),
    ("automation.lifetime", "Updated helper lifetime"),
    ("notification.show", "Requested a custom notification"),
    ("feedback.draft", "Prepared a feedback draft"),
    ("pane.view", "Changed a terminal view"),
    ("terminal.save_records", "Changed terminal records"),
    ("terminal.save_tasks", "Changed terminal tasks"),
    ("terminal.place_pane", "Moved a shell"),
    ("terminal.move_pane", "Moved a shell to another workspace"),
    ("terminal.save_task_trees", "Changed task layout"),
    ("terminal.new_shell", "Opened shell"),
    ("terminal.paste_image", "Pasted image path"),
    ("terminal.spawn", "Started terminal"),
    ("terminal.close", "Closed terminal"),
    ("terminal.set_pinned", "Changed terminal pin"),
    ("terminal.input", "Sent terminal input"),
    ("terminal.send_bytes", "Sent terminal input"),
    ("terminal.paste", "Pasted terminal input"),
    ("terminal.resize", "Resized terminal"),
    (
        "terminal.take_resize_ownership",
        "Took control of terminal size",
    ),
    ("terminal.replace_agent", "Replaced agent"),
    ("terminal.forward_failure", "Forwarded failure"),
    ("workspace.run_manifest_action", "Ran project action"),
    ("settings.update", "Updated shared settings"),
    ("widget.create", "Added widget"),
    ("widget.update", "Updated widget"),
    ("widget.duplicate", "Duplicated widget"),
    ("widget.remove", "Removed widget"),
    ("widget.move", "Moved widget"),
    ("widget.pin", "Changed widget pin"),
    ("widget.refresh", "Refreshed widget"),
    ("widget.activate", "Ran widget action"),
    ("widget.invoke", "Ran widget action"),
    ("widget.template.update", "Updated widget templates"),
    ("sharing.apply_import", "Imported workspace settings"),
    (
        "sharing.apply_creation",
        "Created workspace from shared settings",
    ),
    ("agent.join", "Registered participant"),
    ("agent.leave", "Removed participant"),
    ("agent.select_orchestrator", "Selected orchestrator"),
    ("agent.set_approval_mode", "Updated approval mode"),
    ("agent.dispatch", "Requested task"),
    ("agent.dispatch_checked", "Requested task"),
    ("agent.approve", "Approved task"),
    ("agent.reject", "Rejected task"),
    ("agent.claim", "Claimed task"),
    ("agent.finish", "Finished task"),
    ("agent.cancel", "Canceled task"),
    ("agent.send", "Sent agent message"),
    ("agent.set_nudges", "Changed agent nudges"),
    ("agent.plan.apply", "Updated goal plan"),
    ("team.start", "Started team"),
    ("team.stop", "Stopped team"),
    ("agent.start", "Started agent"),
    ("agent.request", "Requested agent"),
    ("agent.request.start", "Started requested agent"),
    ("agent.request.decline", "Declined agent request"),
    ("team.worktree.remove", "Removed team worktree"),
    ("team.worktree.remove_clean", "Removed clean team worktrees"),
    ("team.shape.save", "Saved team shape"),
    ("team.shape.delete", "Deleted team shape"),
    ("status.publish", "Published external status"),
    ("status.clear", "Cleared external status"),
    ("status.set_agent", "Updated agent state"),
];

/// The feed label for an action id, or the id itself when it has none.
pub fn action_label(action: &str) -> &str {
    ACTION_LABELS
        .iter()
        .find(|(id, _)| *id == action)
        .map_or(action, |(_, label)| label)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEvent {
    pub cursor: u64,
    pub workspace_id: WorkspaceId,
    pub action: String,
    pub origin: ActionOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEventPage {
    pub cursor: u64,
    pub gap: bool,
    pub events: Vec<ActionEvent>,
}

/// Only these source labels can come from untrusted IPC clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientActionSource {
    Desktop,
    Cli,
}

impl From<ClientActionSource> for ActionOrigin {
    fn from(source: ClientActionSource) -> Self {
        match source {
            ClientActionSource::Desktop => Self::DesktopDeclared,
            ClientActionSource::Cli => Self::CliDeclared,
        }
    }
}

pub fn catalog() -> [ActionDefinition; 7] {
    let id = json!({"type": "string", "format": "uuid"});
    let provision_options = object_schema(json!({
        "agent": {"enum": DefaultAgent::ALL.map(DefaultAgent::id)},
        "cols": {"type": "integer", "minimum": 1, "maximum": 320},
        "rows": {"type": "integer", "minimum": 1, "maximum": 120},
        "launch_project_commands": {"type": "boolean"}
    }));
    let provision_result = json!({
        "workspace_id": id,
        "outcomes": {"type": "array", "items": object_schema(json!({
            "role": {"enum": ["agent", "service", "runner"]},
            "pane_id": {"anyOf": [id, {"type": "null"}]},
            "state": {"enum": ["started", "started_fallback_shell", "existing", "skipped", "failed"]}
        }))}
    });
    [
        definition(
            CREATE_WORKSPACE,
            "Create a workspace and provision its default terminals",
            true,
            json!({"name": {"type": "string"}, "root_dir": {"type": "string"}, "options": provision_options}),
            provision_result.clone(),
        ),
        definition(
            PROVISION_WORKSPACE,
            "Provision or retry the default terminals of an existing workspace",
            true,
            json!({"workspace_id": id, "options": provision_options}),
            provision_result,
        ),
        definition(
            WORKSPACE_STATE,
            "Read workspace identity and current pane membership",
            false,
            json!({"workspace_id": id}),
            json!({
                "workspace_id": id,
                "name": {"type": "string"},
                "root_dir": {"type": "string"},
                "pane_ids": {"type": "array", "items": id},
                "provision_pending": {"type": "boolean"}
            }),
        ),
        definition(
            CLOSE_PANE,
            "Close a terminal and stop its process",
            true,
            json!({"pane_id": id}),
            json!({"pane_id": id}),
        ),
        definition(
            SNAPSHOT,
            "Read the visible terminal text as rows",
            false,
            json!({"pane_id": id}),
            json!({"pane_id": id, "rows": {"type": "array", "items": {"type": "string"}}}),
        ),
        definition(
            TERMINAL_INPUT,
            "Send text to a terminal with optional Enter",
            true,
            json!({"pane_id": id, "text": {"type": "string", "maxLength": 4096}, "submit": {"type": "boolean"}}),
            json!({"pane_id": id}),
        ),
        definition(
            SEARCH_PANE,
            "Find text in a terminal's viewport and scrollback",
            false,
            json!({
                "pane_id": id,
                "query": {"type": "string"},
                "case_sensitive": {"type": "boolean"}
            }),
            json!({
                "pane_id": id,
                "total_scrollback": {"type": "integer", "minimum": 0},
                "matches": {"type": "array", "items": object_schema(json!({
                    "abs_row": {"type": "integer", "minimum": 0},
                    "start_col": {"type": "integer", "minimum": 0, "maximum": 65535},
                    "end_col": {"type": "integer", "minimum": 0, "maximum": 65535}
                }))}
            }),
        ),
    ]
}

fn definition(
    id: &str,
    description: &str,
    mutates: bool,
    mut input: Value,
    mut output: Value,
) -> ActionDefinition {
    input["action"] = json!({"const": id});
    output["action"] = json!({"const": id});
    ActionDefinition {
        id: id.into(),
        description: description.into(),
        mutates,
        input_schema: object_schema(input),
        output_schema: object_schema(output),
    }
}

fn object_schema(properties: Value) -> Value {
    let required: Vec<_> = properties.as_object().unwrap().keys().collect();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

pub fn error_code(error: &ProtoError) -> &'static str {
    match error {
        ProtoError::WorkspaceNotFound(_) => "workspace_not_found",
        ProtoError::PaneNotFound(_) => "pane_not_found",
        ProtoError::InvalidRequest(_) => "invalid_request",
        ProtoError::Unauthorized(_) => "unauthorized",
        ProtoError::SpawnFailed(_) => "spawn_failed",
        ProtoError::IoError(_) => "io_error",
        ProtoError::Internal(_) => "internal",
    }
}
