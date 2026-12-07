use bitflags::bitflags;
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
    /// The capitalised name shown for this role in pane headers and settings.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Service => "Service",
            Self::Runner => "Runner",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Thinking,
    WaitingForApproval,
    Error,
}

impl AgentState {
    pub fn from_cli_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "thinking" => Some(Self::Thinking),
            "waiting" | "approval" | "waiting_for_approval" | "waiting-for-approval" => {
                Some(Self::WaitingForApproval)
            }
            "error" => Some(Self::Error),
            _ => None,
        }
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
    /// Compact activity for Agent tabs, without sending grid contents or terminal titles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_activity: Option<PaneTabActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_preset: Option<String>,
    /// Name of the saved assignment used to launch this terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    /// The failed command's error, returned only when default provisioning started a shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_shell_fallback: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusLevel {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalStatus {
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
        }
    }

    pub fn needs_default_panes(&self) -> bool {
        self.default_panes_pending.unwrap_or(self.panes.is_empty())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct CellFlags: u16 {
        const BOLD          = 1 << 0;
        const ITALIC        = 1 << 1;
        const UNDERLINE     = 1 << 2;
        const INVERSE       = 1 << 3;
        const DIM           = 1 << 4;
        const STRIKETHROUGH = 1 << 5;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Cell {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub flags: CellFlags,
    pub width: u8,
}

/// Maximum visible or page-sized terminal cell count shared by both backends and the daemon.
pub const MAX_TERMINAL_GRID_CELLS: usize = 256 * 1024;

impl Serialize for Cell {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let Cell {
            text,
            fg,
            bg,
            flags,
            width,
        } = self;
        if serializer.is_human_readable() {
            let mut cell = serializer.serialize_struct("Cell", 5)?;
            cell.serialize_field("text", text)?;
            cell.serialize_field("fg", fg)?;
            cell.serialize_field("bg", bg)?;
            cell.serialize_field("flags", flags)?;
            cell.serialize_field("width", width)?;
            cell.end()
        } else {
            // Existing deserializers accept a struct in sequence or map form.
            (text, fg, bg, flags, width).serialize(serializer)
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: " ".to_string(),
            fg: Color::Default,
            bg: Color::Default,
            flags: CellFlags::empty(),
            width: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Half-open cell range of an OSC 8 hyperlink on one physical terminal row.
pub struct LinkSpan {
    pub start: u16,
    pub end: u16,
    pub url: String,
}

impl LinkSpan {
    /// Bound retained memory and snapshot payloads independently of terminal output.
    pub const MAX_PER_ROW: usize = 16;
    pub const MAX_URI_BYTES: usize = 2048;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridRow {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkSpan>,
    #[serde(default)]
    pub wraps: bool,
    /// First unused column at a soft wrap. Older producers omit the boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_column: Option<u16>,
    pub row_index: u16,
    pub abs_row: u64,
    pub cells: Vec<Cell>,
}

/// Navigation offsets for a terminal history page whose size may be cell-limited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPageBounds {
    pub offset_from_bottom: usize,
    pub oldest_offset: usize,
    pub older_offset: usize,
    pub newer_offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CursorState {
    pub col: u16,
    pub row: u16,
    pub visible: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalActivity {
    pub title: String,
    pub attention_seq: u64,
}

/// DEC terminal modes that change how the client delivers input.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalModes {
    pub mouse: MouseTracking,
    pub sgr_mouse: bool,
    pub bracketed_paste: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub application_cursor: bool,
    /// The alternate screen (DECSET 1049) is active. Clients reset scroll,
    /// selection and Find when it changes, because the visible rows belong to
    /// another screen even though saved history was not erased.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alternate_screen: bool,
}

impl TerminalModes {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseTracking {
    #[default]
    Off,
    Press,
    Button,
    Drag,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSnapshot {
    #[serde(default, skip_serializing_if = "TerminalModes::is_default")]
    pub terminal_modes: TerminalModes,
    pub pane_id: PaneId,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor: CursorState,
    pub rows_data: Vec<GridRow>,
    #[serde(default)]
    pub scrollback_len: usize,
    /// Changes when the terminal erases its saved lines.
    #[serde(default)]
    pub history_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insight: Option<RunnerInsight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<TerminalActivity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridDelta {
    #[serde(default, skip_serializing_if = "TerminalModes::is_default")]
    pub terminal_modes: TerminalModes,
    pub pane_id: PaneId,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor: CursorState,
    pub dirty_rows: Vec<GridRow>,
    #[serde(default)]
    pub history_generation: u64,
    /// Older daemons omit history length in incremental updates.
    #[serde(default)]
    pub scrollback_len: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insight: Option<RunnerInsight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<TerminalActivity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSpan {
    pub abs_row: u64,
    pub start_col: u16,
    pub end_col: u16,
}

/// A logical substring match. The first and subsequent row spans use exclusive end columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub abs_row: u64,
    pub start_col: u16,
    pub end_col: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub continuations: Vec<SearchSpan>,
}

const BRACKETED_PASTE_FORBIDDEN: &[&[u8]] = &[b"\x1b[201~", b"\x1b[200~", b"\x9b201~", b"\x9b200~"];

fn strip_bracketed_paste_markers(data: &[u8]) -> Vec<u8> {
    let mut current = data.to_vec();
    loop {
        let mut next = Vec::with_capacity(current.len());
        let mut i = 0;
        let mut removed = false;
        while i < current.len() {
            if let Some(marker) = BRACKETED_PASTE_FORBIDDEN
                .iter()
                .find(|m| current[i..].starts_with(m))
            {
                i += marker.len();
                removed = true;
            } else {
                next.push(current[i]);
                i += 1;
            }
        }
        if !removed {
            return next;
        }
        current = next;
    }
}

/// Paste safely when the terminal does not support bracketed input. Line
/// breaks and tabs become spaces so an untrusted clipboard cannot submit input.
pub fn single_line_paste(data: &[u8]) -> Vec<u8> {
    let data = strip_bracketed_paste_markers(data);
    let text = String::from_utf8_lossy(&data).replace("\r\n", "\n");
    text.chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' | '\t' => Some(' '),
            ch if ch.is_control() => None,
            ch => Some(ch),
        })
        .collect::<String>()
        .into_bytes()
}

/// Wraps input bytes in XTerm bracketed paste markers (`ESC [ 200 ~` ... `ESC [ 201 ~`)
/// so interactive CLI agents (`claude`, `codex`, `agy`) receive multi-line prompts or
/// failure traces without premature newline submission.
///
/// Any embedded 7-bit or 8-bit bracketed paste markers are iteratively stripped first
/// to prevent breakout / command injection.
pub fn wrap_bracketed_paste(data: &[u8]) -> Vec<u8> {
    let sanitized = strip_bracketed_paste_markers(data);
    let mut out = Vec::with_capacity(sanitized.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(&sanitized);
    out.extend_from_slice(b"\x1b[201~");
    out
}
