use crate::agent_board::{DraftMode, TeamAction};
use crate::input::UiAction;
use crate::state::{WorkspaceActivityRow, inbox::AgentJump};
pub use crate::ui_commands::AgentReplacement;
use daedalus_proto::{ActivityCursor, Assignment, PaneId, WorkspaceId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    ForwardFailure,
    RecordFailure,
    RecordBlocked,
    RecordDone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomationChoice {
    Notice,
    Refresh,
    New,
    Saved,
    Sources(RuleKind, bool),
    Targets(PaneId, bool),
    Review(RuleKind, PaneId, Option<PaneId>, bool),
    SetRule(Box<daedalus_proto::actions_v2::AutomationRule>),
    ReviewStop(PaneId, PaneId),
    Lifetime(PaneId, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryChoice {
    Notice,
    Refresh,
    Back,
    PreviewGroup(usize),
    ConfirmGroup { index: usize, session: u64 },
    Inspect(PaneId),
    HistoryBack(PaneId),
    Previous(usize),
    History(PaneId),
    Fresh(PaneId),
    Resume(PaneId),
    Discard(PaneId),
    Record(bool),
    Clear,
    ConfirmOpen { pane_id: PaneId, resume: bool },
    ConfirmDiscard(PaneId),
    ConfirmRecord(bool),
    ConfirmClear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChoice {
    Notice,
    List(Option<String>, usize),
    Text(usize),
    Preview(String, usize),
    Changes,
    CommitMessage,
    ReviewCommit,
    ConfirmCommit,
    ReviewMachineCommit,
    ConfirmMachineCommit,
    Diff {
        revision: String,
        path: String,
        section: daedalus_proto::actions_v2::DiffSection,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAction {
    Plugin {
        target: Option<(crate::plugins::PluginKey, u64)>,
        choice: crate::state::PluginChoice,
        label: String,
    },
    Machine {
        choice: super::MachineChoice,
        label: String,
    },
    ImageReview {
        confirm: Option<bool>,
        label: String,
    },
    Task {
        choice: crate::state::tasks::TaskChoice,
        label: String,
    },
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
    Automation {
        choice: AutomationChoice,
        label: String,
    },
    Recovery {
        choice: RecoveryChoice,
        label: String,
    },
    Files {
        choice: FileChoice,
        label: String,
    },
    WorkspaceActivity {
        workspace: WorkspaceId,
        row: WorkspaceActivityRow,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalMenuAction {
    Tool(crate::layout::types::TerminalTool),
    Interrupt,
    Copy,
    Paste,
    PasteImage,
    AgentPresets,
    ReplaceAgent,
    InspectFailure,
    RightClickProgram,
    RightClickMenu,
    Close,
}

impl TerminalMenuAction {
    fn label(self) -> &'static str {
        match self {
            Self::Tool(tool) => tool.label(),
            Self::Interrupt => "Interrupt process",
            Self::Copy => "Copy selection",
            Self::Paste => "Paste from clipboard",
            Self::PasteImage => "Paste PNG path…",
            Self::AgentPresets => "Agent presets",
            Self::ReplaceAgent => "Replace agent",
            Self::RightClickProgram => "Send right-click to program",
            Self::RightClickMenu => "Open menu on right-click",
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
                AgentReplacement::Program(assignment) => assignment.name.clone(),
                AgentReplacement::Saved(assignment) => format!("{} · Saved", assignment.name),
            },
            Self::ReplaceWithCustomAgent { .. } => "Custom command".into(),
            Self::Machine {
                choice: super::MachineChoice::Open { pane: Some(id), .. },
                label,
            } => format!("{label} · {id}"),
            Self::Machine { label, .. }
            | Self::Files { label, .. }
            | Self::ImageReview { label, .. }
            | Self::Task { label, .. }
            | Self::Plugin { label, .. }
            | Self::Automation { label, .. }
            | Self::Recovery { label, .. } => label.clone(),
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
    Tasks,
    Sessions,
    AddTerminal,
    RunTests,
    ProjectActions,
    Settings,
    Sharing,
    Worktrees,
    Status,
    Diagnostics,
    Automation,
    Recovery,
    Activity,
    StartDefaultTerminals,
    Close,
}

impl WorkspaceLaunchAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tasks => "Terminal tasks",
            Self::Sessions => "Launch or stop sessions",
            Self::AddTerminal => "Add terminal",
            Self::RunTests => "Run saved tests",
            Self::ProjectActions => "Project actions",
            Self::Settings => "Workspace settings",
            Self::Sharing => "Sharing",
            Self::Worktrees => "Worktrees",
            Self::Status => "Manage status",
            Self::Diagnostics => "Diagnostics",
            Self::Automation => "Automation and helpers",
            Self::Recovery => "Recovery",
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
    AgentInbox,
    JumpAgent(AgentJump),
    InboxRow(uuid::Uuid),
    AgentBoard,
    /// "Start a team", or "Add agents to the team" while a team runs (`true`).
    StartTeam(bool),
    AddAgent,
    StopTeam,
    Terminals,
    NewWorkspace,
    NewWorktree,
    WorkspaceSettings,
    WorkspaceActions,
    Recovery,
    Files,
    Changes,
    WorkspaceActivity,
    WorkspaceSessions,
    AddTerminal,
    NextWorkspace,
    PreviousWorkspace,
    StopWorkspace,
    StartWorkspace,
    MoveProjectUp,
    MoveProjectDown,
    ToggleWorkspaceSidebar,
    SidebarPanel(crate::sidebar_panel::SidebarPanel),
    ToggleTerminalLayout,
    Machines,
    LocalPlugins,
    ReloadPersonalization,
    TestDesktopNotification,
    ClientUpdate(crate::input::UpdateCommand),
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
            Self::JumpAgent(AgentJump::Next) => "Next agent",
            Self::JumpAgent(AgentJump::Previous) => "Previous agent",
            Self::JumpAgent(AgentJump::Index(_)) => "Jump to agent",
            Self::AgentBoard => "Agent Board",
            Self::AgentInbox | Self::InboxRow(_) => "Agent inbox",
            Self::StartTeam(false) => daedalus_proto::agent_team::START_A_TEAM,
            Self::StartTeam(true) => daedalus_proto::agent_team::ADD_AGENTS_TO_THE_TEAM,
            Self::AddAgent => daedalus_proto::agent_team::ADD_AN_AGENT,
            Self::StopTeam => daedalus_proto::agent_team::STOP_TEAM,
            Self::Terminals => "Terminals",
            Self::NewWorkspace => "New workspace",
            Self::NewWorktree => "New Git worktree",
            Self::WorkspaceSettings => "Workspace settings",
            Self::WorkspaceActions => "Workspace actions",
            Self::Recovery => "Recovery",
            Self::Files => "Files",
            Self::Changes => "Changes",
            Self::WorkspaceActivity => "Workspace activity",
            Self::WorkspaceSessions => "Launch or stop sessions",
            Self::AddTerminal => "Add terminal",
            Self::NextWorkspace => "Next workspace",
            Self::PreviousWorkspace => "Previous workspace",
            Self::StopWorkspace => "Stop workspace",
            Self::StartWorkspace => "Start workspace",
            Self::MoveProjectUp => "Move project up",
            Self::MoveProjectDown => "Move project down",
            Self::ToggleWorkspaceSidebar => "Toggle workspace sidebar",
            Self::SidebarPanel(panel) => panel.title(),
            Self::ToggleTerminalLayout => "Toggle terminal layout",
            Self::Machines => "Machines",
            Self::ClientUpdate(command) => command.label(),
            Self::TestDesktopNotification => "Test desktop notification",
            Self::LocalPlugins => "Local plugins",
            Self::ReloadPersonalization => "Reload personalization from config.toml",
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
            Self::Machines
            | Self::ClientUpdate(_)
            | Self::TestDesktopNotification
            | Self::LocalPlugins
            | Self::ReloadPersonalization
            | Self::ToggleWorkspaceSidebar
            | Self::SwitchTheme(_) => CommandGroup::App,
            _ => CommandGroup::Workspace,
        }
    }

    pub fn matches(self, query: &str) -> bool {
        let aliases = match self {
            Self::Terminals => "back to terminal",
            Self::Machines => "ssh hosts remote connections",
            Self::ReloadPersonalization => "keys palette sound spacing scroll",
            Self::SwitchTheme(_) => "change theme",
            Self::SearchTerminal => "find terminal text",
            Self::ResizeTerminalSplits => "resize terminal splits (f6)",
            Self::CloseImagePreview => "close terminal",
            Self::RunTests => "run tests saved runners",
            Self::StopWorkspace => "docker compose stop containers terminals",
            Self::Recovery => "resume restore shell history",
            Self::Changes => "git diff staged unstaged untracked",
            Self::StartWorkspace => "docker compose start containers terminals",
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
            Self::JumpAgent(AgentJump::Next) => return Some("Alt+Shift+PageDown"),
            Self::JumpAgent(AgentJump::Previous) => return Some("Alt+Shift+PageUp"),
            Self::NextWorkspace => ("Ctrl+Tab", "Ctrl+Tab"),
            Self::PreviousWorkspace => ("Ctrl+Shift+Tab", "Ctrl+Shift+Tab"),
            Self::StopWorkspace | Self::StartWorkspace => ("Cmd+Shift+O", "Ctrl+Shift+O"),
            Self::MoveProjectUp => ("Ctrl+Shift+PageUp", "Ctrl+Shift+PageUp"),
            Self::MoveProjectDown => ("Ctrl+Shift+PageDown", "Ctrl+Shift+PageDown"),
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
        match self {
            Self::CloseTerminal => Some("Stops the selected terminal process after confirmation."),
            Self::StopWorkspace => Some(
                "Stops the terminals and Compose containers of this workspace after confirmation.",
            ),
            _ => None,
        }
    }

    pub fn ui_action(self) -> UiAction {
        match self {
            Self::AgentBoard | Self::Terminals => UiAction::ToggleAgentBoard,
            Self::AgentInbox => UiAction::OpenInbox,
            Self::JumpAgent(jump) => UiAction::JumpAgent(jump),
            Self::InboxRow(id) => UiAction::OpenInboxRow(id),
            Self::StartTeam(grow) => team_action(TeamAction::Open(if grow {
                DraftMode::AddToTeam
            } else {
                DraftMode::Team
            })),
            Self::AddAgent => team_action(TeamAction::Open(DraftMode::AddAgent)),
            Self::StopTeam => team_action(TeamAction::ConfirmStop(true)),
            Self::NewWorkspace => UiAction::NewWorkspace,
            Self::NewWorktree => UiAction::ToggleWorktreeModal,
            Self::WorkspaceSettings => UiAction::WorkspaceSettings,
            Self::WorkspaceActions => UiAction::OpenWorkspaceActions,
            Self::Recovery => UiAction::OpenRecovery,
            Self::Files => UiAction::OpenFiles,
            Self::Changes => UiAction::OpenChanges,
            Self::WorkspaceActivity => UiAction::OpenWorkspaceActivity,
            Self::WorkspaceSessions => UiAction::OpenSessions,
            Self::AddTerminal => UiAction::OpenTerminalLaunch,
            Self::NextWorkspace => UiAction::SwitchWorkspaceNext,
            Self::PreviousWorkspace => UiAction::SwitchWorkspacePrev,
            Self::StopWorkspace => UiAction::StopWorkspace,
            Self::StartWorkspace => UiAction::StartWorkspace,
            Self::MoveProjectUp => UiAction::MoveProject { up: true },
            Self::MoveProjectDown => UiAction::MoveProject { up: false },
            Self::ToggleWorkspaceSidebar => UiAction::ToggleSidebar,
            Self::SidebarPanel(panel) => UiAction::ToggleSidebarPanel(panel),
            Self::ToggleTerminalLayout => UiAction::ToggleZoom,
            Self::Machines => UiAction::OpenMachines,
            Self::ClientUpdate(command) => UiAction::ClientUpdate(command),
            Self::TestDesktopNotification => UiAction::TestDesktopNotification,
            Self::LocalPlugins => UiAction::LocalPlugins,
            Self::ReloadPersonalization => UiAction::ReloadPersonalization,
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

fn team_action(action: TeamAction) -> UiAction {
    UiAction::AgentBoard(crate::agent_board::Action::Team(action))
}

pub struct ImageUpload {
    pub remote_host: Option<String>,
    pub workspace: WorkspaceId,
    pub pane: PaneId,
    pub workspace_name: String,
    pub terminal_name: String,
    pub session: uuid::Uuid,
    pub navigation: u64,
    pub png: Vec<u8>,
}
impl std::fmt::Debug for ImageUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageUpload")
            .field("pane", &self.pane)
            .field("size", &self.png.len())
            .finish_non_exhaustive()
    }
}
