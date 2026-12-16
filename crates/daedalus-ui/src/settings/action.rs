use super::{TerminalLaunchMode, TerminalLaunchOptions};
use crate::workspace_widgets::WorkspaceWidgets;
use crate::{agent_preset::AgentPreset, assignments::Assignment, theme::ThemePreference};
use daedalus_proto::{PaneId, WorkspaceId};

#[derive(Debug)]
pub enum SettingsAction {
    None,
    Cancel,
    Save(Vec<Assignment>),
    Launch(Vec<Assignment>, Vec<String>),
    RetryPresetLaunch,
    SaveWidgets(WorkspaceWidgets),
    SaveWorkspace,
    ReloadWorkspace,
    LaunchTerminal {
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        navigation: u64,
        options: TerminalLaunchOptions,
        assignment: Option<Assignment>,
    },
    InspectWidget(usize),
    ReloadTemplateLibrary,
    PickLibraryTemplate,
    SaveLibraryTemplateFile(Box<daedalus_proto::workbench::WidgetTemplate>),
    OpenAgents,
    RefreshDiagnostics,
    CopyDiagnostics,
    PickSharingImport(WorkspaceId),
    PickSharingExport(WorkspaceId),
    ChooseRunnerRecipient(WorkspaceId, PaneId),
    ForwardRunnerFailure(WorkspaceId, PaneId),
    RerunRunnerFailure(WorkspaceId, PaneId),
    SetPreferenceTheme(ThemePreference),
    SetPreferenceAgent(AgentPreset),
    SetPreferenceFont(f32),
    ChooseWorktreeParent,
    ResetWorktreeParent,
    ResetControls,
    RestoreControls,
    ApplyControls(crate::view_preferences::ControlsChange),
    AlertPreference(super::AlertControl),
    SetSidebarPanelDefault(crate::sidebar_panel::SidebarPanel, bool),
    ClearPublishedStatus(WorkspaceId, Option<String>),
    Workbench {
        operation: crate::workbench_operation::WorkbenchOperation,
        request: Box<daedalus_proto::ClientMessage>,
    },
}
