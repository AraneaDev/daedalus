use crate::{agent_preset::AgentPreset, theme::ThemePreference};
use crate::{
    assignments::Assignment, widget_editor::WidgetEditor, workspace_widgets::WorkspaceWidgets,
};
use daedalus_proto::workbench::{
    WidgetDensity, WidgetStatusPresentation, WidgetStyle, WidgetSurface,
};
use daedalus_proto::{
    AgentState, PaneId, PaneRole, ProjectSetupBaseline, StatusLevel, WorkspaceId,
};
use std::sync::atomic::{AtomicU64, Ordering};
mod terminal_launch;
pub use terminal_launch::{TerminalLaunchMode, TerminalLaunchOptions, TerminalPreset};
mod argument_text;
pub use argument_text::argument_line_ranges;
pub(crate) use argument_text::{
    ARGUMENT_FIELD_HEIGHT, ARGUMENT_LINE_HEIGHT, DEFINITION_CAPTION_HEIGHT,
};
mod assignments;
pub use assignments::PresetExecutable;
mod choices;
pub use choices::WidgetOutputChoice;
mod custom;
pub use crate::widget_editor::{AdvancedField, WidgetElementKind};
pub use custom::{ElementCardControl, WidgetAppearanceGroup};
mod diagnostics;
mod preset_launch;
mod templates;
pub use diagnostics::DiagnosticSection;
mod fields;
mod layout;
pub use layout::{PaneWidgetGroupLayout, SettingsLayout};
mod navigation;
mod output;
pub(crate) use output::OutputRow;
mod pane_widgets;
pub use pane_widgets::{PaneWidgetGroup, PaneWidgetPreset};
mod preferences;
mod reading_text;
pub(crate) use reading_text::{
    OUTPUT_INSET, OUTPUT_ROW, REPORT_FONT, REPORT_INSET, REPORT_LINE, WrappedTextCache,
    output_columns,
};
mod workspace;
pub use preferences::ProfilePreferences;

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
    SetSidebarPanelDefault(crate::sidebar_panel::SidebarPanel, bool),
    ClearPublishedStatus(WorkspaceId, Option<String>),
    Workbench {
        operation: crate::workbench_operation::WorkbenchOperation,
        request: Box<daedalus_proto::ClientMessage>,
    },
}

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
    Agy,
    Claude,
    Codex,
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

const PAGE_SIZE: usize = 3;

impl Control {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    Workspace,
    Preferences,
    #[default]
    Assignments,
    PaneWidgets,
    CustomWidgets,
    Templates,
    Diagnostics,
    Status,
    TerminalLaunch,
}

static NEXT_SAVE_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
struct PendingSave {
    request_id: u64,
    workspace_id: WorkspaceId,
    launch: Vec<Assignment>,
    assignments: Vec<Assignment>,
}

#[derive(Clone, Debug)]
struct WidgetExitConfirmation {
    return_focus: Control,
    select_all: bool,
    from_end: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SettingsDialog {
    pub open: bool,
    standalone_output: Option<&'static str>,
    sharing_workspace_label: String,
    sharing_import_file: Option<std::path::PathBuf>,
    output_runner: Option<PaneId>,
    runner_heading: Option<String>,
    pub(crate) runner_assignment: Option<Assignment>,
    pub(crate) runner_recipient: Option<PaneId>,
    pub output_opener: Option<crate::output_opener::OutputOpener>,
    pub error: Option<String>,
    pending_save: Option<PendingSave>,
    preset_launch: preset_launch::PresetLaunch,
    pending_pane_widgets: Option<(WorkspaceId, u64)>,
    workspace_draft: workspace::WorkspaceDraft,
    pub profile_preferences: ProfilePreferences,
    local_preferences_only: bool,
    pending_status: Option<diagnostics::PendingStatusUpdate>,
    page: Page,
    open_picker: Option<Control>,
    terminal_launch: Option<terminal_launch::TerminalLaunchForm>,
    pub custom_supported: bool,
    pub custom: WidgetEditor,
    pending_widget_refreshes: std::collections::HashMap<WorkspaceId, custom::PendingWidgetRefresh>,
    widget_exit_confirmation: Option<WidgetExitConfirmation>,
    selected_template: Option<String>,
    template_edit: Option<templates::TemplateEdit>,
    template_read: templates::TemplateRead,
    template_write: Option<templates::TemplateWrite>,
    template_library_needs_reload: bool,
    template_notice: Option<&'static str>,
    pub diagnostics: diagnostics::Diagnostics,
    pub widgets: WorkspaceWidgets,
    pane_widget_baseline: WorkspaceWidgets,
    custom_pane_presets: std::collections::HashMap<PaneRole, pane_widgets::CustomPresetDraft>,
    pub widget_workspace: Option<WorkspaceId>,
    pub setup_baseline: ProjectSetupBaseline,
    initial_preset_defaults: Vec<Assignment>,
    pub widgets_saved: bool,
    automatic_service_widget: bool,
    automatic_runner_widget: bool,
    pub cargo_shortcuts_available: bool,
    assignments: assignments::AssignmentPage,
    pub focus: Control,
    pub(crate) navigation_focus_visible: bool,
    pub invalid_field: Option<Control>,
    revision: u64,
    scroll_revisions: u64,
    first_row: usize,
    editor_scroll_line: Option<(Control, usize)>,
    select_all: bool,
    // Byte offset from the end keeps the caret at the end when switching fields.
    from_end: usize,
}

impl SettingsDialog {
    /// Hides the dialog. The output opener stays in place; `cancel_settings`
    /// takes it first to return focus, and the next `begin` resets it.
    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn show_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    pub fn is_saving(&self) -> bool {
        self.pending_save.is_some()
            || self.pending_pane_widgets.is_some()
            || self.workspace_draft.pending.is_some()
            || self.preset_launch.pending.is_some()
            || self
                .terminal_launch
                .as_ref()
                .is_some_and(|form| form.pending.is_some())
    }

    pub fn start_pane_widget_save(&mut self, workspace_id: WorkspaceId) -> u64 {
        let token = NEXT_SAVE_REQUEST.fetch_add(1, Ordering::Relaxed);
        self.pending_pane_widgets = Some((workspace_id, token));
        self.widgets_saved = false;
        self.error = None;
        token
    }

    pub fn finish_pane_widget_save(&mut self, workspace_id: WorkspaceId, token: u64) -> bool {
        if self.pending_pane_widgets != Some((workspace_id, token)) {
            return false;
        }
        self.pending_pane_widgets = None;
        true
    }

    pub fn fail_pane_widget_save(&mut self) {
        if self.pending_pane_widgets.take().is_some() {
            self.error = Some(
                "Connection lost before the daemon confirmed the widget settings. Reconnect to retry."
                    .into(),
            );
        }
    }

    pub fn start_save(
        &mut self,
        workspace_id: WorkspaceId,
        launch: Vec<Assignment>,
        assignments: Vec<Assignment>,
    ) -> u64 {
        let request_id = NEXT_SAVE_REQUEST.fetch_add(1, Ordering::Relaxed);
        self.error = None;
        self.pending_save = Some(PendingSave {
            request_id,
            workspace_id,
            launch,
            assignments,
        });
        request_id
    }

    pub fn finish_save(
        &mut self,
        workspace_id: WorkspaceId,
        request_id: u64,
        saved: bool,
    ) -> Option<Vec<Assignment>> {
        let pending = self.pending_save.as_ref()?;
        if pending.workspace_id != workspace_id || pending.request_id != request_id {
            return None;
        }
        let pending = self.pending_save.take()?;
        if saved {
            self.adopt_saved_assignments(pending.assignments, !pending.launch.is_empty());
        }
        Some(pending.launch)
    }

    pub fn adopt_saved_assignments(&mut self, assignments: Vec<Assignment>, launching: bool) {
        let previous = self
            .setup_baseline
            .assignments
            .as_deref()
            .unwrap_or(&self.initial_preset_defaults);
        if launching || previous != assignments.as_slice() {
            self.clear_launch_marks();
        }
        self.setup_baseline.assignments = Some(assignments);
        self.initial_preset_defaults.clear();
    }

    pub fn fail_pending_save(&mut self, message: String) {
        if self.pending_save.take().is_some() {
            self.error = Some(message);
        }
    }

    fn rows(&self) -> Vec<Vec<Control>> {
        if let Some(form) = &self.terminal_launch {
            return form.rows(self);
        }
        if self.is_standalone_output() {
            return self.standalone_output_controls();
        }
        if self.widget_editor_page().is_some() {
            return self.custom_rows(vec![
                CustomEditorDefinition,
                CustomAppearance,
                CustomElements,
                CustomAdvanced,
            ]);
        }
        if self.local_preferences_only {
            return self.preference_rows(vec![PreferencesPage]);
        }
        let mut pages = vec![WorkspaceScopeHeading];
        if self.custom_supported {
            pages.push(WorkspacePage);
        }
        pages.extend([AssignmentsPage, WidgetsPage]);
        if self.custom_supported {
            pages.push(CustomWidgetsPage);
        }
        if self.custom_supported {
            pages.extend([TemplatesPage, SharingPage]);
        }
        pages.extend([
            StatusPage,
            AgentDispatch,
            ClientScopeHeading,
            PreferencesPage,
            DiagnosticsPage,
        ]);
        match self.page {
            Page::TerminalLaunch => unreachable!("terminal launch rows are handled by the form"),
            Page::Preferences => self.preference_rows(pages),
            Page::Workspace => {
                let mut actions = vec![Cancel, Save];
                if self.workspace_draft.conflict {
                    actions.insert(0, WorkspaceLoadCurrent);
                }
                vec![
                    pages,
                    vec![WorkspaceName],
                    vec![WorkspaceSplit],
                    vec![WorkspaceSplitWidth],
                    actions,
                ]
            }
            Page::Assignments => self.assignment_rows(pages),
            Page::PaneWidgets => self.pane_widget_rows(pages),
            Page::CustomWidgets => self.custom_rows(pages),
            Page::Templates => self.template_rows(pages),
            Page::Diagnostics => self.diagnostic_rows(pages),
            Page::Status => self.status_rows(pages),
        }
    }

    pub(crate) fn is_pane_widgets_page(&self) -> bool {
        self.page == Page::PaneWidgets
    }

    pub(crate) fn is_workspace_page(&self) -> bool {
        self.page == Page::Workspace
    }

    pub fn sharing_active(&self) -> bool {
        self.open && self.is_custom_page() && self.custom.sharing
    }

    pub fn set_sharing_workspace_label(&mut self, label: String) {
        self.sharing_workspace_label = label;
    }

    pub fn set_sharing_import_file(&mut self, path: std::path::PathBuf) {
        self.set_value(CustomPath, &path.to_string_lossy());
        self.sharing_import_file = Some(path);
        self.set_focus(CustomImport);
    }

    pub fn is_assignments_page(&self) -> bool {
        self.page == Page::Assignments
    }

    pub fn is_status_page(&self) -> bool {
        self.page == Page::Status
    }

    pub fn is_diagnostics_page(&self) -> bool {
        self.page == Page::Diagnostics
    }

    pub fn is_templates_page(&self) -> bool {
        self.page == Page::Templates
    }

    pub fn is_custom_page(&self) -> bool {
        self.page == Page::CustomWidgets
    }

    pub fn is_import_review_text(&self, control: Control) -> bool {
        self.is_custom_page() && self.custom.sharing && matches!(control, CustomDetail(_))
    }

    pub fn open_widget_report(&mut self, index: usize) -> bool {
        if !self.custom.open_details(index) {
            return false;
        }
        self.reattach_widget_refresh();
        self.first_row = 0;
        self.set_focus(CloseSettings);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub(crate) fn is_widget_report(&self) -> bool {
        self.is_custom_page()
            && self.custom.showing_details
            && !self.custom.sharing
            && !self.custom.action_output
            && !self.is_standalone_output()
    }

    pub(crate) fn is_widget_report_text(&self, control: Control) -> bool {
        self.is_widget_report() && matches!(control, CustomDetail(_))
    }

    pub fn widget_report(&self) -> Option<&daedalus_proto::workbench::WidgetResult> {
        self.custom
            .preview
            .as_ref()
            .filter(|_| self.is_widget_report())
    }

    pub fn is_read_only_text(&self, control: Control) -> bool {
        matches!(
            control.element_base(),
            DiagnosticHeading(_)
                | DiagnosticLine(_)
                | StatusNoAgents
                | StatusSourcesEmpty
                | PresetLaunchFailure(_)
                | CustomPreviewHeading
                | CustomSourceHeading
                | CustomSourceInAdvanced
                | CustomObservedHeading
                | CustomMissingPreviewFields
                | CustomPreviewFreshness
                | CustomElementPosition
                | TemplateLibraryEmpty
        ) || control.status_heading().is_some()
            || control.settings_scope_heading().is_some()
            || self.is_import_review_text(control)
            || self.is_widget_report_text(control)
            || (matches!(control, CustomDetail(_))
                && self.custom.tested_widget_definition().is_some())
            || (self.is_custom_page()
                && self.custom.showing_details
                && matches!(control, CustomDetail(index) if self.output_row(index).is_some() || self.is_composed_detail(index)))
    }

    pub(crate) fn is_standard_button(&self, control: Control) -> bool {
        !matches!(
            control,
            SelectWidget(_)
                | SelectTemplate(_)
                | CustomDetail(_)
                | ElementCard(_, ElementCardControl::Heading)
        ) && control.field_label().is_none()
            && control.picker().is_none()
            && control.widget_appearance_group().is_none()
            && self.checkbox_checked(control).is_none()
            && !self.is_read_only_text(control)
    }

    pub fn open_custom_page(&mut self) {
        self.activate(CustomWidgetsPage);
    }

    pub fn control_order(&self) -> impl Iterator<Item = Control> + use<> {
        let rows = self.rows();
        let preview = [
            CustomPreviewHeading,
            CustomPreviewFreshness,
            CustomDetail(0),
        ]
        .map(|control| {
            (self.widget_editor_page() == Some(CustomElements)
                && !rows.iter().flatten().any(|candidate| *candidate == control))
            .then_some(control)
        });
        self.has_header_close()
            .then_some(CloseSettings)
            .into_iter()
            .chain(rows.into_iter().flatten())
            .chain(preview.into_iter().flatten())
    }

    pub(crate) fn has_header_close(&self) -> bool {
        !self.is_standalone_output() && self.widget_editor_page().is_none()
    }

    pub fn begin(&mut self, entries: Vec<Assignment>) {
        self.begin_with_setup_baseline(entries, ProjectSetupBaseline::default());
    }

    pub fn begin_with_setup_baseline(
        &mut self,
        entries: Vec<Assignment>,
        setup_baseline: ProjectSetupBaseline,
    ) {
        self.detach_status_feedback();
        let initial_preset_defaults = if setup_baseline.assignments.is_none() {
            entries.clone()
        } else {
            Vec::new()
        };
        *self = Self {
            open: true,
            revision: self.revision.wrapping_add(1),
            assignments: assignments::AssignmentPage::new(entries),
            setup_baseline,
            initial_preset_defaults,
            pending_status: self.pending_status.take(),
            pending_widget_refreshes: std::mem::take(&mut self.pending_widget_refreshes),
            ..Default::default()
        };
        if self.assignments.is_empty() {
            self.focus = Add;
        }
    }

    pub fn label(&self, c: Control) -> String {
        if let Some(form) = &self.terminal_launch {
            if let Some(label) = form.label(c) {
                return label;
            }
            if let (Some(label), Some(value)) = (c.field_label(), form.value(c)) {
                return format!("{label}   {value}");
            }
        }
        if let Some(label) = self.preference_label(c) {
            return label;
        }
        if c == SharingPage {
            return "Sharing".into();
        }
        if c == RunnerRecipient {
            return "Send to agent".into();
        }
        if c == ForwardOutput {
            return "Forward failure".into();
        }
        if c == RerunOutput {
            return "Rerun".into();
        }
        if self.is_standalone_output() && c == Cancel {
            return "Close".into();
        }
        if c == CustomBack && self.widget_editor_page().is_some() {
            return "Back to Settings".into();
        }
        if let Some(label) = self.diagnostic_label(c) {
            return label;
        }
        if let Some(label) = self.template_label(c).or_else(|| self.custom_label(c)) {
            return label;
        }
        if let Some(label) = self
            .pane_widget_label(c)
            .or_else(|| self.assignment_label(c))
        {
            return label;
        }
        match c {
            ClientScopeHeading | WorkspaceScopeHeading => {
                c.settings_scope_heading().unwrap_or_default().into()
            }
            WorkspacePage => "Workspace".into(),
            WorkspaceName | WorkspaceSplitWidth => format!(
                "{}   {}",
                c.field_label().unwrap_or_default(),
                self.value(c).unwrap_or_default()
            ),
            WorkspaceSplit => "Split terminal view".into(),
            WorkspaceLoadCurrent => "Load current settings".into(),
            AssignmentsPage => "Launch presets".into(),
            WidgetsPage => "Pane widgets".into(),
            AgentDispatch => "Agent Board".into(),
            CloseSettings => "Close".into(),
            Cancel => "Cancel".into(),
            Save => "Save".into(),
            _ => String::new(),
        }
    }

    #[cfg(test)]
    pub fn accessibility_description(&self) -> String {
        let mut description = format!("{}. Focused: {}.", self.heading(), self.label(self.focus));
        if self.select_all && self.focus.field_label().is_some() {
            description.push_str(" All text selected.");
        }
        let feedback = if self.widget_exit_prompt().is_some()
            || self.is_saving()
            || self.error.is_some()
            || self.widget_recovery_hint().is_some()
        {
            Some(self.hint())
        } else {
            self.widget_report_refresh_feedback()
                .map(|(message, _)| message)
                .or_else(|| self.widget_save_feedback())
                .or(self.template_notice)
                .or_else(|| self.preset_launch_feedback().map(|(message, _)| message))
        };
        if let Some(message) = feedback {
            description.push(' ');
            description.push_str(message);
        }
        description
    }

    pub(crate) fn visible_label(&self, control: Control, columns: usize) -> String {
        if control == self.focus
            && let (Some(label), Some(text)) = (control.field_label(), self.value(control))
        {
            return crate::text_edit::editable_label(
                &label,
                text,
                text.len() - self.from_end,
                columns,
            );
        }
        self.label(control)
    }

    pub fn widget_report_refresh_feedback(&self) -> Option<(&str, bool)> {
        self.is_custom_page()
            .then(|| self.custom.report_refresh_feedback())
            .flatten()
    }

    pub(crate) fn hint(&self) -> &str {
        if let Some(prompt) = self.widget_exit_prompt() {
            prompt
        } else if let Some(form) = self
            .terminal_launch
            .as_ref()
            .filter(|form| form.pending.is_some())
        {
            form.mode.progress()
        } else if self.preset_launch.pending.is_some() {
            "Starting terminals…"
        } else if self.is_saving() {
            "Saving workspace settings…"
        } else if let Some(error) = self
            .error
            .as_deref()
            .or_else(|| self.widget_recovery_hint())
        {
            error
        } else if let Some((message, _)) = self.status_feedback().or_else(|| {
            self.preset_launch_feedback()
                .filter(|(_, failed)| *failed || !self.select_all || !self.field_has_text())
        }) {
            message
        } else if let Some((message, _)) = self.widget_report_refresh_feedback() {
            message
        } else if let Some(message) = self.widget_save_feedback().or(self.template_notice) {
            message
        } else if self.is_custom_page() && self.custom.is_reviewing_import() {
            "Reviewing workspace configuration…"
        } else if self.is_custom_page()
            && let Some(path) = self.next_import_conflict()
        {
            path
        } else if self.is_custom_page()
            && !self.is_widget_report()
            && (self.custom.draft.is_none() || self.custom.has_current_widget_test())
            && let Some(preview) = &self.custom.preview
        {
            &preview.label
        } else if self.select_all && self.field_has_text() {
            "All text selected · Type to replace"
        } else if self.is_pane_widgets_page() && self.widgets_saved {
            "Widget settings saved"
        } else {
            self.workspace_settings_feedback().unwrap_or_default()
        }
    }

    fn field_has_text(&self) -> bool {
        self.value(self.focus)
            .is_some_and(|value| !value.is_empty())
    }

    pub fn position_label(&self) -> String {
        if self.page != Page::Assignments {
            String::new()
        } else if self.assignments.is_empty() {
            "No assignments".into()
        } else {
            format!(
                "{} of {}",
                self.assignments.selected + 1,
                self.assignments.len()
            )
        }
    }

    pub fn heading(&self) -> String {
        if let Some(heading) = &self.runner_heading {
            heading.clone()
        } else if self.is_terminal_launch() {
            String::new()
        } else if self.is_standalone_output() {
            self.custom
                .preview
                .as_ref()
                .map_or_else(String::new, |result| {
                    let level = match result.level {
                        daedalus_proto::StatusLevel::Info => "Status",
                        daedalus_proto::StatusLevel::Ok => "OK",
                        daedalus_proto::StatusLevel::Warn => "Warning",
                        daedalus_proto::StatusLevel::Error => "Error",
                    };
                    format!("{level} · {}", result.label)
                })
        } else if self.page == Page::Diagnostics {
            "Diagnostics and activity".into()
        } else if self.page == Page::Status {
            "Publish workspace status".into()
        } else if self.is_templates_page() && self.template_edit.is_none() {
            "Widget templates".into()
        } else if self.is_custom_page() || self.template_edit.is_some() {
            if self.custom.sharing {
                "Workspace sharing".into()
            } else if self.custom.showing_details {
                self.custom
                    .selected()
                    .map_or_else(|| "Widget details".into(), |widget| widget.name.clone())
            } else if let Some(page) = self.widget_editor_page() {
                self.label(page)
            } else {
                "Custom widgets".into()
            }
        } else if self.is_pane_widgets_page() {
            "Pane widgets".into()
        } else if self.is_workspace_page() {
            "Workspace".into()
        } else if self.is_preferences_page() {
            "Preferences".into()
        } else {
            "Launch presets".into()
        }
    }

    pub fn dialog_title(&self) -> &'static str {
        if let Some(form) = &self.terminal_launch {
            form.mode.title()
        } else if self.widget_editor_page().is_some() {
            let existing = self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| draft.existing);
            match (self.template_edit.is_some(), existing) {
                (true, true) => "Edit template",
                (true, false) => "New template",
                (false, true) => "Edit widget",
                (false, false) => "New widget",
            }
        } else {
            self.standalone_output.unwrap_or("Workspace settings")
        }
    }

    pub fn widget_editor_page(&self) -> Option<Control> {
        if (!self.is_custom_page() && self.template_edit.is_none())
            || self.is_standalone_output()
            || self.custom.sharing
            || self.custom.showing_details
        {
            return None;
        }
        let draft = self.custom.draft.as_ref()?;
        Some(if self.custom.advanced || draft.advanced_fields.is_some() {
            CustomAdvanced
        } else if draft.editing_element.is_some() {
            CustomElements
        } else if draft.editing_appearance {
            CustomAppearance
        } else {
            CustomEditorDefinition
        })
    }

    pub fn guidance(&self) -> [&str; 2] {
        if self.is_standalone_output() {
            return if self.custom.action_output {
                ["Scroll with arrow or page keys.", ""]
            } else {
                [
                    "The widget changed. Run the action again for current output.",
                    "",
                ]
            };
        }
        match self.page {
            Page::TerminalLaunch => ["", ""],
            Page::Preferences if self.profile_preferences.agent_override.is_some() => [
                "This session uses the --agent override.",
                "The saved default applies on a future launch.",
            ],
            Page::Preferences => ["", ""],
            Page::Workspace => ["", ""],
            Page::Assignments if self.assignments.is_empty() => {
                ["Add a command or agent preset.", ""]
            }
            Page::Assignments => [
                "Save & launch starts marked presets,",
                "or the open preset if none are marked.",
            ],
            Page::PaneWidgets if self.cargo_shortcuts_available => [
                "Shortcuts appear in Cargo workspaces.",
                "Save to apply. Defaults inherit.",
            ],
            Page::PaneWidgets => [
                "Set Service and Runner pane badges.",
                "Save to apply. Defaults inherit.",
            ],
            Page::Diagnostics => [
                "Daemon, session and attributed activity.",
                "Theme changes apply to this desktop profile.",
            ],
            Page::Status => [
                "Workspace status appears in navigation.",
                "Agent status updates the selected Agent terminal.",
            ],
            Page::CustomWidgets if self.custom.sharing => {
                self.custom.import_review_scope().map_or_else(
                    || {
                        [
                            "Review imports before applying.",
                            self.sharing_workspace_label.as_str(),
                        ]
                    },
                    |[source, destination]| [source.as_str(), destination.as_str()],
                )
            }
            Page::CustomWidgets if self.custom.showing_details => [
                "See the latest result and actions.",
                "Refresh checks the widget sources.",
            ],
            Page::Templates => ["", ""],
            Page::CustomWidgets if self.custom.advanced => [
                "Edit the widget definition as JSON.",
                "Apply to the draft, then save.",
            ],
            Page::CustomWidgets => match &self.custom.draft {
                Some(_) => ["", ""],
                None => [
                    "Add or edit widgets in this workspace.",
                    "Pin widgets to show in the bottom bar.",
                ],
            },
        }
    }

    pub fn enabled(&self, c: Control) -> bool {
        if self.is_saving() {
            return false;
        }
        if let Some(form) = &self.terminal_launch {
            return form.enabled(c, self.picker_trigger());
        }
        let exit_action = matches!(c, CustomKeepEditing | CustomDiscardDraft);
        if self.widget_exit_confirmation.is_some() || exit_action {
            return self.widget_exit_confirmation.is_some() && exit_action;
        }
        if c == CloseSettings {
            return self.has_header_close();
        }
        if self.is_standalone_output() {
            if c == RerunOutput {
                return self.runner_assignment.is_some();
            }
            if matches!(c, RunnerRecipient | ForwardOutput) {
                return self.output_runner.is_some();
            }
            if c != Cancel {
                return false;
            }
        }
        if c.settings_scope_heading().is_some() {
            return false;
        }
        if c.is_settings_navigation() {
            return (!matches!(c, WorkspacePage | TemplatesPage | SharingPage)
                || self.custom_supported)
                && (!self.local_preferences_only || c == PreferencesPage)
                && c.is_widget_editor_navigation() == self.widget_editor_page().is_some();
        }
        if self.is_preferences_page() {
            return match c {
                PreferenceTheme | PreferenceAgent | PreferenceFont | ApplyPreferenceFont => true,
                PreferenceSidebarPanel(_) => true,
                ChoosePreferenceTheme(_) | ChoosePreferenceAgent(_) => {
                    self.picker_trigger() == c.picker()
                }
                _ => false,
            };
        }
        if self.is_workspace_page() {
            return match c {
                WorkspaceLoadCurrent => self.workspace_draft.conflict,
                WorkspaceName | WorkspaceSplit | WorkspaceSplitWidth => {
                    self.workspace_draft.ready()
                }
                Save => self.workspace_draft.ready() && !self.workspace_draft.conflict,
                Cancel => true,
                _ => false,
            };
        }
        if matches!(self.page, Page::Diagnostics | Page::Status) {
            return self.diagnostic_enabled(c);
        }
        if self.is_custom_page() || self.template_edit.is_some() {
            return self.custom_enabled(c);
        }
        if self.is_templates_page() {
            return self.template_enabled(c);
        }
        if self.is_pane_widgets_page() {
            self.pane_widget_enabled(c)
        } else {
            self.assignment_enabled(c)
        }
    }
}

#[cfg(test)]
mod tests;
