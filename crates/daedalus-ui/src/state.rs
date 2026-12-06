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

    /// Toggles the Git worktree creator modal, closing other modals if opening.
    #[cfg(test)]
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
        use crate::workbench_operation::WorkbenchOperation::{WidgetAction, WidgetButton};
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
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
