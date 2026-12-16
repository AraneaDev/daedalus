use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceId(pub Uuid);

impl WorkspaceId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn short(&self) -> String {
        self.0.simple().to_string()[..8].to_string()
    }
}

impl Default for WorkspaceId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaneId(pub Uuid);

impl PaneId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub fn short(&self) -> String {
        self.0.simple().to_string()[..8].to_string()
    }
}

impl Default for PaneId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneRole {
    Agent,
    Service,
    Runner,
}

impl PaneRole {
    /// Every role, in display order.
    pub const ALL: [Self; 3] = [Self::Agent, Self::Service, Self::Runner];

    /// The capitalised name shown for this role in pane headers and settings.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Service => "Service",
            Self::Runner => "Runner",
        }
    }

    /// The name project setup shows for this role, and saves as its assignment name.
    pub const fn setup_label(self) -> &'static str {
        match self {
            Self::Agent => "Coding agent",
            Self::Service => "Development server",
            Self::Runner => "Tests",
        }
    }
}

impl fmt::Display for PaneRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Agent => write!(f, "agent"),
            Self::Service => write!(f, "service"),
            Self::Runner => write!(f, "runner"),
        }
    }
}

/// A pane the user assigned to a project: what to run and in which role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    pub name: String,
    pub role: PaneRole,
    pub argv: Vec<String>,
}

impl Assignment {
    /// Older documents represented the manifest's Shell preset as a synthetic executable.
    pub fn uses_default_shell(&self) -> bool {
        self.role == PaneRole::Agent
            && self
                .id
                .strip_prefix("manifest-agent")
                .is_some_and(|suffix| suffix.chars().all(|ch| ch == '-'))
            && matches!(self.argv.as_slice(), [preset] if crate::canonical_agent_preset(preset) == Some("shell"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneStatus {
    Starting,
    Idle,
    Busy,
    Exited { code: Option<i32> },
}

impl PaneStatus {
    /// The word shown for a running process; `None` once it has exited.
    pub const fn process_label(self) -> Option<&'static str> {
        match self {
            Self::Starting => Some("Starting"),
            Self::Idle => Some("Idle"),
            Self::Busy => Some("Busy"),
            Self::Exited { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Thinking,
    WaitingForApproval,
    Error,
}

impl AgentState {
    /// Every state, in declaration order.
    pub const ALL: [Self; 4] = [
        Self::Idle,
        Self::Thinking,
        Self::WaitingForApproval,
        Self::Error,
    ];

    /// The short status shown in an Agent pane header and its badge.
    pub const fn header_label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Thinking => "Thinking",
            Self::WaitingForApproval => "Approval",
            Self::Error => "Error",
        }
    }

    /// The status the workspace rail shows for a workspace's Agent.
    pub const fn rail_label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Thinking => "Thinking",
            Self::WaitingForApproval => "Needs reply",
            Self::Error => "Error",
        }
    }

    /// The accessible description of an Agent pane in this state.
    pub const fn header_description(self) -> &'static str {
        match self {
            Self::Idle => "Agent idle",
            Self::Thinking => "Agent thinking",
            Self::WaitingForApproval => "Agent waiting for approval",
            Self::Error => "Agent error",
        }
    }

    /// How the activity journal and recap word a change into this state.
    pub const fn activity_label(self) -> &'static str {
        match self {
            Self::Idle => "Agent became idle",
            Self::Thinking => "Agent started thinking",
            Self::WaitingForApproval => "Check agent · approval signal",
            Self::Error => "Agent reported an error",
        }
    }

    /// The names `from_cli_name` accepts, in the order the CLI lists them.
    /// `waiting-for-approval` is also accepted as an unlisted spelling of
    /// `waiting_for_approval`.
    pub const CLI_NAMES: [(&'static str, Self); 6] = [
        ("idle", Self::Idle),
        ("thinking", Self::Thinking),
        ("waiting", Self::WaitingForApproval),
        ("approval", Self::WaitingForApproval),
        ("waiting_for_approval", Self::WaitingForApproval),
        ("error", Self::Error),
    ];

    pub fn from_cli_name(s: &str) -> Option<Self> {
        let name = s.trim().to_ascii_lowercase();
        let name = match name.as_str() {
            "waiting-for-approval" => "waiting_for_approval",
            name => name,
        };
        Self::CLI_NAMES
            .iter()
            .find(|(cli_name, _)| *cli_name == name)
            .map(|&(_, state)| state)
    }
}

impl fmt::Display for AgentState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => write!(f, "idle"),
            Self::Thinking => write!(f, "thinking"),
            Self::WaitingForApproval => write!(f, "waiting_for_approval"),
            Self::Error => write!(f, "error"),
        }
    }
}

/// A program's explicit OSC 7501 state, independent of the PTY process lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProgramStatus {
    pub state: ProgramState,
    /// Identifies a program's state transition. Uncovering a previously hidden
    /// report restores its original revision.
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSummary {
    pub id: PaneId,
    pub workspace_id: WorkspaceId,
    pub role: PaneRole,
    pub status: PaneStatus,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<PathBuf>,
    pub last_exit_code: Option<i32>,
    pub has_failure_trace: bool,
    #[serde(default)]
    pub agent_state: Option<AgentState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<ProgramStatus>,
    /// Compact activity for Agent tabs, without sending grid contents or terminal titles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_activity: Option<PaneTabActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_preset: Option<String>,
    /// Stable assignment ID captured at launch, independent of the display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<String>,
    /// Name of the saved assignment used to launch this terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    /// The failed command's error, returned only when default provisioning started a shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_shell_fallback: Option<String>,
    /// Shared by all viewers for the lifetime of this live terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneTabActivity {
    pub attention_seq: u64,
    pub working_frame: Option<char>,
}

impl PaneTabActivity {
    pub fn from_terminal(
        status: PaneStatus,
        agent_state: Option<AgentState>,
        activity: Option<&TerminalActivity>,
    ) -> Self {
        let title = activity.map_or("", |activity| activity.title.as_str());
        // Both CLIs replace the spinner title when they return to the prompt.
        let working_frame = if matches!(status, PaneStatus::Exited { .. })
            || title == "codex"
            || title.starts_with("✳ ")
        {
            None
        } else {
            title
                .chars()
                .next()
                .filter(|c| "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏◐◑".contains(*c))
                .or_else(|| (agent_state == Some(AgentState::Thinking)).then_some('•'))
        };
        Self {
            attention_seq: activity.map_or(0, |activity| activity.attention_seq),
            working_frame,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub is_primary: bool,
    pub is_detached: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GitWorkspaceStatus {
    pub is_worktree: bool,
    pub dirty: bool,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortSource {
    Docker,
    LocalProcess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortMapping {
    pub host_port: u16,
    pub container_port: Option<u16>,
    pub service: Option<String>,
    pub source: PortSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerHealth {
    pub name: String,
    pub service: Option<String>,
    pub state: String,
    pub health: Option<String>,
    pub ports: Vec<u16>,
}

/// Severity of a published status or widget result. Declaration order is the
/// severity rank: `Info < Ok < Warn < Error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusLevel {
    Info,
    Ok,
    Warn,
    Error,
}

impl StatusLevel {
    /// Every level, from least to most severe.
    pub const ALL: [Self; 4] = [Self::Info, Self::Ok, Self::Warn, Self::Error];

    /// The wire name, equal to the serde serialization.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// The level whose wire name is `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.id() == id)
    }

    /// The capitalised name shown for this level next to a status.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Ok => "OK",
            Self::Warn => "Warning",
            Self::Error => "Error",
        }
    }

    /// The label a widget result shows: `Info` reads as "Status" there.
    pub const fn severity_label(self) -> &'static str {
        match self {
            Self::Info => "Status",
            level => level.label(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<PaneId>,
    /// Present only on scoped publications, including clear and expiry events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    pub source: String,
    pub level: StatusLevel,
    pub label: String,
    pub detail: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomAction {
    pub id: String,
    pub label: String,
    pub target: PaneRole,
    pub command: String,
    #[serde(default)]
    pub shortcut: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// Canonical primary checkout on the daemon host, shared by linked worktrees.
    pub repository: Option<PathBuf>,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct StatusProvider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub statuses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SidebarWidget {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub statuses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct WidgetConfig {
    pub preset: Option<String>,
    pub label: Option<String>,
    pub show_duration: Option<bool>,
    pub show_warnings: Option<bool>,
}

/// Last observed command, retained in the daemon's terminal snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct RunnerInsight {
    pub phase: String,
    pub passed: u32,
    pub failed: u32,
    pub warnings: u32,
    pub elapsed_secs: u64,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkspaceManifest {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<crate::programs::ProgramPreset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role_templates: Vec<crate::programs::RoleTemplate>,
    #[serde(default)]
    pub agent_preset: Option<String>,
    #[serde(default)]
    pub agent_command: Option<Vec<String>>,
    #[serde(default)]
    pub service_command: Option<Vec<String>>,
    #[serde(default)]
    pub runner_command: Option<Vec<String>>,
    #[serde(default)]
    pub actions: Vec<CustomAction>,
    #[serde(default)]
    pub status_providers: Vec<StatusProvider>,
    #[serde(default)]
    pub sidebar_widgets: Vec<SidebarWidget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_widget: Option<WidgetConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_widget: Option<WidgetConfig>,
}

/// Workspace snapshot sent over the daemon protocol.
pub type WorkspaceInfo = Workspace<PaneSummary>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename = "WorkspaceInfo")]
pub struct Workspace<P> {
    pub id: WorkspaceId,
    pub name: String,
    pub root_dir: PathBuf,
    pub slot_index: u16,
    pub injected_env: HashMap<String, String>,
    pub panes: Vec<P>,
    /// Whether lazy pane initialization should start or resume. Older daemons omit this.
    #[serde(default)]
    pub default_panes_pending: Option<bool>,
    #[serde(default)]
    pub port_offset: u16,
    #[serde(default)]
    pub compose_project_name: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub git_status: Option<GitWorkspaceStatus>,
    #[serde(default)]
    pub bound_ports: Vec<PortMapping>,
    #[serde(default)]
    pub containers: Vec<ContainerHealth>,
    #[serde(default)]
    pub external_statuses: Vec<ExternalStatus>,
    #[serde(default)]
    pub manifest: Option<WorkspaceManifest>,
    #[serde(default)]
    pub project: ProjectInfo,
    #[serde(default)]
    pub setup: Option<Vec<Assignment>>,
    /// Whether the daemon can tear down this workspace's managed Compose project.
    /// Older daemons omit this capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_teardown_available: Option<bool>,
    /// The user stopped this workspace: its terminals and Compose containers stay stopped
    /// until it is started again. Older daemons omit this and never stop workspaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

impl<P> Workspace<P> {
    /// Changes the pane representation while retaining workspace metadata and pane order.
    pub fn map_panes<Q>(self, map: impl FnMut(P) -> Q) -> Workspace<Q> {
        Workspace {
            panes: self.panes.into_iter().map(map).collect(),
            id: self.id,
            name: self.name,
            root_dir: self.root_dir,
            slot_index: self.slot_index,
            injected_env: self.injected_env,
            default_panes_pending: self.default_panes_pending,
            port_offset: self.port_offset,
            compose_project_name: self.compose_project_name,
            git_branch: self.git_branch,
            git_status: self.git_status,
            bound_ports: self.bound_ports,
            containers: self.containers,
            external_statuses: self.external_statuses,
            manifest: self.manifest,
            project: self.project,
            setup: self.setup,
            compose_teardown_available: self.compose_teardown_available,
            stopped: self.stopped,
        }
    }

    pub fn needs_default_panes(&self) -> bool {
        !self.stopped && self.default_panes_pending.unwrap_or(self.panes.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureTrace {
    pub pane_id: PaneId,
    pub command: Option<String>,
    pub exit_code: i32,
    pub cwd: Option<PathBuf>,
    pub output: String,
    pub captured_at_ms: u64,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub git_diff_stat: Option<String>,
    /// The immutable saved assignment used for this Runner. Older daemons omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_assignment: Option<Assignment>,
}

impl FailureTrace {
    /// Format the captured failure as plain text for the selected agent's terminal.
    pub fn prompt_text(&self) -> String {
        let command = self
            .command
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("unknown");
        let cwd = self
            .cwd
            .as_ref()
            .map(|path| path.to_string_lossy())
            .filter(|text| !text.is_empty())
            .unwrap_or(std::borrow::Cow::Borrowed("unknown"));
        let mut prompt = format!(
            "The test/build runner failed. Please diagnose and fix:\n\
             Command: {command}\n\
             Exit code: {}\n\
             CWD: {cwd}",
            self.exit_code,
        );
        if let Some(branch) = self
            .git_branch
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            prompt.push_str(&format!("\nBranch: {branch}"));
        }
        if let Some(diff_stat) = self
            .git_diff_stat
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            prompt.push_str(&format!("\n\nGit diff summary:\n{diff_stat}"));
        }
        prompt.push_str(&format!("\n\nOutput:\n{}", self.output.trim()));
        prompt
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalActivity {
    pub title: String,
    pub attention_seq: u64,
}
