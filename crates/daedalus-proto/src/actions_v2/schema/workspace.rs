use super::super::{AutomationReport, AutomationRule, AutomationState, HelperLink, SavedScope};
use super::super::{RecoveryEntry, RecoveryOutcome, RecoveryState};
use super::super::{TerminalTask, TerminalTasks};
use super::{Shape, fields, json, object};
use crate::{RecentProject, SetupInspection, terminal_grid::*, types::*};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

shape!(
    u32,
    json!({"type": "integer", "minimum": 0, "maximum": u32::MAX})
);
shape!(
    PaneStatus,
    json!({"anyOf": [
        {"enum": ["starting", "idle", "busy"]},
        fields(json!({"exited": fields(json!({"code": Option::<i32>::shape()}))}))
    ]})
);
shape!(
    AgentState,
    json!({"enum": ["idle", "thinking", "waiting_for_approval", "error"]})
);
shape!(
    StatusLevel,
    json!({"enum": ["info", "ok", "warn", "error"]})
);
shape!(PortSource, json!({"enum": ["docker", "local_process"]}));
shape!(
    MouseTracking,
    json!({"enum": ["Off", "Press", "Button", "Drag", "Any"]})
);
shape!(
    Color,
    json!({"anyOf": [
        {"const": "Default"},
        fields(json!({"Indexed": u8::shape()})),
        fields(json!({"Rgb": {"type": "array", "items": u8::shape(), "minItems": 3, "maxItems": 3}}))
    ]})
);
shape!(CellFlags, String::shape());

impl<A: Shape, B: Shape> Shape for (A, B) {
    fn shape() -> serde_json::Value {
        json!({"type": "array", "prefixItems": [A::shape(), B::shape()], "minItems": 2, "maxItems": 2})
    }
}

record!(SetupInspection {
    commands: Vec<(PaneRole, Vec<String>)>,
    available: Vec<String>,
    dependency_install: Option<Vec<String>>,
    host: String,
    platform: String,
} optional {
    install_commands: BTreeMap<String, Vec<String>>,
    guides: BTreeMap<String, String>,
});

record!(PaneTabActivity {
    attention_seq: u64,
    working_frame: Option<String>,
});

shape!(
    ProgramState,
    json!({"enum": ["idle", "working", "done", "blocked", "error"]})
);
record!(ProgramStatus {
    state: ProgramState,
    revision: u64,
});

record!(PaneSummary {
    id: PaneId,
    workspace_id: WorkspaceId,
    role: PaneRole,
    status: PaneStatus,
    cols: u16,
    rows: u16,
    cwd: Option<PathBuf>,
    last_exit_code: Option<i32>,
    has_failure_trace: bool,
    agent_state: Option<AgentState>,
} optional {
    launch_preset: String,
    tab_activity: PaneTabActivity,
    program_status: ProgramStatus,
    assignment_id: String,
    session_name: String,
    default_shell_fallback: String,
    pinned: bool,
});

record!(GitWorktreeInfo {
    path: PathBuf,
    branch: Option<String>,
    head: String,
    is_primary: bool,
    is_detached: bool,
});

record!(GitWorkspaceStatus {
    is_worktree: bool,
    dirty: bool,
    ahead: u32,
    behind: u32,
});

record!(PortMapping {
    host_port: u16,
    container_port: Option<u16>,
    service: Option<String>,
    source: PortSource,
});

record!(ContainerHealth {
    name: String,
    service: Option<String>,
    state: String,
    health: Option<String>,
    ports: Vec<u16>,
});

record!(ExternalStatus {
    source: String,
    level: StatusLevel,
    label: String,
    detail: Option<String>,
    updated_at_ms: u64,
} optional {
    pane_id: PaneId,
    sequence: u64,
});

record!(CustomAction {
    id: String,
    label: String,
    target: PaneRole,
    command: String,
    shortcut: Option<String>,
});

record!(ProjectInfo {
    repository: Option<PathBuf>,
    tools: Vec<String>,
});

record!(StatusProvider {
    id: String,
    statuses: Vec<String>,
});

record!(SidebarWidget {
    title: String,
    provider: String,
    statuses: Vec<String>,
});

record!(WidgetConfig {} defaulted {
    preset: Option<String>,
    label: Option<String>,
    show_duration: Option<bool>,
    show_warnings: Option<bool>,
});

shape!(
    crate::programs::ProgramReadiness,
    json!({"enum": ["status", "quiet"]})
);
shape!(
    crate::programs::SubmitKey,
    json!({"enum": ["enter", "ctrl-j"]})
);
shape!(
    crate::programs::StopKey,
    json!({"enum": ["escape", "ctrl-c"]})
);
struct PasteDelay;
shape!(
    PasteDelay,
    json!({"type": "integer", "minimum": 0, "maximum": 5000})
);
record!(crate::programs::ProgramPreset {
    id: String, aliases: Vec<String>, icon: String, argv: Vec<String>,
} optional {
    readiness: Option<crate::programs::ProgramReadiness>,
    submit_key: Option<crate::programs::SubmitKey>,
    stop_key: Option<crate::programs::StopKey>,
    paste_delay_ms: Option<PasteDelay>,
});
record!(crate::programs::RoleTemplate {
    role: String,
    program: String,
    instructions: String,
    task: String,
});

record!(WorkspaceManifest {
    agent_preset: Option<String>,
    agent_command: Option<Vec<String>>,
    service_command: Option<Vec<String>>,
    runner_command: Option<Vec<String>>,
    actions: Vec<CustomAction>,
    status_providers: Vec<StatusProvider>,
    sidebar_widgets: Vec<SidebarWidget>,
} optional {
    programs: Vec<crate::programs::ProgramPreset>,
    role_templates: Vec<crate::programs::RoleTemplate>,
    runner_widget: WidgetConfig,
    service_widget: WidgetConfig,
});

record!(WorkspaceInfo {
    id: WorkspaceId,
    name: String,
    root_dir: PathBuf,
    slot_index: u16,
    injected_env: HashMap<String, String>,
    panes: Vec<PaneSummary>,
    default_panes_pending: Option<bool>,
    port_offset: u16,
    compose_project_name: Option<String>,
    git_branch: Option<String>,
    git_status: Option<GitWorkspaceStatus>,
    bound_ports: Vec<PortMapping>,
    containers: Vec<ContainerHealth>,
    external_statuses: Vec<ExternalStatus>,
    manifest: Option<WorkspaceManifest>,
    project: ProjectInfo,
    setup: Option<Vec<crate::project::Assignment>>,
} optional {
    compose_teardown_available: bool,
    stopped: bool,
});

record!(FailureTrace {
    pane_id: PaneId,
    command: Option<String>,
    exit_code: i32,
    cwd: Option<PathBuf>,
    output: String,
    captured_at_ms: u64,
    git_branch: Option<String>,
    git_diff_stat: Option<String>,
} optional {
    runner_assignment: Option<crate::project::Assignment>,
});

record!(RunnerInsight {
    phase: String,
    passed: u32,
    failed: u32,
    warnings: u32,
    elapsed_secs: u64,
    diagnostic: Option<String>,
});

record!(TerminalActivity {
    title: String,
    attention_seq: u64,
});

record!(TerminalModes {
    mouse: MouseTracking,
    sgr_mouse: bool,
    bracketed_paste: bool,
} optional {
    application_cursor: bool,
    alternate_screen: bool,
});

record!(CursorState {
    col: u16,
    row: u16,
    visible: bool,
});

record!(Cell {
    text: String,
    fg: Color,
    bg: Color,
    flags: CellFlags,
    width: u8,
});

record!(LinkSpan {
    start: u16,
    end: u16,
    url: String,
});

record!(ImageFrame {
    png: String,
    duration_ms: u32,
});
record!(ImageAnimation {
    frames: Vec<ImageFrame>,
    playing: bool,
    loops: u32,
    current: u32,
    revision: u64,
} defaulted {
    loading: bool,
    elapsed_ms: u64,
});
record!(InlineImage {
    id: u32,
    col: u16,
    cols: u16,
    rows: u16,
    row_offset: u16,
    png: String,
} defaulted {
    x_offset: u32,
    y_offset: u32,
    z: i32,
} optional {
    animation: Option<ImageAnimation>,
});

record!(GridRow {
    wraps: bool,
    row_index: u16,
    abs_row: u64,
    cells: Vec<Cell>,
} optional {
    images: Vec<InlineImage>,
    links: Vec<LinkSpan>,
    wrap_column: u16,
});

record!(SearchSpan {
    abs_row: u64,
    start_col: u16,
    end_col: u16,
});

record!(SearchMatch {
    abs_row: u64,
    start_col: u16,
    end_col: u16,
} optional {
    continuations: Vec<SearchSpan>,
});

record!(GridSnapshot {
    pane_id: PaneId,
    seq: u64,
    cols: u16,
    rows: u16,
    cursor: CursorState,
    rows_data: Vec<GridRow>,
    scrollback_len: usize,
    history_generation: u64,
} optional {
    terminal_modes: TerminalModes,
    insight: RunnerInsight,
    activity: TerminalActivity,
});

record!(GridDelta {
    pane_id: PaneId,
    seq: u64,
    cols: u16,
    rows: u16,
    cursor: CursorState,
    dirty_rows: Vec<GridRow>,
    history_generation: u64,
    scrollback_len: Option<usize>,
} optional {
    terminal_modes: TerminalModes,
    insight: RunnerInsight,
    activity: TerminalActivity,
});

record!(RecentProject {
    name: String,
    root_dir: PathBuf,
    last_used: u64,
    has_setup: bool,
});

record!(RecoveryState {
    history_enabled: bool,
    entries: Vec<RecoveryEntry>,
} optional {
    tasks: TerminalTasks,
    reopened: BTreeMap<String,String>,
});
record!(RecoveryOutcome {
    pane_id: PaneId,
    pane: Option<PaneSummary>,
    error: Option<String>,
});
record!(RecoveryEntry {
    pane_id: PaneId,
    role: PaneRole,
    name: String,
    cwd: String,
    available: bool,
    history: String,
    resume: Option<String>,
});

record!(super::super::TerminalRecords {
    revision: u64,
    labels: BTreeMap<String,Vec<String>>,
    finished: Vec<super::super::FinishedTerminal>,
});
record!(super::super::FinishedTerminal {
    pane_id: PaneId,
    role: PaneRole,
    code: Option<i32>,
    alias: Option<String>,
    labels: Vec<String>,
    kept: bool,
});
record!(TerminalTasks {
    revision: u64,
    tabs: Vec<TerminalTask>,
    parked: Vec<PaneId>,
    names: BTreeMap<String,String>,
});
record!(TerminalTask {
    id: uuid::Uuid,
    name: String,
    panes: Vec<PaneId>,
    vertical: bool,
    ratio: u16,
});

record!(SavedScope { provider: Option<String>, condition: String });
record!(AutomationRule { id: uuid::Uuid, source: PaneId, trigger: String, action: String, target: Option<PaneId>, enabled: bool, } optional { saved: Option<SavedScope> });

record!(AutomationReport {
    rule: uuid::Uuid,
    at_ms: u64,
    message: String,
});

record!(HelperLink {
    parent: PaneId,
    parent_name: String,
    helper: PaneId,
    name: String,
    stop_with_parent: bool,
    status: String,
});

record!(AutomationState { rules: Vec<AutomationRule>, reports: Vec<AutomationReport>, helpers: Vec<HelperLink>, } optional { saving_available: bool });

record!(crate::task_tree::TaskLayout {
    tasks: TerminalTasks,
    trees: crate::task_tree::Trees,
});
