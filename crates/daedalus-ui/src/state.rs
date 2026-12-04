use std::collections::{HashMap, HashSet};
use std::time::Instant;

use clap::ValueEnum;
use daedalus_proto::{
    AgentState, ContainerHealth, GitWorkspaceStatus, PaneId, PaneRole, PaneStatus, PaneSummary,
    PortMapping, SearchMatch, WorkspaceId,
};
use unicode_segmentation::UnicodeSegmentation;

mod activity;
mod daemon_updates;
mod dialogs;
pub(crate) mod line_cursor;
mod membership;
mod pane;
mod search;
mod widgets;

pub use activity::WorkspaceActivityRow;
pub use dialogs::{
    ActionPaletteState, AgentPickerChoice, AgentReplacement, CloseTerminalModalState,
    CloseWorkspaceControl, CloseWorkspaceModalState, CommandGroup, GlobalCommand, PickerState,
    SessionAction, TerminalMenuAction, WorkspaceLaunchAction, WorktreeControl, WorktreeModalState,
};
pub use pane::PaneViewState;
pub use search::{SearchControl, SearchState};
pub use widgets::WidgetActionOrigin;

#[derive(Clone, Debug)]
pub enum OutputOpener {
    Widget(WidgetActionOrigin),
    WidgetDetails {
        workspace: WorkspaceId,
        widget: Option<String>,
    },
    FailedRun {
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
    },
}

/// Ordered workspace membership. Pane metadata lives in AppState::panes.
pub type WorkspaceView = daedalus_proto::types::Workspace<PaneId>;
pub const WIDGET_ACTION_PROGRESS: &str = "Running widget action…";
pub const FAILURE_FORWARD_SCOPE: &str = "Sends command, output and Git context.";

/// Put the exit status first so it stays visible when a terminal title is clipped.
pub fn terminal_title(label: String, status: PaneStatus) -> String {
    match status {
        PaneStatus::Exited { code: Some(code) } => format!("Exited {code} · {label}"),
        PaneStatus::Exited { code: None } => format!("Exited · {label}"),
        _ => label,
    }
}

/// Directional focus navigation across the fixed 3-pane semantic layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusDirection {
    Left,
    Right,
    Up,
    Down,
}

/// First-class Agent pane CLI presets selectable via `--agent` or the in-app picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, ValueEnum)]
pub enum AgentPreset {
    #[default]
    Agy,
    Claude,
    Codex,
    Shell,
}

impl AgentPreset {
    pub const ALL: [Self; 4] = [Self::Agy, Self::Claude, Self::Codex, Self::Shell];

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Agy => "agy — Antigravity CLI",
            Self::Claude => "claude — Claude Code",
            Self::Codex => "codex — OpenAI Codex CLI",
            Self::Shell => "shell — Interactive Shell",
        }
    }

    pub const fn short_name(&self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Shell => "shell",
        }
    }

    pub fn command(&self) -> Option<Vec<String>> {
        match self {
            Self::Agy => Some(vec!["agy".to_string()]),
            Self::Claude => Some(vec!["claude".to_string()]),
            Self::Codex => Some(vec!["codex".to_string()]),
            Self::Shell => None,
        }
    }

    pub fn from_cli_name(name: &str) -> Option<Self> {
        let canonical = daedalus_proto::canonical_agent_preset(name)?;
        Self::ALL
            .into_iter()
            .find(|preset| preset.short_name() == canonical)
    }

    pub(crate) fn from_executable(program: &str) -> Option<Self> {
        daedalus_proto::agent_launch_preset(program).and_then(Self::from_cli_name)
    }
}

fn remove_last_grapheme(text: &mut String) -> bool {
    let Some((start, _)) = text.grapheme_indices(true).next_back() else {
        return false;
    };
    text.truncate(start);
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Reconnecting,
}

#[derive(Debug)]
pub struct FailureRecipients {
    pub session: uuid::Uuid,
    pub workspace: WorkspaceId,
    pub runner: PaneId,
    pub agents: Vec<PaneId>,
    pub selected: usize,
    pub report_revision: Option<u64>,
}

impl FailureRecipients {
    pub fn title(&self) -> &'static str {
        if self.report_revision.is_some() {
            "Choose failure recipient"
        } else {
            "Send failure to agent"
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        if self.report_revision.is_some() {
            "Select agent"
        } else {
            "Send failure"
        }
    }

    pub fn advance(&mut self, steps: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(steps)
            .min(self.agents.len() - 1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveOverlay {
    FailureRecipients,
    SetupReview,
    WorkspaceForm,
    Settings,
    ActionPalette,
    AgentPicker,
    Worktree,
    CloseWorkspace,
    CloseTerminal,
    LocalAction,
    Search,
}

#[derive(Debug)]
pub struct WorkspaceImageTab {
    pub id: uuid::Uuid,
    pub workspace: WorkspaceId,
    pub path: String,
    pub image: daedalus_proto::rpc::ImagePreview,
    pub selected: bool,
}

impl WorkspaceImageTab {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalTabScope {
    workspace: WorkspaceId,
    pane: PaneId,
    zoomed: bool,
}

/// Top-level UI application state shared between input handling, daemon bridge events, and rendering.
#[derive(Debug)]
pub struct AppState {
    pub persistence_health: Option<daedalus_proto::PersistenceHealth>,
    pub connection: ConnectionState,
    pub workspace_list_loaded: bool,
    pub workspaces: Vec<WorkspaceView>,
    pub active_workspace_id: Option<WorkspaceId>,
    pub panes: HashMap<PaneId, PaneViewState>,
    pub focused_role: PaneRole,
    workspace_focus: HashMap<WorkspaceId, PaneRole>,
    selected_panes: HashMap<(WorkspaceId, PaneRole), PaneId>,
    terminal_navigation: u64,
    terminal_tab_scroll: Option<(TerminalTabScope, f32)>,
    pub hovered_workspace_control: Option<crate::layout::WorkspaceControl>,
    pub hovered_sidebar_sharing: bool,
    pub hovered_sidebar_activity: bool,
    pub hovered_diagnostic_action: Option<crate::settings::Control>,
    pub hovered_terminal_tool: Option<crate::layout::TerminalTool>,
    pub image_preview: Option<WorkspaceImageTab>,
    pub pending_image_preview: Option<(PaneId, uuid::Uuid, String)>,
    pub terminal_resize_ownership: bool,
    pub worktree_discovery_supported: bool,
    pub focused_divider: Option<crate::layout::Divider>,
    pub focused_output_opener: Option<OutputOpener>,
    pub sidebar_override: Option<bool>,
    pub sidebar_panels: [bool; 2],
    pub sidebar_scroll: f32,
    pub zoomed: bool,
    pub remote_host: Option<String>,
    pub failure_recipients: Option<FailureRecipients>,
    pub setup_review: crate::setup_review::SetupReview,
    pub workspace_form: crate::workspace_form::WorkspaceForm,
    pub settings: crate::settings::SettingsDialog,
    pub agent_board: crate::agent_board::AgentBoard,
    pub workspace_widgets: HashMap<WorkspaceId, crate::workspace_widgets::WorkspaceWidgets>,
    pub workbench_capable: bool,
    pub workspace_activity_supported: bool,
    pub workbench: Option<(WorkspaceId, daedalus_proto::workbench::WorkbenchState)>,
    pub widget_results: Vec<daedalus_proto::workbench::WidgetSnapshot>,
    pub workbench_repo_update: bool,
    pub recap: crate::recap::Recap,
    pub test_workspaces: HashSet<WorkspaceId>,
    pub reduced_motion: bool,
    pub session_names: HashMap<PaneId, String>,
    pub action_palette: ActionPaletteState,
    pub picker: PickerState,
    pub worktree_modal: WorktreeModalState,
    pub close_modal: CloseWorkspaceModalState,
    pub terminal_close_modal: CloseTerminalModalState,
    pub local_prompt: Option<Box<daedalus_proto::actions_v2::client_local::Prompt>>,
    pub local_prompt_approve_focused: bool,
    pub local_prompt_scroll: usize,
    pub local_prompt_scroll_limit: usize,
    pub search: Option<SearchState>,
    pub spawning_workspaces: HashSet<WorkspaceId>,
    pub toast: Option<(String, bool, Instant)>,
    pub toast_widget_level: Option<daedalus_proto::StatusLevel>,
    toast_paused_at: Option<Instant>,
    pub pending_widget_actions: HashMap<WorkspaceId, crate::bridge::WorkbenchOperation>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn persistence_warning(&self) -> Option<&'static str> {
        self.persistence_health
            .and_then(daedalus_proto::PersistenceHealth::warning)
    }

    /// Frontmost input surface in the same order as visual overlays.
    pub fn active_overlay(&self) -> Option<ActiveOverlay> {
        [
            (self.local_prompt.is_some(), ActiveOverlay::LocalAction),
            (
                self.failure_recipients.is_some(),
                ActiveOverlay::FailureRecipients,
            ),
            (self.setup_review.open, ActiveOverlay::SetupReview),
            (self.workspace_form.open, ActiveOverlay::WorkspaceForm),
            (self.settings.open, ActiveOverlay::Settings),
            (self.action_palette.open, ActiveOverlay::ActionPalette),
            (self.picker.open, ActiveOverlay::AgentPicker),
            (self.worktree_modal.open, ActiveOverlay::Worktree),
            (self.close_modal.open, ActiveOverlay::CloseWorkspace),
            (
                self.terminal_close_modal.target.is_some(),
                ActiveOverlay::CloseTerminal,
            ),
            (self.search.is_some(), ActiveOverlay::Search),
        ]
        .into_iter()
        .find_map(|(open, overlay)| open.then_some(overlay))
    }

    pub fn has_input_overlay(&self) -> bool {
        self.active_overlay().is_some()
    }

    pub fn can_create_worktree(&self) -> bool {
        self.connection == ConnectionState::Connected
            && self.worktree_modal.open
            && !self.worktree_modal.submitting
            && !self.worktree_modal.branch_input.trim().is_empty()
    }

    pub fn new() -> Self {
        Self {
            persistence_health: None,
            connection: ConnectionState::Connecting,
            workspace_list_loaded: false,
            workspaces: Vec::new(),
            active_workspace_id: None,
            panes: HashMap::new(),
            focused_role: PaneRole::Agent,
            hovered_workspace_control: None,
            hovered_sidebar_sharing: false,
            hovered_sidebar_activity: false,
            hovered_diagnostic_action: None,
            hovered_terminal_tool: None,
            image_preview: None,
            pending_image_preview: None,
            terminal_resize_ownership: false,
            worktree_discovery_supported: false,
            focused_divider: None,
            focused_output_opener: None,
            sidebar_override: None,
            sidebar_panels: [false; 2],
            sidebar_scroll: 0.,
            workspace_focus: HashMap::new(),
            selected_panes: HashMap::new(),
            terminal_navigation: 0,
            terminal_tab_scroll: None,
            zoomed: true,
            remote_host: None,
            failure_recipients: None,
            setup_review: Default::default(),
            workspace_form: Default::default(),
            settings: Default::default(),
            agent_board: Default::default(),
            workspace_widgets: HashMap::new(),
            workbench_capable: false,
            workspace_activity_supported: false,
            workbench: None,
            widget_results: Vec::new(),
            workbench_repo_update: false,
            recap: Default::default(),
            test_workspaces: HashSet::new(),
            reduced_motion: false,
            session_names: HashMap::new(),
            action_palette: ActionPaletteState::default(),
            picker: PickerState::default(),
            worktree_modal: WorktreeModalState::default(),
            close_modal: CloseWorkspaceModalState::default(),
            terminal_close_modal: CloseTerminalModalState::default(),
            local_prompt: None,
            local_prompt_approve_focused: false,
            local_prompt_scroll: 0,
            local_prompt_scroll_limit: 0,
            search: None,
            spawning_workspaces: HashSet::new(),
            toast: None,
            toast_widget_level: None,
            toast_paused_at: None,
            pending_widget_actions: HashMap::new(),
        }
    }

    /// Toggles the scrollback search overlay for `pane_id`, closing modals if opening.
    pub fn toggle_search(&mut self, pane_id: PaneId) {
        self.advance_terminal_navigation();
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.pane_id == pane_id)
        {
            self.search = None;
        } else {
            self.action_palette.close();
            self.picker.close();
            self.worktree_modal.close();
            self.close_modal.close();
            self.search = Some(SearchState::new(pane_id));
        }
    }

    pub fn focus_clicked_pane(&mut self, role: PaneRole) {
        self.advance_terminal_navigation();
        if self.focused_role != role {
            self.terminal_tab_scroll = None;
        }
        if self
            .search
            .as_ref()
            .is_some_and(|s| Some(s.pane_id) != self.pane_id_for_role(role))
        {
            self.close_search();
        }
        self.focused_role = role;
    }

    pub fn close_search(&mut self) {
        self.search = None;
    }

    /// Applies `SearchResults` to `self.search` only when `pane_id` and `generation` match
    /// an active non-empty query.
    pub fn apply_search_results(
        &mut self,
        pane_id: PaneId,
        generation: u64,
        total_scrollback: usize,
        matches: Vec<SearchMatch>,
    ) -> bool {
        let Some(ref mut search) = self.search else {
            return false;
        };
        if search.pane_id != pane_id {
            return false;
        }
        search.apply_results(generation, total_scrollback, matches)
    }

    /// Returns an active workspace whose default panes need starting or resuming.
    pub fn active_dormant_workspace(&self) -> Option<&WorkspaceView> {
        self.active_workspace()
            .filter(|ws| ws.needs_default_panes() && !self.spawning_workspaces.contains(&ws.id))
    }

    /// Marks `workspace_id` as having an in-flight `EnsureWorkspacePanes` request.
    /// Returns `true` if it was not already marked.
    pub fn mark_workspace_spawning(&mut self, workspace_id: WorkspaceId) -> bool {
        self.spawning_workspaces.insert(workspace_id)
    }

    pub fn finish_workspace_spawning(&mut self, workspace_id: WorkspaceId, complete: bool) {
        if complete && let Some(ws) = self.workspaces.iter_mut().find(|ws| ws.id == workspace_id) {
            ws.default_panes_pending = Some(false);
        }
        self.spawning_workspaces.remove(&workspace_id);
    }

    /// Status and recovery guidance shared by the visible terminal and the screen reader.
    pub fn terminal_guidance(
        &self,
        role: PaneRole,
    ) -> Option<(&'static str, Option<&'static str>)> {
        if self.connection != ConnectionState::Connected
            || role != self.focused_role
            || self.pane_id_for_role(role).is_some()
        {
            return None;
        }
        let Some(workspace) = self.active_workspace() else {
            return (self.workspace_list_loaded && self.workspaces.is_empty()).then_some((
                "No workspaces open",
                Some("Choose Workspaces → + Workspace."),
            ));
        };
        if self.spawning_workspaces.contains(&workspace.id) {
            return Some(("Starting terminals…", None));
        }
        if workspace.needs_default_panes() {
            return Some((
                "Default terminals are still pending",
                Some("Choose Launch → Start default terminals."),
            ));
        }
        let title = if workspace.panes.is_empty() {
            "No terminals open"
        } else {
            match role {
                PaneRole::Agent => "No agent terminal open",
                PaneRole::Service => "No service terminal open",
                PaneRole::Runner => "No runner terminal open",
            }
        };
        Some((title, Some("Choose Launch to start a session.")))
    }

    /// Opens the Agent preset picker modal while ensuring other modals are closed.
    pub fn open_picker_with(&mut self, preset: AgentPreset) {
        self.worktree_modal.close();
        self.close_modal.close();
        self.action_palette.close();
        self.picker.open_with(preset);
        self.picker.set_target(
            self.active_workspace_id
                .map(|id| (id, self.pane_id_for_role(PaneRole::Agent))),
        );
    }

    /// Opens the Git worktree creator modal while ensuring other modals are closed.
    pub fn open_worktree_modal(&mut self) {
        self.action_palette.close();
        self.picker.close();
        self.close_modal.close();
        self.worktree_modal.open();
    }

    fn retire_workspace_navigation(&mut self) {
        self.terminal_tab_scroll = None;
        self.image_preview = None;
        self.picker.close();
        self.worktree_modal.close();
        self.terminal_close_modal.close();
        self.advance_terminal_navigation();
    }

    /// Toggles the Git worktree creator modal, closing other modals if opening.
    pub fn toggle_worktree_modal(&mut self) {
        if self.worktree_modal.open {
            self.worktree_modal.close();
        } else {
            self.open_worktree_modal();
        }
    }

    /// Opens the Close Workspace confirmation modal for `workspace_id`, closing other modals/search.
    pub fn open_close_modal_for_workspace(&mut self, workspace_id: WorkspaceId) -> bool {
        let Some(ws) = self
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace_id)
            .cloned()
        else {
            return false;
        };
        self.action_palette.close();
        self.picker.close();
        self.worktree_modal.close();
        self.close_search();
        self.close_modal.open_for_workspace(&ws);
        self.close_modal.workspace_name =
            crate::sidebar_content::workspace_display_label(&ws, &self.workspaces);
        true
    }

    pub fn workspaces_in_sidebar_order(&self) -> Vec<&WorkspaceView> {
        crate::sidebar_content::repository_groups(&self.workspaces)
            .into_iter()
            .flat_map(|(_, indices)| indices)
            .map(|index| &self.workspaces[index])
            .collect()
    }

    /// Select the current workspace's failure first, then advance through failures in sidebar order.
    pub fn next_failed_workspace(&self) -> Option<WorkspaceId> {
        let order = self.workspaces_in_sidebar_order();
        let start = order
            .iter()
            .position(|ws| Some(ws.id) == self.active_workspace_id)
            .map_or(0, |current| {
                let failure = self.failed_runner(order[current]);
                current + usize::from(failure.is_some() && failure == self.focused_pane_id())
            });
        order[start..]
            .iter()
            .chain(&order[..start])
            .find(|ws| self.failed_runner(ws).is_some())
            .map(|ws| ws.id)
    }

    /// Cycles the active workspace forward (`delta > 0`) or backward (`delta < 0`), wrapping cleanly.
    pub fn cycle_workspace(&mut self, delta: isize) -> Option<WorkspaceId> {
        let next = self.adjacent_workspace(delta)?;
        self.select_workspace(next);
        Some(next)
    }

    pub fn adjacent_workspace(&self, delta: isize) -> Option<WorkspaceId> {
        let order = self.workspaces_in_sidebar_order();
        let len = order.len();
        if len == 0 {
            return None;
        }
        let next_idx = match self
            .active_workspace_id
            .and_then(|id| order.iter().position(|ws| ws.id == id))
        {
            Some(idx) => (idx + delta.rem_euclid(len as isize) as usize) % len,
            None if delta < 0 => len - 1,
            None => 0,
        };
        Some(order[next_idx].id)
    }

    pub fn select_workspace(&mut self, id: WorkspaceId) {
        if self.active_workspace_id == Some(id) {
            return;
        }
        if let Some(previous) = self.active_workspace_id {
            self.workspace_focus.insert(previous, self.focused_role);
        }
        self.retire_workspace_navigation();
        self.focused_role = self
            .workspace_focus
            .get(&id)
            .copied()
            .unwrap_or(PaneRole::Agent);
        self.agent_board.scope.retire();
        self.active_workspace_id = Some(id);
        self.focus_available_session();
        self.failure_recipients = None;
        self.recap.select(Some(id));
        if !self.settings.is_local_preferences() {
            self.settings.open = false;
        }
        self.action_palette.close();
        self.close_search();
    }

    /// Repeating a role shortcut visits each live terminal assigned to that role.
    pub fn focus_role_shortcut(&mut self, role: PaneRole) {
        self.advance_terminal_navigation();
        self.terminal_tab_scroll = None;
        if self.focused_role == role
            && let Some(ws) = self.active_workspace()
            && let Some(current) = self.pane_id_for_role(role)
        {
            let next = {
                let mut candidates = self.workspace_panes(ws).filter(|pane| pane.role == role);
                let first = candidates.clone().next().map(|pane| pane.id);
                candidates.find(|pane| pane.id == current);
                candidates.next().map(|pane| pane.id).or(first)
            };
            if let Some(next) = next {
                self.selected_panes.insert((ws.id, role), next);
            }
        }
        self.focused_role = role;
        self.close_search();
    }

    pub fn workspace_panes<'a>(
        &'a self,
        workspace: &'a WorkspaceView,
    ) -> impl DoubleEndedIterator<Item = &'a PaneSummary> + Clone {
        workspace
            .panes
            .iter()
            .filter_map(|id| self.panes.get(id).map(|pane| &pane.summary))
    }

    /// Prioritizes any live agent awaiting input over the latest agent's state.
    pub fn workspace_agent_state(&self, ws: &WorkspaceView) -> Option<AgentState> {
        let mut agents = self
            .workspace_panes(ws)
            .rev()
            .filter(|pane| pane.role == PaneRole::Agent);
        if agents.clone().any(|pane| {
            !matches!(pane.status, PaneStatus::Exited { .. })
                && pane.agent_state == Some(AgentState::WaitingForApproval)
        }) {
            return Some(AgentState::WaitingForApproval);
        }
        agents
            .next()?
            .agent_state
            .filter(|state| *state != AgentState::WaitingForApproval)
    }

    pub fn apply_agent_state(
        &mut self,
        _workspace_id: WorkspaceId,
        pane_id: PaneId,
        state: AgentState,
    ) {
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.summary.agent_state = Some(state);
        }
    }

    /// Updates runtime ports, containers, and git metadata for `workspace_id`.
    pub fn apply_workspace_runtime(
        &mut self,
        workspace_id: WorkspaceId,
        bound_ports: Vec<PortMapping>,
        containers: Vec<ContainerHealth>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) {
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
            ws.bound_ports = bound_ports;
            ws.containers = containers;
            ws.git_status = git_status;
            ws.git_branch = git_branch;
        }
        if self.close_modal.workspace_id == Some(workspace_id) {
            self.refresh_close_workspace();
        }
    }

    pub fn active_test_workspace(&self) -> Option<WorkspaceId> {
        self.active_workspace_id.filter(|id| {
            self.connection == ConnectionState::Connected && self.test_workspaces.contains(id)
        })
    }

    pub fn active_workspace(&self) -> Option<&WorkspaceView> {
        let id = self.active_workspace_id?;
        self.workspaces.iter().find(|ws| ws.id == id)
    }

    pub fn active_actions(&self) -> &[daedalus_proto::CustomAction] {
        self.active_workspace()
            .and_then(|ws| ws.manifest.as_ref())
            .map(|m| m.actions.as_slice())
            .unwrap_or_default()
    }

    pub fn global_palette_commands(&self) -> Vec<GlobalCommand> {
        use GlobalCommand::*;

        let workspace = self.active_workspace().is_some();
        let connected = self.connection == ConnectionState::Connected;
        let board = crate::agent_board::is_visible(self);
        let terminal = !board && self.focused_pane_id().is_some();
        let image_selected = self.image_preview_selected();
        let query = self.action_palette.query.trim().to_lowercase();
        let mut commands: Vec<_> = [
            (Terminals, board),
            (NewWorkspace, true),
            (WorkspaceSettings, true),
            (AgentBoard, workspace && !board),
            (NewWorktree, connected && workspace),
            (WorkspaceActions, connected && workspace),
            (
                WorkspaceActivity,
                connected && workspace && self.workspace_activity_supported,
            ),
            (WorkspaceSessions, connected && workspace),
            (RunTests, self.active_test_workspace().is_some()),
            (NextWorkspace, self.workspaces.len() > 1),
            (PreviousWorkspace, self.workspaces.len() > 1),
            (
                SidebarPanel(crate::sidebar_content::SidebarPanel::Details),
                workspace,
            ),
            (
                SidebarPanel(crate::sidebar_content::SidebarPanel::RecentActions),
                workspace,
            ),
            (SearchTerminal, connected && terminal),
            (AddTerminal, connected && workspace),
            (ToggleTerminalLayout, workspace && !board),
            (ResizeTerminalSplits, workspace && !board && !self.zoomed),
            (
                TakeTerminalResizeOwnership,
                connected && terminal && self.terminal_resize_ownership,
            ),
            (
                ShowImagePreview,
                !board && self.image_preview_tab().is_some(),
            ),
            (CloseTerminal, connected && terminal && !image_selected),
            (CloseImagePreview, terminal && image_selected),
            (ForwardControlK, connected && terminal),
            (SwitchTheme(self.settings.diagnostics.theme), true),
            (ToggleWorkspaceSidebar, true),
        ]
        .into_iter()
        .filter_map(|(command, enabled)| (enabled && command.matches(&query)).then_some(command))
        .collect();
        commands.sort_by_key(|command| match command.group() {
            CommandGroup::Terminal => u8::from(!terminal),
            CommandGroup::Workspace => u8::from(terminal),
            CommandGroup::App => 2,
        });
        commands
    }

    pub fn refresh_command_palette(&mut self) {
        if !self.action_palette.open || !self.action_palette.global {
            return;
        }
        let context = (self.active_workspace_id, self.focused_pane_id());
        let commands = self.global_palette_commands();
        let palette = &mut self.action_palette;
        let selected = palette.commands.get(palette.selected_index);
        let pane_changed = context.1 != palette.context.1;
        let selection = selected
            .filter(|command| !pane_changed || command.group() != CommandGroup::Terminal)
            .filter(|_| context.0 == palette.context.0)
            .and_then(|selected| commands.iter().position(|command| command == selected));
        palette.context = context;
        palette.commands = commands;
        palette.selected_index = selection.unwrap_or_default();
        if selection.is_none() {
            palette.query_focused = true;
        }
    }

    pub fn terminal_tool_enabled(&self, tool: crate::layout::TerminalTool) -> bool {
        use crate::layout::TerminalTool;
        let Some(pane) = self.pane_for_role(self.focused_role) else {
            return false;
        };
        let connected = self.connection == ConnectionState::Connected;
        match tool {
            TerminalTool::Find => connected,
            TerminalTool::Older => {
                connected
                    && (pane.scrollback_len > 0
                        || pane.viewport_rows.len() > pane.history_page_rows())
            }
            TerminalTool::Live => !pane.follows_live() || pane.requested_scroll_offset != 0,
            TerminalTool::Actions => true,
            TerminalTool::TakeSize => connected && self.terminal_resize_ownership,
        }
    }

    pub fn palette_len(&self) -> usize {
        if self.action_palette.global {
            return self.action_palette.commands.len();
        }
        self.action_palette
            .session_actions
            .as_ref()
            .map_or(self.action_palette.manifest_actions.len(), Vec::len)
    }

    pub fn open_action_palette(&mut self) {
        self.picker.close();
        self.worktree_modal.close();
        self.close_modal.close();
        self.close_search();
        self.action_palette.open();
        self.action_palette.context.0 = self.active_workspace_id;
        self.action_palette.manifest_actions = self.active_actions().to_vec();
    }

    pub fn active_workspace_mut(&mut self) -> Option<&mut WorkspaceView> {
        let id = self.active_workspace_id?;
        self.workspaces.iter_mut().find(|ws| ws.id == id)
    }

    pub fn pane_id_for_role(&self, role: PaneRole) -> Option<PaneId> {
        self.pane_id_in_workspace(self.active_workspace()?, role)
    }

    fn pane_id_in_workspace(&self, ws: &WorkspaceView, role: PaneRole) -> Option<PaneId> {
        if let Some(id) = self.selected_panes.get(&(ws.id, role))
            && self
                .workspace_panes(ws)
                .any(|pane| pane.id == *id && pane.role == role)
        {
            return Some(*id);
        }
        self.workspace_panes(ws)
            .rev()
            .find(|pane| pane.role == role)
            .map(|pane| pane.id)
    }

    pub fn pane_for_role(&self, role: PaneRole) -> Option<&PaneViewState> {
        let id = self.pane_id_for_role(role)?;
        self.panes.get(&id)
    }

    pub fn pane_for_role_mut(&mut self, role: PaneRole) -> Option<&mut PaneViewState> {
        let id = self.pane_id_for_role(role)?;
        self.panes.get_mut(&id)
    }

    pub fn recap_rows(&self, ws: &WorkspaceView) -> Vec<crate::recap::RecapEntry> {
        let mut rows = self.recap.entries(ws.id);
        if rows.iter().any(|row| row.pane.is_some()) {
            let tabs = self.terminal_tabs(ws);
            for row in &mut rows {
                if let Some(id) = row.pane {
                    if let Some((_, title)) = tabs.iter().find(|(pane, _)| *pane == id) {
                        row.label = format!("{title} · {}", row.label);
                    } else {
                        row.pane = None;
                    }
                }
            }
        }
        rows
    }

    pub fn recap_row_target(
        &self,
        row: &crate::recap::RecapEntry,
    ) -> Option<(WorkspaceId, PaneRole, PaneId)> {
        let ws = self.active_workspace()?;
        let id = row.pane?;
        let role = self.workspace_panes(ws).find(|pane| pane.id == id)?.role;
        self.recap_rows(ws)
            .contains(row)
            .then_some((ws.id, role, id))
    }

    pub fn focus_recap_row(&mut self, row: &crate::recap::RecapEntry) -> bool {
        let Some((workspace, role, pane)) = self.recap_row_target(row) else {
            return false;
        };
        self.select_session(workspace, role, pane);
        self.recap.keyboard_row = None;
        true
    }

    /// Count all panes with the same default name, including panes with a saved name.
    pub(crate) fn terminal_names(&self, ws: &WorkspaceView) -> Vec<(PaneId, String)> {
        let base_name = |pane: &PaneSummary| match pane.role {
            PaneRole::Agent => match self.panes.get(&pane.id).and_then(|p| p.agent_preset) {
                Some(AgentPreset::Claude) => "Claude",
                Some(AgentPreset::Codex) => "Codex",
                Some(AgentPreset::Agy) => "Antigravity",
                _ => "Agent",
            },
            PaneRole::Service => "Service",
            PaneRole::Runner => self
                .panes
                .get(&pane.id)
                .and_then(|view| view.cargo_preset)
                .map_or("Runner", crate::assignments::CargoPreset::label),
        };
        let mut totals = HashMap::new();
        let mut ordinals = HashMap::new();
        for pane in self.workspace_panes(ws) {
            *totals.entry(base_name(pane)).or_insert(0usize) += 1;
        }
        self.workspace_panes(ws)
            .map(|pane| {
                let base = base_name(pane);
                let ordinal = ordinals.entry(base).or_insert(0usize);
                *ordinal += 1;
                let name = self
                    .session_name(pane.id)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        if totals[base] > 1 {
                            format!("{base} {ordinal}")
                        } else {
                            base.to_owned()
                        }
                    });
                (pane.id, name)
            })
            .collect()
    }

    pub fn terminal_tabs(&self, ws: &WorkspaceView) -> Vec<(PaneId, String)> {
        self.terminal_names(ws)
            .into_iter()
            .map(|(id, name)| (id, terminal_title(name, self.panes[&id].summary.status)))
            .collect()
    }

    pub fn can_close_terminal(&self, id: PaneId) -> bool {
        self.connection == ConnectionState::Connected
            && self.panes.contains_key(&id)
            && self
                .active_workspace()
                .is_some_and(|workspace| workspace.panes.contains(&id))
    }

    pub fn closing_terminal_notice(&self) -> &'static str {
        let exited = self
            .terminal_close_modal
            .target
            .and_then(|id| self.panes.get(&id))
            .is_some_and(|pane| matches!(pane.summary.status, PaneStatus::Exited { .. }));
        if exited {
            "This terminal has already exited."
        } else {
            "The daemon will stop this terminal’s process."
        }
    }

    pub fn closing_terminal_label(&self) -> Option<String> {
        let target = self.terminal_close_modal.target?;
        self.terminal_label(target)
    }

    pub fn terminal_replacement_impact(&self, pane: PaneId) -> Option<String> {
        let name = self.terminal_label(pane)?;
        let terminal = self.panes.get(&pane)?;
        Some(
            if matches!(terminal.summary.status, PaneStatus::Exited { .. }) {
                format!("{name} has already exited.")
            } else {
                format!("Replacing stops {name}’s process.")
            },
        )
    }

    pub fn terminal_label(&self, target: PaneId) -> Option<String> {
        self.terminal_tabs(self.active_workspace()?)
            .into_iter()
            .find_map(|(id, name)| (id == target).then_some(name))
    }

    pub fn remove_session(&mut self, id: PaneId) {
        if self.terminal_close_modal.target == Some(id) {
            self.terminal_close_modal.close();
        }
        let focused = self.focused_pane_id() == Some(id);
        self.session_names.remove(&id);
        self.panes.remove(&id);
        self.selected_panes.retain(|_, pane| *pane != id);
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.pane_id == id)
        {
            self.close_search();
        }
        let mut adjacent = None;
        for ws in &mut self.workspaces {
            if let Some(index) = ws.panes.iter().position(|pane| *pane == id) {
                ws.panes.remove(index);
                if focused && self.zoomed {
                    // Keep the next tab under the same pointer; at the end, step left.
                    adjacent = ws
                        .panes
                        .get(index)
                        .or_else(|| ws.panes.last())
                        .and_then(|id| self.panes.get(id))
                        .map(|pane| (ws.id, pane.summary.role, pane.summary.id));
                }
                break;
            }
        }
        if let Some((workspace, role, pane)) = adjacent {
            self.select_session_automatically(workspace, role, pane);
        } else if focused {
            self.focus_available_session();
        }
    }

    fn focus_available_session(&mut self) {
        if self.focused_pane_id().is_none()
            && let Some(pane) = self
                .active_workspace()
                .and_then(|ws| self.workspace_panes(ws).next())
        {
            self.focused_role = pane.role;
        }
    }

    pub fn select_role_pane(&mut self, workspace: WorkspaceId, role: PaneRole, pane: PaneId) {
        self.selected_panes.insert((workspace, role), pane);
    }

    pub fn select_session(&mut self, workspace: WorkspaceId, role: PaneRole, pane: PaneId) {
        self.advance_terminal_navigation();
        self.select_session_automatically(workspace, role, pane);
    }

    pub fn image_preview_tab(&self) -> Option<&WorkspaceImageTab> {
        self.image_preview.as_ref().filter(|tab| {
            self.active_workspace_id == Some(tab.workspace) && self.focused_pane_id().is_some()
        })
    }

    pub fn image_preview_selected(&self) -> bool {
        self.image_preview_tab().is_some_and(|tab| tab.selected)
    }

    pub fn advance_terminal_navigation(&mut self) -> u64 {
        if let Some(tab) = &mut self.image_preview {
            tab.selected = false;
        }
        self.focused_output_opener = None;
        self.pending_image_preview = None;
        self.terminal_navigation = self.terminal_navigation.wrapping_add(1);
        self.terminal_navigation
    }

    pub fn terminal_navigation(&self) -> u64 {
        self.terminal_navigation
    }

    pub fn terminal_tab_scope(&self) -> Option<TerminalTabScope> {
        Some(TerminalTabScope {
            workspace: self.active_workspace_id?,
            pane: self.focused_pane_id()?,
            zoomed: self.zoomed,
        })
    }

    pub fn terminal_tab_offset(&self) -> Option<f32> {
        let (scope, offset) = self.terminal_tab_scroll?;
        (self.terminal_tab_scope() == Some(scope)).then_some(offset)
    }

    pub fn set_terminal_tab_offset(&mut self, offset: f32) {
        self.terminal_tab_scroll = self.terminal_tab_scope().map(|scope| (scope, offset));
    }

    pub fn launch_selection_is_current(&self, workspace: WorkspaceId, navigation: u64) -> bool {
        self.active_workspace_id == Some(workspace) && self.terminal_navigation == navigation
    }

    pub fn select_session_automatically(
        &mut self,
        workspace: WorkspaceId,
        role: PaneRole,
        pane: PaneId,
    ) {
        self.select_role_pane(workspace, role, pane);
        if self.active_workspace_id == Some(workspace) {
            self.terminal_tab_scroll = None;
            self.focused_role = role;
            self.close_search();
        } else {
            self.workspace_focus.insert(workspace, role);
        }
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.pane_id_for_role(self.focused_role)
    }

    pub fn failure_recipient_choices(&self) -> Result<FailureRecipients, &'static str> {
        let ws = self
            .active_workspace()
            .ok_or("Workspace is not available")?;
        let runner = self
            .pane_id_for_role(PaneRole::Runner)
            .ok_or("Runner pane is not available")?;
        self.failure_recipient_choices_for(ws.id, runner)
    }

    pub fn failure_recipient_choices_for(
        &self,
        workspace: WorkspaceId,
        runner: PaneId,
    ) -> Result<FailureRecipients, &'static str> {
        let ws = self.runner_failure_workspace(workspace, runner)?;
        let agents: Vec<_> = self.failure_agents(ws).map(|pane| pane.id).collect();
        if agents.is_empty() {
            return Err("No live agent is available");
        }
        let current = self.pane_id_for_role(PaneRole::Agent);
        let selected = agents
            .iter()
            .position(|id| Some(*id) == current)
            .unwrap_or(0);
        Ok(FailureRecipients {
            session: uuid::Uuid::new_v4(),
            workspace: ws.id,
            runner,
            agents,
            selected,
            report_revision: None,
        })
    }

    fn runner_failure_workspace(
        &self,
        workspace: WorkspaceId,
        runner: PaneId,
    ) -> Result<&WorkspaceView, &'static str> {
        let ws = self
            .active_workspace()
            .filter(|ws| ws.id == workspace)
            .ok_or("The source workspace has changed")?;
        if !self.workspace_panes(ws).any(|pane| {
            pane.id == runner && pane.role == PaneRole::Runner && pane.has_failure_trace
        }) {
            return Err("No failure trace captured in Runner pane yet");
        }
        Ok(ws)
    }

    fn failure_agents<'a>(
        &'a self,
        workspace: &'a WorkspaceView,
    ) -> impl Iterator<Item = &'a PaneSummary> {
        self.workspace_panes(workspace).filter(|pane| {
            pane.role == PaneRole::Agent && !matches!(pane.status, PaneStatus::Exited { .. })
        })
    }

    pub fn open_runner_report(
        &mut self,
        workspace: WorkspaceId,
        trace: daedalus_proto::FailureTrace,
    ) {
        let default = self
            .runner_failure_workspace(workspace, trace.pane_id)
            .ok()
            .and_then(|current| {
                let mut agents = self.failure_agents(current);
                let first = agents.next()?;
                agents.next().is_none().then_some(first.id)
            });
        let rerun_available = trace.runner_assignment.as_ref().is_some_and(|assignment| {
            assignment.role == PaneRole::Runner
                && self.active_workspace().is_some_and(|current| {
                    current.id == workspace
                        && current
                            .setup
                            .as_ref()
                            .is_some_and(|saved| saved.contains(assignment))
                })
        });
        self.settings.open_runner_failure(workspace, trace);
        if !rerun_available {
            self.settings.runner_assignment = None;
        }
        self.settings.runner_recipient = default;
    }

    pub fn runner_report_recipient(&self) -> Result<Option<PaneId>, &'static str> {
        let (workspace, runner) = self
            .settings
            .runner_output_source()
            .ok_or("This Runner failure is no longer available.")?;
        let current = self
            .runner_failure_workspace(workspace, runner)
            .map_err(|_| "This Runner failure is no longer available.")?;
        let mut agents = self.failure_agents(current);
        let first = agents
            .next()
            .ok_or("Start an Agent to forward this failure.")?;
        if let Some(selected) = self.settings.runner_recipient {
            return (first.id == selected || agents.any(|agent| agent.id == selected))
                .then_some(Some(selected))
                .ok_or("The selected Agent is no longer available.");
        }
        Ok(None)
    }

    pub fn runner_report_recipient_name(&self) -> String {
        if let Ok(Some(agent)) = self.runner_report_recipient()
            && let Some(workspace) = self.active_workspace()
        {
            let names = self.terminal_names(workspace);
            if let Some((_, name)) = names.iter().find(|(pane, _)| *pane == agent) {
                if names
                    .iter()
                    .any(|(pane, other)| *pane != agent && other == name)
                {
                    return format!("{name} · {}", agent.short());
                }
                return name.clone();
            }
        }
        "Select an agent".into()
    }

    pub fn validate_failure_recipient(
        &self,
        choices: &FailureRecipients,
    ) -> Result<PaneId, &'static str> {
        let ws = self
            .active_workspace()
            .filter(|ws| ws.id == choices.workspace)
            .ok_or("The source workspace has changed")?;
        if !self.workspace_panes(ws).any(|pane| {
            pane.role == PaneRole::Runner && pane.id == choices.runner && pane.has_failure_trace
        }) {
            return Err("The original Runner failure is no longer available");
        }
        choices
            .agents
            .get(choices.selected)
            .copied()
            .filter(|id| {
                self.workspace_panes(ws).any(|pane| {
                    pane.id == *id
                        && pane.role == PaneRole::Agent
                        && !matches!(pane.status, PaneStatus::Exited { .. })
                })
            })
            .ok_or("The selected agent is no longer available")
    }

    pub fn session_name(&self, pane: PaneId) -> Option<&str> {
        self.panes
            .get(&pane)
            .and_then(|view| view.summary.session_name.as_deref())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| self.session_names.get(&pane).map(String::as_str))
    }

    pub(crate) fn recipient_name(&self, agent: PaneId) -> &str {
        self.session_name(agent).unwrap_or("Agent")
    }

    pub fn failure_recipient_label(&self, agent: PaneId) -> String {
        format!("{} · {}", self.recipient_name(agent), agent.short())
    }

    /// A successful latest runner takes precedence over older failures in the sidebar.
    pub fn sidebar_runner_passed(&self, ws: &WorkspaceView) -> bool {
        self.workspace_panes(ws)
            .rev()
            .find(|pane| pane.role == PaneRole::Runner)
            .is_some_and(|pane| match pane.status {
                PaneStatus::Exited { code: Some(code) } => code == 0,
                _ => pane.last_exit_code == Some(0),
            })
    }

    pub fn sidebar_failed_runner(&self, ws: &WorkspaceView) -> Option<PaneId> {
        if self.sidebar_runner_passed(ws) {
            return None;
        }
        self.failed_runner(ws)
    }

    pub fn output_focus_target(
        &self,
        layout: &crate::layout::WorkspaceLayout,
    ) -> Option<(crate::layout::HitTarget, crate::layout::Rect)> {
        use crate::layout::HitTarget;
        match self.focused_output_opener.as_ref()? {
            OutputOpener::Widget(_) => self.widget_focus_target(layout),
            OutputOpener::WidgetDetails { workspace, widget } => {
                self.widget_details_focus_target(layout, *workspace, widget.as_deref())
            }
            OutputOpener::FailedRun {
                workspace,
                pane,
                navigation,
            } => {
                if self.has_input_overlay()
                    || crate::agent_board::is_visible(self)
                    || self.connection != ConnectionState::Connected
                    || !self.launch_selection_is_current(*workspace, *navigation)
                    || self
                        .active_workspace()
                        .and_then(|ws| self.sidebar_failed_runner(ws))
                        != Some(*pane)
                    || !self.panes.get(pane)?.summary.has_failure_trace
                {
                    return None;
                }
                layout
                    .failed_run_buttons
                    .iter()
                    .find(|(id, _)| id == workspace)
                    .map(|(_, rect)| (HitTarget::SidebarFailedRun(*workspace), *rect))
            }
        }
    }

    /// The last-listed runner whose latest known result failed, across all panes in the workspace.
    pub fn failed_runner(&self, ws: &WorkspaceView) -> Option<PaneId> {
        self.workspace_panes(ws)
            .rev()
            .filter(|pane| pane.role == PaneRole::Runner)
            .find(|pane| {
                let code = match pane.status {
                    PaneStatus::Exited { code: Some(code) } => Some(code),
                    _ => pane.last_exit_code,
                };
                // The daemon can retain a historical trace after a successful run.
                code.map_or(pane.has_failure_trace, |code| code != 0)
            })
            .map(|pane| pane.id)
    }

    pub fn runner_has_failure(&self) -> bool {
        self.pane_for_role(PaneRole::Runner)
            .is_some_and(|pane| pane.summary.has_failure_trace)
    }

    pub fn workspace_banner_allowed(&self) -> bool {
        matches!(self.active_overlay(), None | Some(ActiveOverlay::Search))
    }

    pub fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let now = Instant::now();
        self.toast = Some((message.into(), is_error, now));
        self.toast_paused_at = (!self.workspace_banner_allowed()).then_some(now);
        self.toast_widget_level = None;
    }

    pub fn update_workspace_toast(&mut self, now: Instant, ttl: std::time::Duration) -> bool {
        let visible = self.workspace_banner_allowed();
        let Some((_, _, created_at)) = self.toast.as_mut() else {
            self.toast_paused_at = None;
            return false;
        };
        if !visible {
            self.toast_paused_at.get_or_insert(now);
            return false;
        }
        let resumed = if let Some(paused_at) = self.toast_paused_at.take() {
            *created_at += now.saturating_duration_since(paused_at);
            true
        } else {
            false
        };
        if now.saturating_duration_since(*created_at) >= ttl {
            self.toast = None;
            self.toast_widget_level = None;
            return true;
        }
        resumed
    }

    pub fn workspace_toast_deadline(&self, ttl: std::time::Duration) -> Option<Instant> {
        if self.workspace_banner_allowed() {
            self.toast
                .as_ref()
                .map(|(_, _, created_at)| *created_at + ttl)
        } else {
            None
        }
    }

    pub fn close_workspace_feedback(&self) -> Option<&'static str> {
        let close = &self.close_modal;
        if self.connection != ConnectionState::Connected {
            Some("Reconnect before closing this workspace")
        } else if close.is_dirty && close.remove_worktree && !close.force_remove_worktree {
            Some("Confirm removal of uncommitted changes")
        } else {
            None
        }
    }

    pub fn show_widget_outcome(&mut self, result: &daedalus_proto::workbench::WidgetResult) {
        self.show_toast(
            result.status_text(),
            result.level == daedalus_proto::StatusLevel::Error,
        );
        self.toast_widget_level = Some(result.level);
    }

    pub fn widget_actions_pending(&self) -> bool {
        self.active_workspace_id
            .is_some_and(|workspace| self.pending_widget_actions.contains_key(&workspace))
    }

    pub fn settings_widget_action_pending(&self, control: crate::settings::Control) -> bool {
        matches!(control, crate::settings::Control::CustomViewAction(_))
            && self.widget_actions_pending()
    }

    pub fn widget_action_in_view(&self) -> bool {
        use crate::bridge::WorkbenchOperation::{WidgetAction, WidgetButton};
        let Some(workspace) = self.active_workspace_id else {
            return false;
        };
        let Some(operation) = self.pending_widget_actions.get(&workspace) else {
            return false;
        };
        match operation {
            WidgetButton { navigation, .. } => {
                !self.has_input_overlay()
                    && self.launch_selection_is_current(workspace, *navigation)
            }
            WidgetAction {
                widget,
                detail_session,
                navigation,
                ..
            } => {
                self.active_overlay() == Some(ActiveOverlay::Settings)
                    && self
                        .settings
                        .custom
                        .matches_detail_session(widget, *detail_session)
                    && self.launch_selection_is_current(workspace, *navigation)
            }
            _ => false,
        }
    }

    /// Moves focus directionally across the fixed 3-pane semantic layout:
    /// `Agent` (left) <-> `Service` (right-top) / `Runner` (right-bottom).
    pub fn focus_direction(&mut self, dir: FocusDirection, stacked: bool) -> PaneRole {
        let next = match (self.focused_role, dir) {
            (PaneRole::Agent, FocusDirection::Down) if stacked => PaneRole::Service,
            (PaneRole::Service, FocusDirection::Up) if stacked => PaneRole::Agent,
            (PaneRole::Agent, FocusDirection::Right) if !stacked => PaneRole::Service,
            (PaneRole::Service, FocusDirection::Left)
            | (PaneRole::Runner, FocusDirection::Left)
                if !stacked =>
            {
                PaneRole::Agent
            }
            (PaneRole::Service, FocusDirection::Down) => PaneRole::Runner,
            (PaneRole::Runner, FocusDirection::Up) => PaneRole::Service,
            (role, _) => role,
        };
        if next != self.focused_role {
            self.advance_terminal_navigation();
        }
        self.focused_role = next;
        next
    }
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
