use super::{AgentPreset, WorkspaceActivityRow, WorkspaceView, remove_last_grapheme};
use crate::input::UiAction;
use daedalus_proto::actions_v2::BranchIntent;
use daedalus_proto::{ActivityCursor, Assignment, CustomAction, PaneId, WorkspaceId};

#[derive(Debug, Default)]
pub struct CloseTerminalModalState {
    pub target: Option<PaneId>,
    pub confirm_focused: bool,
    pub submitting: bool,
    submission_error: Option<String>,
    session: u64,
}

impl CloseTerminalModalState {
    pub fn open(&mut self, pane: PaneId) {
        self.session = self.session.wrapping_add(1);
        self.target = Some(pane);
        self.confirm_focused = false;
        self.submitting = false;
        self.submission_error = None;
    }

    pub fn start_submission(&mut self) {
        self.submitting = true;
        self.submission_error = None;
    }

    pub fn fail_submission(&mut self, pane: PaneId, session: u64, message: String) {
        if self.target == Some(pane) && self.session == session && self.submitting {
            self.submitting = false;
            self.confirm_focused = true;
            self.submission_error = Some(message);
        }
    }

    pub fn submission_status(&self) -> Option<(&str, bool)> {
        if self.submitting {
            Some(("Closing terminal…", false))
        } else {
            self.submission_error
                .as_deref()
                .map(|message| (message, true))
        }
    }

    pub fn close(&mut self) {
        self.target = None;
        self.submitting = false;
        self.submission_error = None;
    }

    pub fn session(&self) -> u64 {
        self.session
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAction {
    Launch {
        assignment: Assignment,
        saved: bool,
    },
    RunSavedRunner {
        workspace: WorkspaceId,
        assignment: Assignment,
    },
    Workspace {
        workspace: WorkspaceId,
        action: WorkspaceLaunchAction,
    },
    Stop(PaneId, String),
    ViewFailure(PaneId, String),
    Terminal {
        pane: PaneId,
        navigation: u64,
        action: TerminalMenuAction,
    },
    ReplaceAgent {
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
        replacement: AgentReplacement,
    },
    ReplaceWithCustomAgent {
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
    },
    WorkspaceActivity {
        workspace: WorkspaceId,
        row: WorkspaceActivityRow,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentReplacement {
    Preset(AgentPreset),
    Saved(Assignment),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalMenuAction {
    Tool(crate::layout::TerminalTool),
    Interrupt,
    Copy,
    Paste,
    AgentPresets,
    ReplaceAgent,
    InspectFailure,
    Close,
}

impl TerminalMenuAction {
    fn label(self) -> &'static str {
        match self {
            Self::Tool(tool) => tool.label(),
            Self::Interrupt => "Interrupt process",
            Self::Copy => "Copy selection",
            Self::Paste => "Paste from clipboard",
            Self::AgentPresets => "Agent presets",
            Self::ReplaceAgent => "Replace agent",
            Self::InspectFailure => "Inspect runner failure",
            Self::Close => "Close terminal",
        }
    }
}
impl SessionAction {
    pub fn label(&self) -> String {
        match self {
            Self::Launch { assignment, .. } => {
                format!("Launch {} · {}", assignment.name, assignment.role)
            }
            Self::RunSavedRunner { assignment, .. } => assignment.name.clone(),
            Self::Workspace { action, .. } => action.label().into(),
            Self::Stop(_, name) => format!("Stop {name}"),
            Self::ViewFailure(_, name) => format!("View failure · {name}"),
            Self::Terminal { action, .. } => action.label().into(),
            Self::ReplaceAgent { replacement, .. } => match replacement {
                AgentReplacement::Preset(preset) => preset.label().into(),
                AgentReplacement::Saved(assignment) => format!("{} · Saved", assignment.name),
            },
            Self::ReplaceWithCustomAgent { .. } => "Custom command".into(),
            Self::WorkspaceActivity { row, .. } => row.label(),
        }
    }

    pub fn activity_cursor(&self) -> Option<ActivityCursor> {
        match self {
            Self::WorkspaceActivity {
                row: WorkspaceActivityRow::Entry { cursor, .. },
                ..
            } => Some(*cursor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceLaunchAction {
    Sessions,
    AddTerminal,
    RunTests,
    ProjectActions,
    Settings,
    Sharing,
    Worktrees,
    Status,
    Diagnostics,
    Activity,
    StartDefaultTerminals,
    Close,
}

impl WorkspaceLaunchAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Launch or stop sessions",
            Self::AddTerminal => "Add terminal",
            Self::RunTests => "Run saved tests",
            Self::ProjectActions => "Project actions",
            Self::Settings => "Workspace settings",
            Self::Sharing => "Sharing",
            Self::Worktrees => "Worktrees",
            Self::Status => "Manage status",
            Self::Diagnostics => "Diagnostics",
            Self::Activity => "Activity",
            Self::StartDefaultTerminals => "Start default terminals",
            Self::Close => "Close workspace",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandGroup {
    Workspace,
    Terminal,
    App,
}

impl CommandGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::Terminal => "Terminal",
            Self::App => "App",
        }
    }
}

/// Actions available from the global command palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalCommand {
    AgentBoard,
    Terminals,
    NewWorkspace,
    NewWorktree,
    WorkspaceSettings,
    WorkspaceActions,
    WorkspaceActivity,
    WorkspaceSessions,
    AddTerminal,
    NextWorkspace,
    PreviousWorkspace,
    ToggleWorkspaceSidebar,
    SidebarPanel(crate::sidebar_content::SidebarPanel),
    ToggleTerminalLayout,
    SwitchTheme(crate::theme::ThemeName),
    ResizeTerminalSplits,
    TakeTerminalResizeOwnership,
    SearchTerminal,
    ShowImagePreview,
    CloseTerminal,
    CloseImagePreview,
    RunTests,
    ForwardControlK,
}

impl GlobalCommand {
    pub fn label(self) -> &'static str {
        match self {
            Self::AgentBoard => "Agent Board",
            Self::Terminals => "Terminals",
            Self::NewWorkspace => "New workspace",
            Self::NewWorktree => "New Git worktree",
            Self::WorkspaceSettings => "Workspace settings",
            Self::WorkspaceActions => "Workspace actions",
            Self::WorkspaceActivity => "Workspace activity",
            Self::WorkspaceSessions => "Launch or stop sessions",
            Self::AddTerminal => "Add terminal",
            Self::NextWorkspace => "Next workspace",
            Self::PreviousWorkspace => "Previous workspace",
            Self::ToggleWorkspaceSidebar => "Toggle workspace sidebar",
            Self::SidebarPanel(panel) => panel.title(),
            Self::ToggleTerminalLayout => "Toggle terminal layout",
            Self::SwitchTheme(theme) => theme.standard_toggle_label(),
            Self::ResizeTerminalSplits => "Resize terminal splits",
            Self::TakeTerminalResizeOwnership => "Take terminal resize ownership",
            Self::SearchTerminal => "Search terminal",
            Self::ShowImagePreview => "Show image preview",
            Self::CloseTerminal => "Close terminal",
            Self::CloseImagePreview => "Close image preview",
            Self::RunTests => "Run saved tests",
            Self::ForwardControlK => "Send Ctrl+K to terminal",
        }
    }

    pub fn group(self) -> CommandGroup {
        match self {
            Self::AddTerminal
            | Self::ToggleTerminalLayout
            | Self::ResizeTerminalSplits
            | Self::TakeTerminalResizeOwnership
            | Self::SearchTerminal
            | Self::ShowImagePreview
            | Self::CloseTerminal
            | Self::CloseImagePreview
            | Self::ForwardControlK => CommandGroup::Terminal,
            Self::ToggleWorkspaceSidebar | Self::SwitchTheme(_) => CommandGroup::App,
            _ => CommandGroup::Workspace,
        }
    }

    pub fn matches(self, query: &str) -> bool {
        let aliases = match self {
            Self::Terminals => "back to terminal",
            Self::SwitchTheme(_) => "change theme",
            Self::SearchTerminal => "find terminal text",
            Self::ResizeTerminalSplits => "resize terminal splits (f6)",
            Self::CloseImagePreview => "close terminal",
            Self::RunTests => "run tests saved runners",
            _ => "",
        };
        self.label().to_lowercase().contains(query) || aliases.contains(query)
    }

    pub fn shortcut(self, macos: bool, on_board: bool) -> Option<&'static str> {
        if on_board
            && !matches!(
                self,
                Self::Terminals | Self::NextWorkspace | Self::PreviousWorkspace
            )
        {
            return None;
        }
        let (mac, other) = match self {
            Self::AgentBoard | Self::Terminals => ("Cmd+Shift+G", "Ctrl+Shift+G"),
            Self::NewWorkspace => ("Cmd+Shift+N", "Ctrl+Shift+N"),
            Self::NewWorktree => ("Cmd+Shift+W", "Ctrl+Shift+W"),
            Self::WorkspaceSettings => ("Cmd+Shift+S", "Ctrl+Shift+S"),
            Self::WorkspaceSessions => ("Cmd+Shift+U", "Ctrl+Shift+U"),
            Self::NextWorkspace => ("Ctrl+Tab", "Ctrl+Tab"),
            Self::PreviousWorkspace => ("Ctrl+Shift+Tab", "Ctrl+Shift+Tab"),
            Self::ToggleWorkspaceSidebar => ("Cmd+Shift+B", "Ctrl+Shift+B"),
            Self::ToggleTerminalLayout => ("Cmd+Shift+Z", "Ctrl+Shift+Z"),
            Self::ResizeTerminalSplits => ("F6", "F6"),
            Self::SearchTerminal => ("Cmd+F", "Ctrl+Shift+F"),
            Self::CloseTerminal | Self::CloseImagePreview => ("Cmd+Shift+X", "Ctrl+Shift+X"),
            Self::RunTests => ("Cmd+Shift+T", "Ctrl+Shift+T"),
            _ => return None,
        };
        Some(if macos { mac } else { other })
    }

    pub fn confirmation_description(self) -> Option<&'static str> {
        (self == Self::CloseTerminal)
            .then_some("Stops the selected terminal process after confirmation.")
    }

    pub fn ui_action(self) -> UiAction {
        match self {
            Self::AgentBoard | Self::Terminals => UiAction::ToggleAgentBoard,
            Self::NewWorkspace => UiAction::NewWorkspace,
            Self::NewWorktree => UiAction::ToggleWorktreeModal,
            Self::WorkspaceSettings => UiAction::WorkspaceSettings,
            Self::WorkspaceActions => UiAction::OpenWorkspaceActions,
            Self::WorkspaceActivity => UiAction::OpenWorkspaceActivity,
            Self::WorkspaceSessions => UiAction::OpenSessions,
            Self::AddTerminal => UiAction::OpenTerminalLaunch,
            Self::NextWorkspace => UiAction::SwitchWorkspaceNext,
            Self::PreviousWorkspace => UiAction::SwitchWorkspacePrev,
            Self::ToggleWorkspaceSidebar => UiAction::ToggleSidebar,
            Self::SidebarPanel(panel) => UiAction::ToggleSidebarPanel(panel),
            Self::ToggleTerminalLayout => UiAction::ToggleZoom,
            Self::SwitchTheme(_) => UiAction::ToggleStandardTheme,
            Self::ResizeTerminalSplits => UiAction::FocusFirstDivider,
            Self::TakeTerminalResizeOwnership => UiAction::TakeResizeOwnership,
            Self::SearchTerminal => UiAction::ToggleSearch,
            Self::ShowImagePreview => UiAction::ShowImagePreview,
            Self::CloseTerminal | Self::CloseImagePreview => UiAction::CloseTerminal,
            Self::RunTests => UiAction::RunTests,
            Self::ForwardControlK => UiAction::SendBytes(vec![0x0b]),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ActionPaletteState {
    pub open: bool,
    pub selected_index: usize,
    pub session_actions: Option<Vec<SessionAction>>,
    pub global: bool,
    pub query: String,
    pub query_focused: bool,
    pub commands: Vec<GlobalCommand>,
    pub manifest_actions: Vec<CustomAction>,
    pub context: (Option<WorkspaceId>, Option<PaneId>),
    pub workspace_launch_origin: Option<(WorkspaceId, WorkspaceLaunchAction)>,
    session: u64,
}

impl ActionPaletteState {
    pub fn is_terminal_actions_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::Terminal { .. })
        )
    }

    pub fn open(&mut self) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.selected_index = 0;
        self.session_actions = None;
        self.global = false;
        self.query.clear();
        self.query_focused = true;
        self.commands.clear();
        self.manifest_actions.clear();
        self.context = (None, None);
        self.workspace_launch_origin = None;
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn is_saved_runner_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::RunSavedRunner { .. })
        )
    }

    pub fn is_workspace_actions_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::Workspace { .. })
        )
    }

    pub fn is_replace_agent_picker(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::ReplaceAgent { .. })
        )
    }

    pub fn is_workspace_activity(&self) -> bool {
        matches!(
            self.session_actions
                .as_deref()
                .and_then(|actions| actions.first()),
            Some(SessionAction::WorkspaceActivity { .. })
        )
    }

    pub fn close(&mut self) {
        self.open = false;
        self.session_actions = None;
        self.global = false;
        self.query.clear();
        self.commands.clear();
        self.manifest_actions.clear();
        self.context = (None, None);
        self.workspace_launch_origin = None;
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query.chars().take(240).collect();
        self.query_focused = true;
        self.selected_index = 0;
    }

    pub fn edit_query(&mut self, append: Option<&str>) {
        match append {
            Some(text) => self.query.extend(
                text.chars()
                    .take(240_usize.saturating_sub(self.query.chars().count())),
            ),
            None => {
                remove_last_grapheme(&mut self.query);
            }
        }
        self.query_focused = true;
        self.selected_index = 0;
    }

    pub fn move_up(&mut self, len: usize) {
        self.selected_index = if len == 0 {
            0
        } else if self.selected_index == 0 {
            len - 1
        } else {
            (self.selected_index - 1).min(len - 1)
        };
    }

    pub fn move_down(&mut self, len: usize) {
        self.selected_index = if len == 0 {
            0
        } else {
            (self.selected_index + 1) % len
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentPickerChoice {
    Preset(AgentPreset),
    Custom,
    Saved(Assignment),
    ReplaceFocused {
        pane: PaneId,
        navigation: u64,
        name: String,
    },
}

impl AgentPickerChoice {
    pub fn label(&self) -> String {
        match self {
            Self::Preset(preset) => preset.label().into(),
            Self::Custom => "Custom command".into(),
            Self::Saved(assignment) => format!("{} · Saved", assignment.name),
            Self::ReplaceFocused { name, .. } => format!("Replace focused terminal · {name}"),
        }
    }
}

/// State of the interactive Agent picker modal (`Ctrl+Shift+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerState {
    pub open: bool,
    pub selected_index: usize,
    pub target: Option<(daedalus_proto::WorkspaceId, Option<daedalus_proto::PaneId>)>,
    session: u64,
    choices: Vec<AgentPickerChoice>,
}

impl Default for PickerState {
    fn default() -> Self {
        Self {
            open: false,
            selected_index: 0,
            target: None,
            session: 0,
            choices: AgentPreset::ALL
                .into_iter()
                .map(AgentPickerChoice::Preset)
                .collect(),
        }
    }
}

impl PickerState {
    pub fn choice_count(&self) -> usize {
        self.choices.len()
    }

    pub fn choices(&self) -> &[AgentPickerChoice] {
        &self.choices
    }

    pub fn is_custom_choice(&self, index: usize) -> bool {
        matches!(self.choices.get(index), Some(AgentPickerChoice::Custom))
    }

    pub fn option_label(&self, index: usize) -> String {
        self.choices
            .get(index)
            .map(AgentPickerChoice::label)
            .unwrap_or_default()
    }

    pub(super) fn set_target(&mut self, target: Option<(WorkspaceId, Option<PaneId>)>) {
        self.target = target;
        self.choices.truncate(AgentPreset::ALL.len());
        if target.is_some() {
            self.choices.push(AgentPickerChoice::Custom);
        }
    }

    pub fn set_saved_agents(&mut self, assignments: Vec<Assignment>) {
        self.set_target(self.target);
        if self.target.is_some() {
            self.choices
                .extend(assignments.into_iter().map(AgentPickerChoice::Saved));
        }
    }

    pub fn offer_focused_replacement(&mut self, pane: PaneId, navigation: u64, name: String) {
        self.choices.insert(
            0,
            AgentPickerChoice::ReplaceFocused {
                pane,
                navigation,
                name,
            },
        );
        self.selected_index += 1;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
            return;
        }
        self.open = true;
        self.session = self.session.wrapping_add(1);
        if self.selected_index >= self.choice_count() {
            self.selected_index = 0;
        }
    }

    pub fn open_with(&mut self, preset: AgentPreset) {
        self.session = self.session.wrapping_add(1);
        self.open = true;
        self.selected_index = AgentPreset::ALL
            .iter()
            .position(|&p| p == preset)
            .unwrap_or(0);
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn close(&mut self) {
        self.open = false;
        self.set_target(None);
        self.selected_index = self.selected_index.min(self.choice_count() - 1);
    }

    pub fn move_up(&mut self) {
        let len = self.choice_count();
        self.selected_index = if self.selected_index == 0 {
            len - 1
        } else {
            self.selected_index - 1
        };
    }

    pub fn move_down(&mut self) {
        self.selected_index = (self.selected_index + 1) % self.choice_count();
    }

    pub fn selected_preset(&self) -> AgentPreset {
        AgentPreset::ALL[self.selected_index % AgentPreset::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorktreeControl {
    #[default]
    Branch,
    Intent,
    Checkouts,
    Cancel,
    Create,
}

/// State of the centered "New Git Worktree" branch-input modal (`Ctrl+Shift+W` / `+ Worktree`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeModalState {
    session: u64,
    pub open: bool,
    pub branch_input: String,
    pub intent: Option<BranchIntent>,
    pub focus: WorktreeControl,
    pub repository: Option<std::path::PathBuf>,
    pub source_branch: Option<String>,
    show_missing_branch: bool,
    pub submitting: bool,
    submission_error: Option<String>,
    pub worktrees: Vec<daedalus_proto::GitWorktreeInfo>,
    pub discovery_pending: bool,
    pub discovery_error: Option<String>,
    pub worktree_index: usize,
    pub checkout_scroll: usize,
}

impl WorktreeModalState {
    pub const BRANCH_INTENTS: [BranchIntent; 2] = [BranchIntent::Create, BranchIntent::Existing];

    pub fn branch_intent(&self) -> BranchIntent {
        self.intent.unwrap_or(BranchIntent::Create)
    }

    pub fn branch_intent_label(intent: BranchIntent) -> &'static str {
        match intent {
            BranchIntent::Create => "Create a new branch",
            BranchIntent::Existing => "Use an existing branch",
        }
    }

    pub fn repository_context(&self) -> Option<String> {
        let repository = self
            .repository
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty());
        match (&self.source_branch, repository) {
            (Some(branch), Some(path)) => {
                Some(format!("Current branch {branch} · {}", path.display()))
            }
            (Some(branch), None) => Some(format!("Current branch {branch}")),
            (None, Some(path)) => Some(path.display().to_string()),
            (None, None) => None,
        }
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn open(&mut self) {
        self.session += 1;
        self.open = true;
        self.branch_input.clear();
        self.source_branch = None;
        self.show_missing_branch = false;
        self.intent = None;
        self.focus = WorktreeControl::Branch;
        self.worktrees.clear();
        self.discovery_pending = false;
        self.discovery_error = None;
        self.submitting = false;
        self.submission_error = None;
        self.reset_checkouts();
    }

    pub fn selected_worktree(&self) -> Option<&daedalus_proto::GitWorktreeInfo> {
        self.worktrees.get(self.worktree_index)
    }

    pub fn reset_checkouts(&mut self) {
        self.worktree_index = 0;
        self.checkout_scroll = 0;
    }

    pub fn worktree_status(&self) -> &'static str {
        if self.discovery_pending {
            "Discovering worktrees…"
        } else if self.discovery_error.is_some() {
            "Retry loading checkouts"
        } else {
            "No worktrees found."
        }
    }

    pub fn cycle_focus(&mut self, backwards: bool, checkouts_enabled: bool, create_enabled: bool) {
        let available: Vec<_> = [
            Some(WorktreeControl::Branch),
            Some(WorktreeControl::Intent),
            checkouts_enabled.then_some(WorktreeControl::Checkouts),
            Some(WorktreeControl::Cancel),
            create_enabled.then_some(WorktreeControl::Create),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.focus = match available.iter().position(|&control| control == self.focus) {
            Some(index) if backwards => available[(index + available.len() - 1) % available.len()],
            Some(index) => available[(index + 1) % available.len()],
            None if backwards => WorktreeControl::Cancel,
            None => WorktreeControl::Branch,
        };
    }

    pub fn start_submission(&mut self) {
        self.submitting = true;
        self.submission_error = None;
    }

    pub fn finish_submission(&mut self, session: u64, error: Option<String>) -> bool {
        if !self.open || self.session != session || !self.submitting {
            return false;
        }
        self.submitting = false;
        if error.is_none() {
            self.close();
        }
        self.submission_error = error;
        true
    }

    pub fn submission_status(&self) -> Option<(&str, bool)> {
        if self.submitting {
            Some(("Creating worktree…", false))
        } else {
            self.submission_error
                .as_deref()
                .map(|message| (message, true))
        }
    }

    pub fn checkout_label(checkout: &daedalus_proto::GitWorktreeInfo) -> String {
        let branch = checkout.branch.clone().unwrap_or_else(|| {
            let revision: String = checkout.head.chars().take(8).collect();
            format!("Detached HEAD · {revision}")
        });
        let primary = if checkout.is_primary {
            " · Primary checkout"
        } else {
            ""
        };
        format!("{branch}{primary} · {}", checkout.path.display())
    }

    pub fn scroll_checkouts(&mut self, steps: isize, capacity: usize) -> bool {
        let max = self.worktrees.len().saturating_sub(capacity);
        let next = self
            .checkout_scroll
            .min(max)
            .saturating_add_signed(steps)
            .min(max);
        let changed = next != self.checkout_scroll;
        self.checkout_scroll = next;
        changed
    }

    pub fn reveal_selected_checkout(&mut self, capacity: usize) {
        let minimum = (self.worktree_index + 1).saturating_sub(capacity);
        self.checkout_scroll = self.checkout_scroll.clamp(minimum, self.worktree_index);
    }

    pub fn advance_worktree(&mut self, direction: i8) {
        let len = self.worktrees.len();
        if len > 1 {
            self.worktree_index = if direction < 0 {
                (self.worktree_index + len - 1) % len
            } else {
                (self.worktree_index + 1) % len
            };
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.branch_input.clear();
        self.show_missing_branch = false;
        self.repository = None;
        self.discovery_pending = false;
        self.submitting = false;
        self.submission_error = None;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    pub fn push_char(&mut self, ch: char) {
        self.branch_input.push(ch);
        self.show_missing_branch = false;
    }

    pub fn push_text(&mut self, text: &str) {
        self.branch_input.push_str(text);
        self.show_missing_branch = false;
    }

    pub fn set_text(&mut self, text: String) {
        self.branch_input = text;
        self.show_missing_branch = false;
    }

    pub fn missing_branch(&self) -> bool {
        self.show_missing_branch
    }

    pub fn branch_for_submit(&mut self) -> Option<String> {
        let branch = self.branch_input.trim();
        self.show_missing_branch = branch.is_empty();
        if self.show_missing_branch {
            None
        } else {
            Some(branch.to_owned())
        }
    }

    pub fn pop_char(&mut self) {
        remove_last_grapheme(&mut self.branch_input);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseWorkspaceControl {
    Compose,
    Worktree,
    Force,
    #[default]
    Cancel,
    Confirm,
}

impl CloseWorkspaceControl {
    pub const ALL: [Self; 5] = [
        Self::Compose,
        Self::Worktree,
        Self::Force,
        Self::Cancel,
        Self::Confirm,
    ];

    pub fn enabled(self, modal: &CloseWorkspaceModalState, connected: bool) -> bool {
        modal.open
            && !modal.submitting
            && match self {
                Self::Compose => !modal.compose_teardown_unavailable,
                Self::Worktree => modal.is_worktree,
                Self::Force => modal.is_worktree && modal.is_dirty && modal.remove_worktree,
                Self::Cancel => true,
                Self::Confirm => connected && modal.workspace_id.is_some(),
            }
    }
}

/// State of the centered "Close Workspace" confirmation & worktree cleanup modal (`Ctrl+Shift+D` or sidebar `×`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloseWorkspaceModalState {
    session: u64,
    focus: CloseWorkspaceControl,
    pub submitting: bool,
    pub open: bool,
    pub workspace_id: Option<WorkspaceId>,
    pub workspace_name: String,
    pub root_dir: std::path::PathBuf,
    pub branch: Option<String>,
    pub is_worktree: bool,
    pub is_dirty: bool,
    pub has_compose: bool,
    pub compose_teardown_unavailable: bool,
    pub compose_down: bool,
    pub remove_worktree: bool,
    pub force_remove_worktree: bool,
}

impl CloseWorkspaceModalState {
    pub fn target_context(&self) -> String {
        let path = self.root_dir.display();
        match &self.branch {
            Some(branch) if !self.root_dir.as_os_str().is_empty() => format!("{branch} · {path}"),
            Some(branch) => branch.clone(),
            None => path.to_string(),
        }
    }

    pub fn impact(&self) -> String {
        let compose = if self.compose_down {
            "Stop Compose"
        } else {
            "Compose unchanged"
        };
        if !self.is_worktree {
            return compose.into();
        }
        let checkout = match (
            self.remove_worktree,
            self.is_dirty,
            self.force_remove_worktree,
        ) {
            (false, _, _) => "Keep checkout",
            (true, false, _) => "Remove checkout",
            (true, true, false) => "Removal needs confirmation",
            (true, true, true) => "Remove dirty checkout",
        };
        format!("{compose} · {checkout}")
    }
    pub fn focused_control(&self, connected: bool) -> Option<CloseWorkspaceControl> {
        [self.focus, CloseWorkspaceControl::Cancel]
            .into_iter()
            .find(|control| control.enabled(self, connected))
    }

    pub fn focus_control(&mut self, control: CloseWorkspaceControl, connected: bool) {
        if control.enabled(self, connected) {
            self.focus = control;
        }
    }

    pub fn cycle_focus(&mut self, backwards: bool, connected: bool) {
        let Some(current) = self.focused_control(connected) else {
            return;
        };
        let available: Vec<_> = CloseWorkspaceControl::ALL
            .into_iter()
            .filter(|control| control.enabled(self, connected))
            .collect();
        let index = available
            .iter()
            .position(|&control| control == current)
            .unwrap_or_default();
        let step = if backwards { available.len() - 1 } else { 1 };
        self.focus = available[(index + step) % available.len()];
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn can_stop_compose(ws: &WorkspaceView) -> bool {
        ws.compose_teardown_available != Some(false)
    }

    pub(super) fn update_compose_availability(&mut self, available: bool) {
        self.compose_teardown_unavailable = !available;
        self.compose_down &= available;
    }

    pub(super) fn refresh_workspace(&mut self, workspace: &WorkspaceView) {
        let is_worktree = workspace.git_status.is_some_and(|git| git.is_worktree);
        let is_dirty = workspace.git_status.is_some_and(|git| git.dirty);
        let checkout_changed = workspace.root_dir != self.root_dir;
        if checkout_changed
            || is_worktree != self.is_worktree
            || is_dirty != self.is_dirty
            || workspace.git_branch != self.branch
        {
            self.force_remove_worktree = false;
        }
        self.root_dir.clone_from(&workspace.root_dir);
        self.branch.clone_from(&workspace.git_branch);
        self.is_worktree = is_worktree;
        self.is_dirty = is_dirty;
        self.remove_worktree &= is_worktree && !checkout_changed;
        self.update_compose_availability(Self::can_stop_compose(workspace));
    }

    /// Opens the modal populated with defaults for `ws`.
    pub fn open_for_workspace(&mut self, ws: &WorkspaceView) {
        self.session += 1;
        self.focus = CloseWorkspaceControl::Cancel;
        self.submitting = false;
        self.open = true;
        self.workspace_id = Some(ws.id);
        self.workspace_name = ws.name.clone();
        self.root_dir = ws.root_dir.clone();
        self.branch = ws.git_branch.clone();
        self.is_worktree = ws.git_status.map(|g| g.is_worktree).unwrap_or(false);
        self.is_dirty = ws.git_status.map(|g| g.dirty).unwrap_or(false);
        self.has_compose = ws.compose_project_name.is_some();
        self.compose_down = ws.compose_teardown_available.unwrap_or(self.has_compose);
        self.update_compose_availability(Self::can_stop_compose(ws));
        self.remove_worktree = false;
        self.force_remove_worktree = false;
    }

    pub fn close(&mut self) {
        *self = Self {
            session: self.session,
            ..Self::default()
        };
    }

    pub fn toggle_compose(&mut self) {
        if !self.submitting && !self.compose_teardown_unavailable {
            self.compose_down = !self.compose_down;
        }
    }

    pub fn toggle_worktree(&mut self) {
        if self.submitting || !self.is_worktree {
            return;
        }
        self.remove_worktree = !self.remove_worktree;
        if !self.remove_worktree {
            self.force_remove_worktree = false;
        }
    }

    pub fn toggle_force(&mut self) {
        if !self.submitting && self.is_worktree && self.is_dirty && self.remove_worktree {
            self.force_remove_worktree = !self.force_remove_worktree;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_worktree_submission_keeps_the_field_open_until_corrected() {
        let mut form = WorktreeModalState::default();
        form.open();
        assert!(!form.missing_branch());
        assert_eq!(form.branch_for_submit(), None);
        assert!(form.open && form.missing_branch());
        form.push_text("topic");
        assert!(!form.missing_branch());
        assert_eq!(form.branch_for_submit().as_deref(), Some("topic"));
        form.close();
        form.open();
        assert!(!form.missing_branch());
    }

    #[test]
    fn action_palette_wraps_for_nonempty_and_empty_workspaces() {
        let mut palette = ActionPaletteState::default();
        palette.open();
        palette.move_up(32);
        assert_eq!(palette.selected_index, 31);
        palette.move_down(32);
        assert_eq!(palette.selected_index, 0);
        palette.move_up(0);
        palette.move_down(0);
        assert_eq!(palette.selected_index, 0);
        palette.close();
        assert!(!palette.open);
    }

    #[test]
    fn picker_state_wraps_around_and_presets_match_spec() {
        let mut picker = PickerState::default();
        assert!(!picker.open);
        assert_eq!(picker.selected_preset(), AgentPreset::Agy);

        picker.toggle();
        assert!(picker.open);

        // Wrap up from 0 -> Shell (index 3)
        picker.move_up();
        assert_eq!(picker.selected_index, 3);
        assert_eq!(picker.selected_preset(), AgentPreset::Shell);
        assert_eq!(picker.selected_preset().command(), None);

        // Wrap down from 3 -> Agy (index 0)
        picker.move_down();
        assert_eq!(picker.selected_index, 0);
        assert_eq!(picker.selected_preset(), AgentPreset::Agy);
        assert_eq!(
            picker.selected_preset().command(),
            Some(vec!["agy".to_string()])
        );

        picker.move_down();
        assert_eq!(picker.selected_preset(), AgentPreset::Claude);
        assert_eq!(picker.selected_preset().short_name(), "claude");
        assert_eq!(picker.selected_preset().label(), "claude — Claude Code");

        assert_eq!(
            AgentPreset::from_cli_name("CODEX"),
            Some(AgentPreset::Codex)
        );
        assert_eq!(AgentPreset::from_cli_name("unknown"), None);
    }
}
