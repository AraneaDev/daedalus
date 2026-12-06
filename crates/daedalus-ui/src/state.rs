use std::collections::{HashMap, HashSet};
use std::time::Instant;

use daedalus_proto::{PaneId, PaneRole, PaneStatus, WorkspaceId};
use unicode_segmentation::UnicodeSegmentation;

mod activity;
mod daemon_updates;
mod dialogs;
mod failures;
pub(crate) mod line_cursor;
mod membership;
mod palette;
mod pane;
mod search;
mod terminals;
mod widgets;
mod workspace_navigation;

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

pub use crate::agent_preset::AgentPreset;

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
    pub pending_widget_actions:
        HashMap<WorkspaceId, crate::workbench_operation::WorkbenchOperation>,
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
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
