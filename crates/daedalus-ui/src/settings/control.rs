use super::{
    AdvancedField, ElementCardControl, PaneWidgetPreset, PresetExecutable, TerminalPreset,
    WidgetElementKind, WidgetOutputChoice,
};
use crate::{agent_preset::AgentPreset, theme::ThemePreference};
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::workbench::{
    WidgetDensity, WidgetStatusPresentation, WidgetStyle, WidgetSurface,
};
use daedalus_proto::{AgentState, PaneRole, StatusLevel};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Control {
    LaunchArguments,
    LaunchShell,
    LaunchEnvironment,
    LaunchPreset,
    ChooseLaunchPreset(TerminalPreset),
    TerminalLaunchAdvanced,
    LaunchCustomTerminal,
    WorkspacePage,
    WorkspaceName,
    WorkspaceSplit,
    WorkspaceSplitWidth,
    PanelPreset(super::SidePanel),
    ChoosePanelPreset(super::SidePanel, Option<usize>),
    WorkspaceLoadCurrent,
    PreferencesPage,
    ClientScopeHeading,
    WorkspaceScopeHeading,
    PreferenceTheme,
    ChoosePreferenceTheme(ThemePreference),
    PreferenceAgent,
    ChoosePreferenceAgent(AgentPreset),
    PreferenceFont,
    ApplyPreferenceFont,
    ChooseWorktreeParent,
    ResetWorktreeParent,
    ResetControls,
    RestoreControls,
    ControlsDetail(usize),
    CancelControls,
    ConfirmControls,
    AlertPreference(super::AlertControl),
    PreferenceSidebarPanel(crate::sidebar_panel::SidebarPanel),
    AssignmentsPage,
    WidgetsPage,
    CustomWidgetsPage,
    SharingPage,
    TemplatesPage,
    SelectTemplate(usize),
    UseTemplate,
    NewLibraryTemplate,
    EditLibraryTemplate,
    RemoveLibraryTemplate,
    ReviewLibraryTemplate,
    ExportLibraryTemplate,
    TemplateLibraryEmpty,
    AgentDispatch,
    DiagnosticsPage,
    DiagnosticRefresh,
    DiagnosticCopy,
    DiagnosticHeading(usize),
    DiagnosticLine(usize),
    StatusPage,
    StatusBack,
    StatusExternalHeading,
    StatusAgentHeading,
    StatusSourcesHeading,
    StatusNoAgents,
    StatusSourcesEmpty,
    StatusAgentPane,
    ChooseStatusAgent(usize),
    ClearListedStatus(usize),
    ClearAllStatusSources,
    StatusSource,
    StatusLabel,
    StatusDetail,
    StatusLevelChoice,
    ChooseStatusLevel(StatusLevel),
    PublishStatus,
    ClearStatus,
    AgentStateChoice,
    ChooseAgentState(AgentState),
    SetAgentStatus,
    SelectAssignment(usize),
    SelectWidget(usize),
    CustomNew,
    CustomEdit,
    CustomDuplicate,
    CustomRemove,
    CustomPin,
    CustomMove,
    CustomMoveLater,
    CustomSharing,
    CustomBack,
    CustomKeepEditing,
    CustomDiscardDraft,
    CustomTemplate,
    ChooseWidgetTemplate(Option<usize>),
    LoadWidgetTemplate,
    CustomName,
    CustomSourceHeading,
    CustomSourceInAdvanced,
    CustomToggleFieldSelectors,
    CustomToggleElementPreview,
    CustomCommandSource,
    CustomPublishedSource,
    CustomObservedHeading,
    CustomObservedKey(usize),
    CustomObservedDetailKey(usize),
    CustomMissingPreviewFields,
    CustomPreviewFreshness,
    CustomManage,
    CustomExecutable,
    CustomArguments,
    CustomInterval,
    CustomOutput,
    ChooseWidgetOutput(WidgetOutputChoice),
    CustomPublish,
    CustomSummary,
    CustomDetails,
    CustomUrl,
    CustomPrimaryAction,
    ChooseWidgetAction(Option<usize>),
    CustomStyle,
    CustomEditorDefinition,
    StyleChoice(WidgetStyle),
    DensityChoice(WidgetDensity),
    SurfaceChoice(WidgetSurface),
    StatusChoice(WidgetStatusPresentation),
    CustomAppearance,
    CustomAccent,
    CustomWidth,
    CustomIcon,
    CustomDensity,
    CustomSurface,
    CustomStatusPresentation,
    CustomElements,
    CustomElementAddLabel,
    CustomElementAddStatus,
    CustomElementAddCounter,
    CustomElementAddProgress,
    CustomElementAddButton,
    CustomElementTarget,
    ChooseWidgetElement(usize),
    GoToWidgetElement,
    ToggleAllWidgetElements,
    ElementCard(usize, ElementCardControl),
    CustomElementPosition,
    CustomElementType,
    ChooseWidgetElementKind(WidgetElementKind),
    CustomElementPrev,
    CustomElementNext,
    CustomElementEarlier,
    CustomElementLater,
    CustomElementRemove,
    CustomElementText,
    CustomElementSource,
    CustomElementField,
    CustomElementCaption,
    CustomElementMax,
    CustomElementAction,
    ChooseWidgetElementAction(usize),
    CustomElementActionId,
    CustomInspect,
    CustomPreview,
    CustomPreviewHeading,
    CustomDetail(usize),
    RunnerRecipient,
    ForwardOutput,
    RerunOutput,
    CustomViewAction(usize),
    CustomRefresh,
    CustomAdvanced,
    CustomOpenDefinition,
    CustomAdvancedField(AdvancedField),
    CustomDiscardDefinition,
    CustomDefinition,
    CustomApplyDefinition,
    CustomReloadDefinition,
    CustomSave,
    CustomSaveTemplate,
    CustomPath,
    CustomRoot,
    CustomImport,
    SharingChooseImport,
    SharingChooseExport,
    CustomExport,
    CustomImportTemplate,
    CustomExportTemplate,
    CustomRepo,
    CustomApplyImport,
    CustomResolve,
    CustomResolveIncoming,
    ServiceWidget,
    RunnerWidget,
    PaneWidgetVisibility(PaneRole),
    ChoosePaneWidgetVisibility(PaneRole, Option<bool>),
    ServicePreset,
    ServiceLabel,
    RunnerPreset,
    ChoosePaneWidgetPreset(PaneRole, PaneWidgetPreset),
    CustomPaneWidgetPreset(PaneRole),
    RunnerLabel,
    RunnerDuration,
    ChooseRunnerDuration(Option<bool>),
    RunnerWarnings,
    ChooseRunnerWarnings(Option<bool>),
    CargoTestShortcut,
    CargoCheckShortcut,
    Prev,
    Next,
    TogglePresetList,
    Add,
    AddAgent(DefaultAgent),
    Remove,
    #[default]
    Name,
    Role,
    ChooseRole(PaneRole),
    LaunchAfterSaving,
    PresetLaunchFailure(usize),
    PreviousLaunchFailures,
    NextLaunchFailures,
    RetryPresetLaunch,
    Executable,
    ExecutablePreset,
    ChooseExecutablePreset(PresetExecutable),
    Argument(usize),
    DropArgument(usize),
    AddArgument,
    CloseSettings,
    Cancel,
    Save,
    Launch,
}
use Control::*;

impl Control {
    /// The short agent name on an add-agent button ("+ Agy", "Add Agy"). `None` for any other
    /// control and for agents the assignments page offers no button for.
    pub fn add_agent_name(self) -> Option<&'static str> {
        let AddAgent(agent) = self else {
            return None;
        };
        match agent {
            DefaultAgent::Agy => Some("Agy"),
            DefaultAgent::Claude => Some("Claude"),
            DefaultAgent::Codex => Some("Codex"),
            DefaultAgent::Shell => None,
        }
    }

    pub fn is_settings_navigation(self) -> bool {
        matches!(
            self,
            WorkspacePage
                | PreferencesPage
                | AssignmentsPage
                | WidgetsPage
                | CustomWidgetsPage
                | SharingPage
                | TemplatesPage
                | AgentDispatch
                | DiagnosticsPage
                | StatusPage
        ) || self.is_widget_editor_navigation()
    }

    pub fn settings_scope_heading(self) -> Option<&'static str> {
        match self {
            ClientScopeHeading => Some("This client"),
            WorkspaceScopeHeading => Some("This workspace"),
            _ => None,
        }
    }

    pub fn is_widget_editor_navigation(self) -> bool {
        matches!(
            self,
            CustomEditorDefinition | CustomAppearance | CustomElements | CustomAdvanced
        )
    }

    pub(crate) fn primary(self) -> bool {
        matches!(
            self,
            Save | CustomSave
                | CustomApplyImport
                | CustomApplyDefinition
                | ForwardOutput
                | RerunOutput
                | ApplyPreferenceFont
                | LaunchCustomTerminal
        )
    }
    pub fn status_heading(self) -> Option<&'static str> {
        match self {
            Self::StatusExternalHeading => Some("External status"),
            Self::StatusAgentHeading => Some("Agent state"),
            Self::StatusSourcesHeading => Some("External statuses"),
            _ => None,
        }
    }

    pub fn is_multiline_field(self) -> bool {
        matches!(self, Self::Argument(_)) || self.is_text_editor()
    }

    pub(crate) fn is_text_editor(self) -> bool {
        matches!(
            self,
            Self::CustomDefinition | Self::LaunchArguments | Self::LaunchEnvironment
        ) || matches!(self, Self::CustomAdvancedField(field) if field.is_json())
    }

    pub fn field_placeholder(self) -> Option<&'static str> {
        matches!(self, CustomSummary | CustomDetails).then_some("source:field")
    }

    pub fn field_label(self) -> Option<String> {
        Some(match self.element_base() {
            WorkspaceName => "Workspace name".into(),
            WorkspaceSplitWidth => "Agent column width (%)".into(),
            PreferenceFont => "Terminal font size".into(),
            Name => "Name".into(),
            Executable => "Executable".into(),
            LaunchArguments => "Arguments, one per line".into(),
            LaunchShell => "Shell path".into(),
            LaunchEnvironment => "Environment, NAME=value per line".into(),
            Argument(i) => format!("Argument {}", i + 1),
            ServiceLabel => "Service label".into(),
            RunnerLabel => "Runner label".into(),
            CustomPaneWidgetPreset(PaneRole::Service) => "Service custom preset".into(),
            CustomPaneWidgetPreset(PaneRole::Runner) => "Runner custom preset".into(),
            CustomName => "Widget name".into(),
            CustomExecutable => "Executable".into(),
            CustomArguments => "Arguments (JSON)".into(),
            CustomInterval => "Refresh seconds".into(),
            CustomPublish => "Published status key".into(),
            CustomSummary => "Bar fields".into(),
            CustomDetails => "Detail fields".into(),
            CustomUrl => "Open URL".into(),
            CustomAccent => "Accent (#RRGGBB)".into(),
            CustomWidth => "Width (px)".into(),
            CustomIcon => "Icon".into(),
            CustomElementText => "Label text".into(),
            CustomElementSource => "Source ID".into(),
            CustomElementField => "Field".into(),
            CustomElementCaption => "Field label".into(),
            CustomElementMax => "Maximum".into(),
            CustomElementActionId => "Action ID".into(),
            CustomPath => "TOML file path".into(),
            CustomRoot => "New workspace folder (optional, on daemon host)".into(),
            CustomDefinition => "Widget definition (JSON)".into(),
            CustomAdvancedField(field) => field.label().into(),
            StatusSource => "Source".into(),
            StatusLabel => "Label".into(),
            StatusDetail => "Detail".into(),
            _ => return None,
        })
    }
}
