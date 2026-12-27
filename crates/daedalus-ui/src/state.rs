use std::collections::{HashMap, HashSet};
use std::time::Instant;

use daedalus_proto::{PaneId, PaneRole, PaneStatus, WorkspaceId};
use unicode_segmentation::UnicodeSegmentation;

mod activity;
mod connection;
mod daemon_updates;
mod dialogs;
mod failures;
pub mod feedback;
pub mod inbox;
pub(crate) mod line_cursor;
mod membership;
mod palette;
mod positions;
mod search;
pub mod tasks;
mod temporary;
mod terminals;
mod titles;
mod view;
mod widgets;
mod workspace_navigation;

pub use crate::output_opener::{OutputOpener, WidgetActionOrigin};
pub use crate::pane_view::PaneViewState;
pub use activity::WorkspaceActivityRow;
pub use dialogs::{
    ActionPaletteState, AgentPickerChoice, AgentReplacement, AutomationChoice,
    CloseTerminalModalState, CloseWorkspaceControl, CloseWorkspaceModalState, CommandGroup,
    FileChoice, GlobalCommand, ImageUpload, LauncherChoice, MachineChoice, MachinePicker,
    PickerState, RecoveryChoice, RuleKind, SessionAction, StopWorkspaceModalState,
    TerminalMenuAction, WorkspaceLaunchAction, WorktreeControl, WorktreeModalState,
};
pub use search::{SearchControl, SearchState};
pub use view::{
    DaemonFeatures, HoverState, ImagePreviewState, LocalPromptView, SidebarView, ToastState,
};

/// Ordered workspace membership. Pane metadata lives in AppState::panes.
pub type WorkspaceView = daedalus_proto::types::Workspace<PaneId>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginChoice {
    Load,
    Manage,
    Toggle(crate::plugins::Grant),
    Run,
    Reload,
    Disable,
}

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

pub use daedalus_proto::task_tree::Direction as FocusDirection;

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
    Feedback,
    ReleaseNotes,
    FailureRecipients,
    SetupReview,
    WorkspaceForm,
    Settings,
    ActionPalette,
    AgentPicker,
    Worktree,
    CloseWorkspace,
    CloseTerminal,
    StopWorkspace,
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

#[derive(Debug)]
pub struct ReleaseNotes {
    /// Distinguish replays so delayed accessibility clicks cannot close a new dialog.
    pub session: uuid::Uuid,
    pub title: String,
    pub text: String,
    pub scroll: usize,
    pub scroll_limit: usize,
}

/// Top-level UI application state shared between input handling, daemon bridge events, and rendering.
#[derive(Debug)]
pub struct AppState {
    pub release_notes: Option<ReleaseNotes>,
    pub titles: HashMap<WorkspaceId, crate::view_preferences::DisplayTitles>,
    pub task_views: tasks::TaskViews,
    pub persistence_health: Option<daedalus_proto::PersistenceHealth>,
    pub connection: ConnectionState,
    pub workspace_list_loaded: bool,
    pub workspaces: Vec<WorkspaceView>,
    pub active_workspace_id: Option<WorkspaceId>,
    pub panes: HashMap<PaneId, PaneViewState>,
    main_override: Option<PaneId>,
    /// Geometry position. Use focused_process_role for the actual process.
    pub focused_role: PaneRole,
    workspace_focus: HashMap<WorkspaceId, PaneRole>,
    selected_panes: HashMap<(WorkspaceId, PaneRole), PaneId>,
    terminal_navigation: u64,
    terminal_tab_scroll: Option<(TerminalTabScope, f32)>,
    pub hover: HoverState,
    pub image_preview: ImagePreviewState,
    pub terminal_resize_ownership: bool,
    pub daemon_features: DaemonFeatures,
    pub(crate) focused_divider: Option<crate::layout::types::Divider>,
    pub focused_output_opener: Option<OutputOpener>,
    pub plugin_panels: Vec<String>,
    pub machine_rail: Vec<(String, Option<crate::machines::RailTarget>)>,
    pub sidebar: SidebarView,
    zoomed: bool,
    pub remote_host: Option<String>,
    failure_recipients: Option<FailureRecipients>,
    pub setup_review: crate::setup_review::SetupReview,
    pub workspace_form: crate::workspace_form::WorkspaceForm,
    pub settings: crate::settings::SettingsDialog,
    pub agent_board: crate::agent_board::model::AgentBoard,
    pub workspace_widgets: HashMap<WorkspaceId, crate::workspace_widgets::WorkspaceWidgets>,
    pub workbench: Option<(WorkspaceId, daedalus_proto::workbench::WorkbenchState)>,
    pub widget_results: Vec<daedalus_proto::workbench::WidgetSnapshot>,
    pub workbench_repo_update: bool,
    pub recap: crate::recap::Recap,
    pub test_workspaces: HashSet<WorkspaceId>,
    pub labels: crate::labels::Labels,
    pub reduced_motion: bool,
    /// The active theme, kept here so every reader sees the one the renderer uses.
    theme: crate::theme::ThemeName,
    pub session_names: HashMap<PaneId, String>,
    pub inbox: inbox::Inbox,
    pub action_palette: ActionPaletteState,
    pub picker: PickerState,
    pub worktree_modal: WorktreeModalState,
    pub close_modal: CloseWorkspaceModalState,
    pub terminal_close_modal: CloseTerminalModalState,
    pub stop_workspace_modal: StopWorkspaceModalState,
    pub feedback: Option<feedback::Draft>,
    pub local_prompt: LocalPromptView,
    pub search: Option<SearchState>,
    pub spawning_workspaces: HashSet<WorkspaceId>,
    pub toast: ToastState,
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
            (
                self.local_prompt.prompt.is_some(),
                ActiveOverlay::LocalAction,
            ),
            (self.feedback.is_some(), ActiveOverlay::Feedback),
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
            (
                self.stop_workspace_modal.target.is_some(),
                ActiveOverlay::StopWorkspace,
            ),
            (self.release_notes.is_some(), ActiveOverlay::ReleaseNotes),
            (self.search.is_some(), ActiveOverlay::Search),
        ]
        .into_iter()
        .find_map(|(open, overlay)| open.then_some(overlay))
    }

    /// True when the agent board covers the active workspace.
    pub fn agent_board_visible(&self) -> bool {
        self.active_workspace_id.is_some()
            && self.agent_board.workspace == self.active_workspace_id
            && self.agent_board.scope.is_current()
            && self.agent_board.visible == Some(true)
    }

    pub fn has_input_overlay(&self) -> bool {
        self.active_overlay().is_some()
    }

    pub fn can_create_worktree(&self) -> bool {
        self.connection == ConnectionState::Connected
            && self.worktree_modal.open
            && !self.worktree_modal.submitting
            && !self.worktree_modal.branch_input.trim().is_empty()
            && if self.daemon_features.worktree_target {
                self.worktree_modal.commit().is_some()
            } else {
                !self.daemon_features.worktree_preview || self.worktree_modal.review().is_some()
            }
    }

    pub fn new() -> Self {
        Self {
            persistence_health: None,
            connection: ConnectionState::Connecting,
            workspace_list_loaded: false,
            workspaces: Vec::new(),
            active_workspace_id: None,
            panes: HashMap::new(),
            main_override: None,
            focused_role: PaneRole::Agent,
            hover: HoverState::default(),
            image_preview: ImagePreviewState::default(),
            terminal_resize_ownership: false,
            daemon_features: DaemonFeatures::default(),
            focused_divider: None,
            focused_output_opener: None,
            plugin_panels: Vec::new(),
            machine_rail: Vec::new(),
            sidebar: SidebarView::default(),
            workspace_focus: HashMap::new(),
            selected_panes: HashMap::new(),
            terminal_navigation: 0,
            terminal_tab_scroll: None,
            titles: Default::default(),
            task_views: Default::default(),
            zoomed: true,
            remote_host: None,
            failure_recipients: None,
            setup_review: Default::default(),
            workspace_form: Default::default(),
            settings: Default::default(),
            agent_board: Default::default(),
            workspace_widgets: HashMap::new(),
            workbench: None,
            widget_results: Vec::new(),
            workbench_repo_update: false,
            recap: Default::default(),
            test_workspaces: HashSet::new(),
            labels: Default::default(),
            reduced_motion: false,
            theme: crate::theme::ThemeName::default(),
            session_names: HashMap::new(),
            inbox: Default::default(),
            action_palette: ActionPaletteState::default(),
            picker: PickerState::default(),
            worktree_modal: WorktreeModalState::default(),
            close_modal: CloseWorkspaceModalState::default(),
            terminal_close_modal: CloseTerminalModalState::default(),
            stop_workspace_modal: StopWorkspaceModalState::default(),
            feedback: None,
            release_notes: None,
            local_prompt: LocalPromptView::default(),
            search: None,
            spawning_workspaces: HashSet::new(),
            toast: ToastState::default(),
            pending_widget_actions: HashMap::new(),
        }
    }

    pub fn theme(&self) -> crate::theme::ThemeName {
        self.theme
    }

    pub fn set_theme(&mut self, theme: crate::theme::ThemeName) {
        self.theme = theme;
    }

    pub fn workspace_banner_allowed(&self) -> bool {
        matches!(self.active_overlay(), None | Some(ActiveOverlay::Search))
    }

    pub fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let now = Instant::now();
        self.toast.inbox_target = None;
        self.toast.current = Some((message.into(), is_error, now));
        self.toast.paused_at = (!self.workspace_banner_allowed()).then_some(now);
        self.toast.widget_level = None;
    }

    pub fn update_workspace_toast(&mut self, now: Instant, ttl: std::time::Duration) -> bool {
        let visible = self.workspace_banner_allowed();
        let Some((_, _, created_at)) = self.toast.current.as_mut() else {
            self.toast.paused_at = None;
            return false;
        };
        if !visible {
            self.toast.paused_at.get_or_insert(now);
            return false;
        }
        let resumed = if let Some(paused_at) = self.toast.paused_at.take() {
            *created_at += now.saturating_duration_since(paused_at);
            true
        } else {
            false
        };
        if now.saturating_duration_since(*created_at) >= ttl {
            self.toast.inbox_target = None;
            self.toast.current = None;
            self.toast.widget_level = None;
            return true;
        }
        resumed
    }

    pub fn workspace_toast_deadline(&self, ttl: std::time::Duration) -> Option<Instant> {
        if self.workspace_banner_allowed() {
            self.toast
                .current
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
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
