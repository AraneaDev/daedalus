use crate::{
    assignments::Assignment, widget_editor::WidgetEditor, workspace_widgets::WorkspaceWidgets,
};
use crate::{state::AgentPreset, theme::ThemePreference};
use daedalus_proto::workbench::{
    WidgetDensity, WidgetStatusPresentation, WidgetStyle, WidgetSurface,
};
use daedalus_proto::{
    AgentState, PaneId, PaneRole, ProjectSetupBaseline, StatusLevel, WorkspaceId,
};
use std::sync::atomic::{AtomicU64, Ordering};
use winit::keyboard::{Key, ModifiersState, NamedKey};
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
mod layout;
pub(crate) use layout::{
    OUTPUT_CAPTION_FONT, OUTPUT_CODE_FONT, OUTPUT_INSET, OUTPUT_ROW, OUTPUT_VALUE_FONT,
    REPORT_FONT, REPORT_INSET, REPORT_LINE, output_caption_width, wrapped_lines,
};
pub use layout::{PaneWidgetGroupLayout, SettingsLayout};
mod pane_widgets;
pub use pane_widgets::{PaneWidgetGroup, PaneWidgetPreset};
mod preferences;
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
    SetSidebarPanelDefault(crate::sidebar_content::SidebarPanel, bool),
    ClearPublishedStatus(WorkspaceId, Option<String>),
    Workbench {
        operation: crate::bridge::WorkbenchOperation,
        request: Box<daedalus_proto::ClientMessage>,
    },
}

pub(crate) enum OutputRow<'a> {
    Metadata(&'a str, &'a str),
    Heading(&'a str),
    Code(&'a str),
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
    PreferenceSidebarPanel(crate::sidebar_content::SidebarPanel),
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
    pub output_opener: Option<crate::state::OutputOpener>,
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
            let mut rows = vec![Vec::new()];
            if self.custom.action_output {
                self.append_detail_rows(&mut rows);
            }
            let mut actions = vec![Cancel];
            if self.output_runner.is_some() {
                actions.push(RunnerRecipient);
                if self.runner_assignment.is_some() {
                    actions.push(RerunOutput);
                }
                actions.push(ForwardOutput);
            }
            rows.push(actions);
            return rows;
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
            return crate::renderer::text::editable_label(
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

    pub fn is_standalone_output(&self) -> bool {
        self.standalone_output.is_some()
    }

    pub fn open_widget_output(
        &mut self,
        workspace_id: WorkspaceId,
        state: daedalus_proto::workbench::WorkbenchState,
        index: usize,
        result: daedalus_proto::workbench::WidgetResult,
    ) {
        self.begin(Vec::new());
        self.page = Page::CustomWidgets;
        self.widget_workspace = Some(workspace_id);
        self.custom.accept_snapshot(state);
        self.custom.open_details(index);
        self.custom.action_output = true;
        self.custom.preview = Some(result);
        self.standalone_output = Some("Widget output");
        self.focus = Cancel;
    }

    pub(crate) fn is_runner_output(&self) -> bool {
        self.output_runner.is_some()
    }

    pub fn runner_output_source(&self) -> Option<(WorkspaceId, PaneId)> {
        Some((self.widget_workspace?, self.output_runner?))
    }

    pub fn runner_assignment(&self) -> Option<&Assignment> {
        self.runner_assignment.as_ref()
    }

    pub fn select_runner_recipient(
        &mut self,
        workspace: WorkspaceId,
        runner: PaneId,
        agent: PaneId,
    ) {
        if self.open && self.runner_output_source() == Some((workspace, runner)) {
            self.runner_recipient = Some(agent);
            self.set_focus(ForwardOutput);
            self.error = None;
        }
    }

    pub(crate) fn widget_output_level(&self) -> Option<daedalus_proto::StatusLevel> {
        if self.is_standalone_output() && !self.is_runner_output() {
            self.custom.preview.as_ref().map(|result| result.level)
        } else {
            None
        }
    }

    pub fn show_widget_test_result(&mut self, result: daedalus_proto::workbench::WidgetResult) {
        self.custom.preview = Some(result);
        if self.focus == CustomPreview {
            self.first_row = usize::MAX;
        }
    }

    pub fn inline_widget_output(&self) -> Option<&daedalus_proto::workbench::WidgetResult> {
        if self.is_custom_page()
            && self.custom.showing_details
            && self.custom.action_output
            && !self.is_standalone_output()
        {
            self.custom.preview.as_ref()
        } else {
            None
        }
    }

    pub fn open_runner_failure(
        &mut self,
        workspace: WorkspaceId,
        trace: daedalus_proto::FailureTrace,
    ) {
        let runner = trace.pane_id;
        let check = trace
            .runner_assignment
            .as_ref()
            .map(|assignment| assignment.name.as_str())
            .or(trace.command.as_deref())
            .unwrap_or("Runner command");
        let heading = format!("{check} · Exit {}", trace.exit_code);
        let mut details = vec![("Exit status".into(), trace.exit_code.to_string())];
        details.push(("Output".into(), trace.output));
        if let Some(command) = trace.command {
            details.push(("Command".into(), command));
        }
        if let Some(cwd) = trace.cwd {
            details.push((
                "Working directory".into(),
                cwd.to_string_lossy().into_owned(),
            ));
        }
        if let Some(branch) = trace.git_branch {
            details.push(("Branch".into(), branch));
        }
        if let Some(diff) = trace.git_diff_stat {
            details.push(("Git diff".into(), diff));
        }

        self.begin(Vec::new());
        self.page = Page::CustomWidgets;
        self.widget_workspace = Some(workspace);
        self.custom.showing_details = true;
        self.custom.action_output = true;
        self.custom.preview = Some(daedalus_proto::workbench::WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Runner failure".into(),
            level: daedalus_proto::StatusLevel::Error,
            details,
        });
        self.standalone_output = Some("Runner failure");
        self.output_runner = Some(runner);
        self.runner_heading = Some(heading);
        self.runner_assignment = trace.runner_assignment;
        self.focus = Cancel;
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

    fn field(&mut self) -> Option<&mut String> {
        if self.is_saving() {
            return None;
        }
        match self.page {
            Page::TerminalLaunch => self
                .terminal_launch
                .as_mut()
                .and_then(|form| form.field(self.focus)),
            Page::Preferences => {
                (self.focus == PreferenceFont).then_some(&mut self.profile_preferences.font_size)
            }
            Page::Workspace => {
                self.workspace_draft.saved = false;
                match self.focus {
                    WorkspaceName => Some(&mut self.workspace_draft.name),
                    WorkspaceSplitWidth => Some(&mut self.workspace_draft.width),
                    _ => None,
                }
            }
            Page::Assignments => self.assignment_field(),
            Page::PaneWidgets => self.pane_widget_field(),
            Page::CustomWidgets => self.custom_field(),
            Page::Templates if self.template_edit.is_some() => self.custom_field(),
            Page::Templates => None,
            Page::Diagnostics | Page::Status => self.diagnostic_field(self.focus),
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        if self.focus.is_text_editor() {
            self.editor_scroll_line = None;
        }
        let replace = self.select_all;
        let from_end = self.from_end;
        if let Some(field) = self.field() {
            if replace {
                field.clear();
            }
            let caret = field.len().saturating_sub(from_end);
            field.insert_str(caret, text);
            self.from_end = field.len() - caret - text.len();
            self.select_all = false;
            self.error = None;
            if self.is_assignments_page() {
                self.clear_preset_launch_success();
            }
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn scrollbar_revision(&self) -> u64 {
        // Scrolling can replace visible control nodes without replacing the scrollbar.
        self.revision.wrapping_sub(self.scroll_revisions)
    }

    pub fn reconcile_controls(&mut self, previous: &[Control]) {
        let current: Vec<_> = self.control_order().collect();
        if previous != current {
            self.revision = self.revision.wrapping_add(1);
        }
        if !current.contains(&self.focus) {
            self.focus = current
                .iter()
                .copied()
                .find(|&control| self.enabled(control))
                .unwrap_or_default();
            self.from_end = 0;
            self.select_all = false;
        }
    }

    pub fn value(&self, control: Control) -> Option<&str> {
        if let Some(form) = &self.terminal_launch {
            return form.value(control);
        }
        if self.is_preferences_page() {
            return (control == PreferenceFont).then_some(&self.profile_preferences.font_size);
        }
        if self.is_workspace_page() {
            return match control {
                WorkspaceName => Some(&self.workspace_draft.name),
                WorkspaceSplitWidth => Some(&self.workspace_draft.width),
                _ => None,
            };
        }
        if matches!(self.page, Page::Diagnostics | Page::Status) {
            return self.diagnostic_value(control);
        }
        if self.is_custom_page() || self.template_edit.is_some() {
            return self.custom_value(control);
        }
        if self.is_pane_widgets_page() {
            self.pane_widget_value(control)
        } else {
            self.assignment_value(control)
        }
    }

    pub fn selection(&self, control: Control) -> std::ops::Range<usize> {
        let len = self.value(control).map_or(0, str::len);
        if self.focus != control {
            return 0..0;
        }
        if self.select_all {
            return 0..len;
        }
        let cursor = len.saturating_sub(self.from_end);
        cursor..cursor
    }

    pub fn set_focus(&mut self, control: Control) {
        if !self.enabled(control) {
            return;
        }
        self.navigation_focus_visible = true;
        if self.focus != control {
            self.dismiss_picker_outside(control);
            self.focus = control;
            self.from_end = 0;
            self.select_all = control.field_label().is_some();
        }
    }

    pub fn set_value(&mut self, control: Control, value: &str) {
        let multiline = control.is_multiline_field();
        if self.enabled(control)
            && self.value(control).is_some()
            && !value
                .chars()
                .any(|ch| ch.is_control() && !(multiline && matches!(ch, '\r' | '\n' | '\t')))
        {
            self.set_focus(control);
            self.select_all = true;
            self.from_end = 0;
            self.insert_text(value);
        }
    }

    pub fn activate(&mut self, control: Control) -> SettingsAction {
        if !self.enabled(control) {
            return SettingsAction::None;
        }
        let previous = (self.assignments.selected, self.assignments.len());
        let previous_dialog_page = self.page;
        let previous_editor_page = self.widget_editor_page();
        let was_widget_report = self.is_widget_report();
        let was_widget_details = self.is_custom_page() && self.custom.showing_details;
        let action = self.apply_control(control);
        if was_widget_details && (!self.is_custom_page() || !self.custom.showing_details) {
            self.custom.clear_report_refresh();
        }
        if previous_dialog_page == Page::Templates && self.page != Page::Templates {
            self.custom.interrupt_template_import();
        }
        if previous_dialog_page == Page::Status && self.page != Page::Status {
            self.detach_status_feedback();
        }
        if previous_dialog_page != self.page
            || previous_editor_page != self.widget_editor_page()
            || was_widget_report != self.is_widget_report()
        {
            self.first_row = 0;
        }
        if previous != (self.assignments.selected, self.assignments.len()) {
            self.first_row = 0;
        }
        if previous != (self.assignments.selected, self.assignments.len())
            || previous_dialog_page != self.page
            || self.is_custom_page()
            || self.is_templates_page()
            || matches!(
                control,
                AddArgument
                    | DropArgument(_)
                    | ServiceWidget
                    | RunnerWidget
                    | PreviousLaunchFailures
                    | NextLaunchFailures
                    | TogglePresetList
            )
        {
            // Ignore queued platform actions addressed to a previous set of rows.
            self.revision = self.revision.wrapping_add(1);
        }
        action
    }

    fn apply_control(&mut self, c: Control) -> SettingsAction {
        if matches!(c, CustomBack | CustomPreview | CustomSave) && self.guard_definition_exit() {
            return SettingsAction::None;
        }
        let c = match c {
            CustomKeepEditing => {
                if let Some(confirmation) = self.widget_exit_confirmation.take() {
                    let control = confirmation.return_focus;
                    if self.enabled(control) && self.control_order().any(|entry| entry == control) {
                        self.set_focus(control);
                        self.select_all = confirmation.select_all;
                        self.from_end = confirmation.from_end;
                    } else {
                        self.set_focus(CustomBack);
                    }
                }
                return SettingsAction::None;
            }
            CustomDiscardDraft => {
                self.widget_exit_confirmation = None;
                CustomBack
            }
            CustomBack if self.request_widget_exit(CustomBack) => return SettingsAction::None,
            _ => c,
        };
        self.dismiss_picker_outside(c);
        self.focus = c;
        self.from_end = 0;
        self.select_all = false;
        self.error = None;
        self.template_notice = None;
        self.invalid_field = None;
        if self.is_terminal_launch() {
            return self.terminal_launch_control(c);
        }
        if c.is_widget_editor_navigation() {
            return self.select_widget_editor_page(c);
        }
        if self.custom.sharing && c.is_settings_navigation() && c != SharingPage {
            self.custom.sharing = false;
            self.custom.clear_import_review();
        }
        match c {
            WorkspacePage => self.page = Page::Workspace,
            PreferencesPage => self.page = Page::Preferences,
            AssignmentsPage => self.page = Page::Assignments,
            WidgetsPage => self.page = Page::PaneWidgets,
            CustomWidgetsPage => self.page = Page::CustomWidgets,
            SharingPage => {
                self.page = Page::CustomWidgets;
                self.custom.close_details();
                self.custom.sharing = true;
                self.custom.clear_import_review();
                self.focus = CustomPath;
                self.first_row = 0;
            }
            SharingChooseImport | SharingChooseExport if self.sharing_active() => {
                if let Some(workspace) = self.widget_workspace {
                    return if c == SharingChooseImport {
                        SettingsAction::PickSharingImport(workspace)
                    } else {
                        SettingsAction::PickSharingExport(workspace)
                    };
                }
            }
            TemplatesPage => {
                self.page = Page::Templates;
                if self.template_library_should_reload() {
                    return SettingsAction::ReloadTemplateLibrary;
                }
            }
            AgentDispatch => return SettingsAction::OpenAgents,
            DiagnosticsPage => {
                self.page = Page::Diagnostics;
                return SettingsAction::RefreshDiagnostics;
            }
            StatusPage => {
                self.detach_status_feedback();
                self.page = Page::Status;
                self.focus = StatusSource;
            }
            StatusBack => {
                self.page = Page::Diagnostics;
                self.focus = StatusPage;
                return SettingsAction::RefreshDiagnostics;
            }
            CloseSettings | Cancel => return SettingsAction::Cancel,
            RunnerRecipient => {
                return match self.runner_output_source() {
                    Some((workspace, runner)) => {
                        SettingsAction::ChooseRunnerRecipient(workspace, runner)
                    }
                    None => SettingsAction::None,
                };
            }
            RerunOutput => {
                return match self.runner_output_source() {
                    Some((workspace, runner)) => {
                        SettingsAction::RerunRunnerFailure(workspace, runner)
                    }
                    None => SettingsAction::None,
                };
            }
            ForwardOutput => {
                return match (self.widget_workspace, self.output_runner) {
                    (Some(workspace), Some(runner)) => {
                        SettingsAction::ForwardRunnerFailure(workspace, runner)
                    }
                    _ => SettingsAction::None,
                };
            }
            _ => {
                return match self.page {
                    Page::TerminalLaunch => {
                        unreachable!("terminal launch controls are handled by the form")
                    }
                    Page::Preferences => self.preference_control(c),
                    Page::Workspace => match c {
                        WorkspaceSplit => {
                            self.workspace_draft.split = !self.workspace_draft.split;
                            self.workspace_draft.saved = false;
                            SettingsAction::None
                        }
                        WorkspaceLoadCurrent => SettingsAction::ReloadWorkspace,
                        Save => SettingsAction::SaveWorkspace,
                        _ => SettingsAction::None,
                    },
                    Page::Assignments => self.apply_assignment_control(c),
                    Page::PaneWidgets => self.apply_pane_widget_control(c),
                    Page::CustomWidgets => self.apply_custom_control(c),
                    Page::Templates if self.template_edit.is_some() => self.apply_custom_control(c),
                    Page::Templates => self.apply_template_control(c),
                    Page::Diagnostics | Page::Status => self.diagnostic_command(c),
                };
            }
        }
        SettingsAction::None
    }

    pub(crate) fn page_control(&self) -> Control {
        if let Some(page) = self.widget_editor_page() {
            return page;
        }
        match self.page {
            Page::TerminalLaunch => CloseSettings,
            Page::Preferences => PreferencesPage,
            Page::Workspace => WorkspacePage,
            Page::Assignments => AssignmentsPage,
            Page::PaneWidgets => WidgetsPage,
            Page::CustomWidgets if self.custom.sharing => SharingPage,
            Page::CustomWidgets => CustomWidgetsPage,
            Page::Templates => TemplatesPage,
            Page::Diagnostics => DiagnosticsPage,
            Page::Status => StatusPage,
        }
    }

    pub fn page_selected(&self, control: Control) -> bool {
        (!self.is_terminal_launch() && self.page_control() == control)
            || matches!(control, SelectAssignment(index) if self.assignments.selected == index)
            || matches!(control, SelectWidget(index) if self.custom.selected_index() == Some(index))
            || matches!(control, SelectTemplate(index) if self.template_selected(index))
            || self.appearance_choice_selected(control)
    }

    pub fn click(&mut self, x: f32, y: f32, w: f32, h: f32, dpi: f32) -> SettingsAction {
        self.click_with_widget_pending(x, y, w, h, dpi, false)
    }

    pub fn click_with_widget_pending(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        dpi: f32,
        widget_pending: bool,
    ) -> SettingsAction {
        let layout = self.layout(self.modal_rect(w, h, dpi), dpi);
        self.first_row = layout.first_row;
        layout
            .controls
            .iter()
            .chain(&layout.field_captions)
            .find(|(_, r)| r.contains(x, y))
            .map(|(control, _)| *control)
            .or_else(|| self.picker_trigger())
            .filter(|control| !(widget_pending && matches!(control, CustomViewAction(_))))
            .map_or(SettingsAction::None, |control| {
                self.navigation_focus_visible = false;
                self.activate(control)
            })
    }

    pub fn key(&mut self, key: &Key, mods: ModifiersState) -> SettingsAction {
        if self.is_saving() {
            return SettingsAction::None;
        }
        let appearance_group = self.focus.widget_appearance_group();
        match key {
            Key::Named(NamedKey::Escape) => {
                if self.widget_exit_confirmation.is_some() {
                    return self.activate(CustomKeepEditing);
                }
                if let Some(trigger) = self.picker_trigger() {
                    return self.activate(trigger);
                }
                if self.guard_definition_exit() || self.request_widget_exit(self.focus) {
                    return SettingsAction::None;
                }
                if self.template_edit.is_some() {
                    return self.activate(CustomBack);
                }
                return SettingsAction::Cancel;
            }
            Key::Named(NamedKey::Enter) if self.focus.is_multiline_field() => {
                self.insert_text("\n");
            }
            Key::Named(NamedKey::Enter)
                if self.is_workspace_page()
                    && matches!(self.focus, WorkspaceName | WorkspaceSplitWidth) =>
            {
                return self.activate(Save);
            }
            Key::Named(NamedKey::Enter)
                if self.is_preferences_page() && self.focus == PreferenceFont =>
            {
                return self.activate(ApplyPreferenceFont);
            }
            Key::Named(NamedKey::Enter) => {
                self.navigation_focus_visible = true;
                return self.activate(self.focus);
            }
            Key::Named(
                direction @ (NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::ArrowUp
                | NamedKey::ArrowDown),
            ) if mods.is_empty() && appearance_group.is_some() => {
                let choices: Vec<_> = self
                    .control_order()
                    .filter(|control| {
                        control.widget_appearance_group() == appearance_group
                            && self.enabled(*control)
                    })
                    .collect();
                if let Some(index) = choices.iter().position(|&control| control == self.focus) {
                    let step = if matches!(direction, NamedKey::ArrowRight | NamedKey::ArrowDown) {
                        1
                    } else {
                        choices.len() - 1
                    };
                    return self.activate(choices[(index + step) % choices.len()]);
                }
            }
            Key::Named(direction @ (NamedKey::ArrowDown | NamedKey::ArrowUp))
                if self.picker_trigger().is_some() =>
            {
                self.focus_picker_option(*direction == NamedKey::ArrowDown);
            }
            Key::Named(
                direction @ (NamedKey::ArrowDown
                | NamedKey::ArrowUp
                | NamedKey::Home
                | NamedKey::End),
            ) if self.focus.is_multiline_field() && !mods.control_key() && !mods.super_key() => {
                self.move_multiline_caret(*direction);
            }
            Key::Named(NamedKey::Tab) => {
                self.navigation_focus_visible = true;
                let enabled: Vec<_> = self
                    .control_order()
                    .filter(|&c| {
                        self.enabled(c)
                            && match c.widget_appearance_group() {
                                Some(group) if appearance_group == Some(group) => c == self.focus,
                                Some(_) => self.appearance_choice_selected(c),
                                None => true,
                            }
                    })
                    .collect();
                let i = enabled.iter().position(|&c| c == self.focus).unwrap_or(0);
                self.focus = enabled[(i + if mods.shift_key() {
                    enabled.len() - 1
                } else {
                    1
                }) % enabled.len()];
                self.dismiss_picker_outside(self.focus);
                self.select_all = self.focus.field_label().is_some();
                self.from_end = 0;
            }
            Key::Named(direction @ (NamedKey::PageUp | NamedKey::PageDown))
                if self.focus.is_text_editor() =>
            {
                self.move_multiline_caret(*direction);
            }
            Key::Named(direction @ (NamedKey::ArrowLeft | NamedKey::ArrowRight))
                if self.is_pane_widgets_page()
                    && matches!(self.focus, RunnerDuration | RunnerWarnings)
                    && self.picker_trigger().is_none()
                    && mods.is_empty() =>
            {
                self.step_runner_detail(*direction == NamedKey::ArrowRight);
            }
            Key::Named(
                key @ (NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::Home
                | NamedKey::End
                | NamedKey::Delete
                | NamedKey::Backspace),
            ) => {
                let from_end = self.from_end;
                let all = self.select_all;
                let multiline = self.focus.is_multiline_field();
                if self.focus.is_text_editor() {
                    self.editor_scroll_line = None;
                }
                if let Some(field) = self.field() {
                    let caret = field.len() - from_end;
                    let prev = if multiline && field[..caret].ends_with("\r\n") {
                        caret - 2
                    } else {
                        field[..caret]
                            .char_indices()
                            .next_back()
                            .map_or(0, |(i, _)| i)
                    };
                    let next = if multiline && field[caret..].starts_with("\r\n") {
                        caret + 2
                    } else {
                        caret + field[caret..].chars().next().map_or(0, char::len_utf8)
                    };
                    let new_caret = match key {
                        NamedKey::ArrowLeft if all => 0,
                        NamedKey::ArrowRight if all => field.len(),
                        NamedKey::ArrowLeft => prev,
                        NamedKey::ArrowRight => next,
                        NamedKey::Home => 0,
                        NamedKey::End => field.len(),
                        _ if all => {
                            field.clear();
                            0
                        }
                        NamedKey::Backspace => {
                            field.replace_range(prev..caret, "");
                            prev
                        }
                        _ => {
                            field.replace_range(caret..next, "");
                            caret
                        }
                    };
                    self.from_end = field.len() - new_caret;
                    if matches!(key, NamedKey::Delete | NamedKey::Backspace)
                        && self.is_assignments_page()
                    {
                        self.clear_preset_launch_success();
                    }
                }
                self.select_all = false;
            }
            Key::Named(NamedKey::Space) if self.focus.field_label().is_none() => {
                return self.activate(self.focus);
            }
            Key::Named(NamedKey::Space) => self.insert_text(" "),
            Key::Character(s) if mods.control_key() || mods.super_key() => {
                match s.to_ascii_lowercase().as_str() {
                    "a" => self.select_all = true,
                    "s" => {
                        let save = match self.page {
                            Page::Preferences => ApplyPreferenceFont,
                            Page::CustomWidgets | Page::Templates if self.custom.advanced => {
                                CustomApplyDefinition
                            }
                            Page::CustomWidgets | Page::Templates
                                if self.widget_editor_page().is_some() =>
                            {
                                CustomSave
                            }
                            Page::CustomWidgets => return SettingsAction::None,
                            _ => Save,
                        };
                        return self.activate(save);
                    }
                    _ => {}
                }
            }
            Key::Character(s) if !mods.alt_key() => self.insert_text(s),
            _ => {}
        }
        SettingsAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::PaneRole;

    #[test]
    fn compact_preferences_scroll_from_the_close_button() {
        let mut dialog = SettingsDialog::default();
        dialog.begin_local_preferences();
        dialog.set_focus(CloseSettings);
        assert_eq!(dialog.focus, CloseSettings);
        let (width, height, dpi) = (400., 330., 1.);
        let modal = dialog.modal_rect(width, height, dpi);
        let top = dialog.layout(modal, dpi);
        let initial_thumb = top
            .scrollbar
            .expect("Preferences scroll in a short window")
            .1;

        assert!(dialog.scroll_output_key(&Key::Named(NamedKey::PageDown), width, height, dpi));
        let page = dialog.layout(modal, dpi);
        assert!(page.scrollbar.unwrap().1.y > initial_thumb.y);
        assert!(dialog.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
        let end = dialog.layout(modal, dpi);
        assert_eq!(end.first_row, end.max_first_row);
        assert!(dialog.scroll_output_key(&Key::Named(NamedKey::PageUp), width, height, dpi));
        assert!(dialog.layout(modal, dpi).first_row < end.first_row);
        assert!(dialog.scroll_output_key(&Key::Named(NamedKey::Home), width, height, dpi));
        assert_eq!(dialog.layout(modal, dpi).scrollbar, top.scrollbar);
        assert_eq!(dialog.focus, CloseSettings);

        dialog.set_focus(PreferenceFont);
        assert!(!dialog.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
    }

    #[test]
    fn widget_editor_reserves_footer_space_only_for_feedback() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(WorkspaceId::new());
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        dialog.activate(CustomNew);
        let modal = dialog.modal_rect(320., 640., 1.);
        let idle = dialog.layout(modal, 1.);
        assert_eq!(idle.hint.height, 0.);
        assert!((modal.bottom() - idle.hint.y - 50. * idle.unit).abs() < 0.001);
        let action = |layout: &SettingsLayout, control| {
            layout
                .controls
                .iter()
                .find(|(kind, _)| *kind == control)
                .unwrap()
                .1
        };
        assert!(action(&idle, CustomPreview).y > idle.hint.y);

        dialog.error = Some("Preview failed.".into());
        let feedback = dialog.layout(modal, 1.);
        assert_eq!(feedback.unit, idle.unit);
        assert!(idle.hint.y - feedback.hint.y >= 30. * feedback.unit);
        assert!(feedback.hint.height > 0.);
        assert!(feedback.hint.bottom() <= action(&feedback, CustomPreview).y);
        for control in [CustomBack, CustomPreview, CustomSave] {
            assert_eq!(action(&feedback, control), action(&idle, control));
        }
        dialog.error = None;
        assert_eq!(dialog.layout(modal, 1.).hint, idle.hint);
    }

    #[test]
    fn widget_editor_uses_its_own_section_rail_and_keeps_draft_when_switching() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(WorkspaceId::new());
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        let nav = |dialog: &SettingsDialog| {
            dialog
                .control_order()
                .filter(|control| control.is_settings_navigation())
                .collect::<Vec<_>>()
        };
        let parents = nav(&dialog);
        dialog.activate(CustomNew);
        dialog.set_value(CustomName, "Build");
        let pages = nav(&dialog);
        assert_eq!(
            pages
                .iter()
                .map(|&page| dialog.label(page))
                .collect::<Vec<_>>(),
            ["Definition", "Appearance", "Elements", "Advanced"]
        );
        assert_eq!(dialog.dialog_title(), "New widget");
        assert!(dialog.page_selected(pages[0]));
        for width in [320., 420., 1050.] {
            let layout = dialog.layout(dialog.modal_rect(width, 800., 1.), 1.);
            let bounds = |control| {
                layout
                    .controls
                    .iter()
                    .find(|(kind, _)| *kind == control)
                    .unwrap()
                    .1
            };
            assert_eq!(layout.section.height, 22. * layout.unit);
            if width < 500. {
                assert!((layout.section.x - layout.modal.x - 13. * layout.unit).abs() < 0.001);
                assert!(bounds(CustomTemplate).bottom() < bounds(LoadWidgetTemplate).y);
                assert!(bounds(LoadWidgetTemplate).bottom() < bounds(CustomPin).y);
            }
            for control in [
                CustomEditorDefinition,
                CustomAdvanced,
                CustomBack,
                CustomPreview,
                CustomSave,
            ] {
                assert_eq!(
                    bounds(control).height,
                    crate::layout::BUTTON_HEIGHT * layout.unit
                );
            }
            assert_eq!(
                bounds(CustomExecutable).height,
                crate::layout::FIELD_HEIGHT * layout.unit
            );
            assert!(
                !layout
                    .controls
                    .iter()
                    .any(|(control, _)| *control == CustomPublish)
            );
            let (left, right) = (bounds(CustomInterval), bounds(CustomOutput));
            if width < 500. {
                assert_eq!(left.x, right.x);
                assert!(left.bottom() <= right.y);
            } else {
                assert_eq!(left.y, right.y);
                assert!(left.right() <= right.x);
            }
        }
        for (index, &page) in pages.iter().enumerate() {
            dialog.activate(page);
            assert!(dialog.page_selected(page));
            assert_eq!(dialog.value(CustomName), Some("Build"));
            for (w, h) in [(1050., 800.), (320., 460.)] {
                let layout = dialog.layout(dialog.modal_rect(w, h, 1.), 1.);
                assert_eq!(layout.title.height, crate::layout::MODAL_HEADER_HEIGHT);
                if w > 1000. {
                    let rail = layout.rail.unwrap();
                    assert_eq!(rail.width, 186.);
                    assert_eq!(rail.y - layout.modal.y, 51.);
                }
                assert_eq!(
                    layout
                        .controls
                        .iter()
                        .filter(|(control, rect)| {
                            control.is_settings_navigation()
                                && (rect.right() <= layout.section.x
                                    || rect.bottom() <= layout.section.y)
                        })
                        .count(),
                    pages.len(),
                    "section {index} at {w}px"
                );
            }
        }
        dialog.activate(CustomOpenDefinition);
        dialog.set_value(CustomDefinition, "{ invalid");
        dialog.activate(pages[1]);
        assert!(dialog.page_selected(pages[3]));
        assert_eq!(dialog.focus, CustomDefinition);
        assert_eq!(dialog.value(CustomDefinition), Some("{ invalid"));
        assert!(dialog.error.is_some());
        dialog.activate(CustomDiscardDefinition);
        assert!(dialog.page_selected(pages[3]));
        dialog.activate(CustomOpenDefinition);
        dialog.activate(CustomApplyDefinition);
        assert!(dialog.page_selected(pages[3]));
        dialog.activate(CustomBack);
        assert_eq!(dialog.focus, CustomKeepEditing);
        dialog.activate(CustomDiscardDraft);
        assert_eq!(dialog.dialog_title(), "Workspace settings");
        assert_eq!(nav(&dialog), parents);
    }

    #[test]
    fn widget_and_template_exit_confirm_only_when_the_draft_changes() {
        use daedalus_proto::workbench::{
            WidgetInstance, WidgetLibrary, WidgetTemplate, WorkbenchState, WorkspaceDocument,
        };

        for entry in [
            CustomNew,
            CustomEdit,
            NewLibraryTemplate,
            EditLibraryTemplate,
        ] {
            let mut dialog = SettingsDialog::default();
            dialog.begin(Vec::new());
            dialog.custom_supported = true;
            dialog.widget_workspace = Some(WorkspaceId::new());
            let mut document = WorkspaceDocument::new("Project".into());
            document.widgets.push(WidgetInstance {
                id: "original".into(),
                name: "Original widget".into(),
                pinned: true,
                template: None,
                definition: Some(Default::default()),
            });
            dialog.custom.accept_snapshot(WorkbenchState {
                revision: 1,
                document,
                repo_baseline: None,
            });
            dialog.receive_template_library(WidgetLibrary {
                revision: 1,
                templates: vec![WidgetTemplate {
                    id: "test".into(),
                    name: "Original template".into(),
                    definition: Default::default(),
                }],
            });
            let parent = if matches!(entry, CustomNew | CustomEdit) {
                CustomWidgetsPage
            } else {
                TemplatesPage
            };
            dialog.activate(parent);
            if entry == EditLibraryTemplate {
                dialog.activate(SelectTemplate(0));
            }
            dialog.activate(entry);
            assert!(dialog.widget_editor_page().is_some(), "{entry:?}");
            dialog.activate(CustomAppearance);
            dialog.activate(CustomElements);
            dialog.activate(CustomAdvanced);
            dialog.activate(CustomEditorDefinition);
            dialog.activate(CustomBack);
            assert!(dialog.widget_editor_page().is_none(), "{entry:?}");

            dialog.activate(entry);
            dialog.set_value(CustomName, "Unsaved draft");
            dialog.activate(CustomBack);
            assert_eq!(
                dialog.widget_exit_prompt(),
                Some("Discard unsaved changes?")
            );
            assert_eq!(dialog.focus, CustomKeepEditing);
            assert_eq!(dialog.value(CustomName), Some("Unsaved draft"));
            assert!(!dialog.enabled(CustomName));
            assert!(!dialog.enabled(CustomSave));
            let (width, height) = (320., 460.);
            let layout = dialog.layout(dialog.modal_rect(width, height, 1.), 1.);
            assert_eq!(
                layout
                    .controls
                    .iter()
                    .filter(|(control, _)| dialog.enabled(*control))
                    .map(|(control, _)| *control)
                    .collect::<Vec<_>>(),
                [CustomKeepEditing, CustomDiscardDraft]
            );

            dialog.activate(CustomKeepEditing);
            assert_eq!(dialog.focus, CustomBack);
            dialog.set_focus(CustomName);
            dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
            dialog.key(&Key::Named(NamedKey::ArrowRight), ModifiersState::empty());
            let selection = dialog.selection(CustomName);
            assert_eq!(selection, 1..1);
            let escape = Key::Named(NamedKey::Escape);
            dialog.key(&escape, ModifiersState::empty());
            assert_eq!(dialog.focus, CustomKeepEditing);
            dialog.key(&escape, ModifiersState::empty());
            assert_eq!(dialog.focus, CustomName);
            assert_eq!(dialog.selection(CustomName), selection);
            assert_eq!(dialog.value(CustomName), Some("Unsaved draft"));

            dialog.activate(CustomAdvanced);
            dialog.set_value(CustomAdvancedField(AdvancedField::Sources), "[invalid");
            dialog.key(&escape, ModifiersState::empty());
            dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
            assert_eq!(dialog.focus, CustomDiscardDraft);
            dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
            assert!(dialog.widget_editor_page().is_none(), "{entry:?}");
            assert!(dialog.page_selected(parent));
        }
    }

    #[test]
    fn widget_exit_protects_output_choice_without_an_executable() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.widget_workspace = Some(WorkspaceId::new());
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        dialog.activate(CustomNew);
        dialog.activate(CustomOutput);
        dialog.activate(ChooseWidgetOutput(WidgetOutputChoice::Json));
        dialog.activate(CustomBack);
        assert_eq!(dialog.focus, CustomKeepEditing);
    }

    #[test]
    fn advanced_widget_definition_edits_multiple_lines_and_returns_to_invalid_json() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(WorkspaceId::new());
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        dialog.activate(CustomNew);
        dialog.set_value(CustomName, "JSON health");
        dialog.activate(CustomAdvanced);
        assert!(
            !dialog
                .control_order()
                .any(|control| control == CustomDefinition),
            "Advanced should open the structured fields before the full JSON editor"
        );
        let actions = CustomAdvancedField(AdvancedField::Actions);
        let modal = dialog.modal_rect(900., 720., 1.);
        let structured = dialog.layout(modal, 1.);
        let action_rect = structured
            .controls
            .iter()
            .find(|(kind, _)| *kind == actions)
            .unwrap()
            .1;
        assert_eq!(action_rect.bottom(), structured.hint.y);
        dialog.set_focus(actions);
        let focused = dialog.layout(modal, 1.);
        assert!(focused.first_row > 0);
        dialog.scroll_at(20, 900., 720., 1.);
        assert_eq!(dialog.layout(modal, 1.).first_row, 0);
        assert_eq!(dialog.focus, CustomAdvanced);
        dialog.activate(CustomOpenDefinition);
        assert!(dialog.value(CustomDefinition).unwrap().starts_with("{\n"));
        let compact = dialog.layout(dialog.modal_rect(320., 640., 1.), 1.);
        let bounds = |control| {
            compact
                .controls
                .iter()
                .find(|(kind, _)| *kind == control)
                .unwrap()
                .1
        };
        let apply = bounds(CustomApplyDefinition);
        let save = bounds(CustomSave);
        assert_eq!(apply.height, crate::layout::BUTTON_HEIGHT);
        assert_eq!(apply.y, bounds(CustomDiscardDefinition).y);
        assert_eq!(save.y, bounds(CustomPreview).y);
        assert!(bounds(CustomDefinition).bottom() <= apply.y);
        assert!(apply.bottom() < save.y);
        let layout = dialog.layout(dialog.modal_rect(940., 710., 1.), 1.);
        let panel = layout
            .controls
            .iter()
            .find(|(control, _)| *control == CustomDefinition)
            .unwrap()
            .1;
        assert!(panel.height >= 240.);
        assert!(panel.bottom() < layout.hint.y);
        dialog.activate(CustomAppearance);
        assert!(
            dialog.page_selected(CustomAppearance),
            "unchanged JSON should allow switching"
        );
        dialog.activate(CustomAdvanced);
        dialog.activate(CustomOpenDefinition);
        assert!(matches!(
            dialog.activate(CustomPreview),
            SettingsAction::Workbench { request, .. }
                if matches!(*request, daedalus_proto::ClientMessage::PreviewWidget { .. })
        ));
        assert!(dialog.page_selected(CustomAdvanced));
        dialog.activate(CustomOpenDefinition);

        dialog.set_value(
            CustomDefinition,
            "{\r\n  \"display\": {\n    \"icon\": \"二\"\n  }\n}",
        );
        let raw = dialog.value(CustomDefinition).unwrap().to_owned();
        assert!(raw.contains("\r\n"));
        let key = |dialog: &mut SettingsDialog, key, mods| dialog.key(&Key::Named(key), mods);
        key(&mut dialog, NamedKey::Home, ModifiersState::CONTROL);
        key(&mut dialog, NamedKey::ArrowDown, ModifiersState::empty());
        assert_eq!(dialog.selection(CustomDefinition), 3..3);
        key(&mut dialog, NamedKey::End, ModifiersState::empty());
        key(&mut dialog, NamedKey::Enter, ModifiersState::empty());
        assert!(
            dialog
                .value(CustomDefinition)
                .unwrap()
                .contains("{\n\n    \"icon\"")
        );
        let lines = (1..=28)
            .map(|row| format!("line {row}"))
            .collect::<Vec<_>>()
            .join("\n");
        dialog.set_value(CustomDefinition, &lines);
        key(&mut dialog, NamedKey::Home, ModifiersState::CONTROL);
        let before_scroll = dialog.selection(CustomDefinition);
        dialog.scroll_at(-4, 940., 710., 1.);
        assert_eq!(dialog.selection(CustomDefinition), before_scroll);
        assert!(
            dialog.multiline_display_lines(CustomDefinition, 60, panel.height)[0]
                .contains("line 5")
        );
        key(&mut dialog, NamedKey::ArrowDown, ModifiersState::empty());
        assert!(
            dialog.multiline_display_lines(CustomDefinition, 60, panel.height)[0]
                .contains("line 1")
        );
        dialog.set_value(CustomDefinition, "{\n  invalid");
        let before = dialog.value(CustomDefinition).unwrap().to_owned();
        assert!(matches!(
            key(&mut dialog, NamedKey::Escape, ModifiersState::empty()),
            SettingsAction::None
        ));
        for control in [CustomBack, CustomPreview, CustomSave] {
            assert!(matches!(dialog.activate(control), SettingsAction::None));
            assert!(dialog.page_selected(CustomAdvanced));
            assert_eq!(dialog.focus, CustomDefinition);
            assert_eq!(dialog.value(CustomDefinition), Some(before.as_str()));
        }

        dialog.activate(CustomApplyDefinition);
        assert_eq!(dialog.focus, CustomDefinition);
        assert_eq!(dialog.invalid_field, Some(CustomDefinition));
        assert_eq!(dialog.value(CustomDefinition), Some(before.as_str()));
        dialog.set_value(CustomDefinition, &raw);
        dialog.activate(CustomApplyDefinition);
        assert!(dialog.page_selected(CustomAdvanced));
        assert_eq!(dialog.value(CustomIcon), Some("二"));
        dialog.activate(CustomOpenDefinition);
        dialog.set_value(
            CustomDefinition,
            r#"{"display":{"appearance":{"accent":"not-a-color"}}}"#,
        );
        dialog.activate(CustomApplyDefinition);
        assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
        assert!(dialog.page_selected(CustomAppearance));
        assert_eq!(dialog.focus, CustomAccent);
        assert!(
            dialog
                .control_order()
                .any(|control| control == CustomAccent)
        );
    }

    #[test]
    fn short_launch_preset_pickers_keep_options_open_when_scrolled() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.activate(Claude);
        let (width, height, dpi) = (320., 435., 1.);
        let modal = dialog.modal_rect(width, height, dpi);
        for trigger in [Role, ExecutablePreset] {
            dialog.set_focus(trigger);
            let layout = dialog.layout(modal, dpi);
            let (_, rect) = layout
                .controls
                .iter()
                .find(|(control, _)| *control == trigger)
                .unwrap();
            dialog.click(
                rect.x + rect.width * 0.5,
                rect.y + rect.height * 0.5,
                width,
                height,
                dpi,
            );
            assert_eq!(dialog.picker_expanded(trigger), Some(true));
            dialog.scroll_at(-1, width, height, dpi);
            let layout = dialog.layout(modal, dpi);
            let (_, option) = layout
                .controls
                .iter()
                .find(|(control, _)| *control != trigger && control.picker() == Some(trigger))
                .unwrap_or_else(|| panic!("scroll closed {trigger:?}"));
            dialog.click(
                option.x + option.width * 0.5,
                option.y + option.height * 0.5,
                width,
                height,
                dpi,
            );
            assert_eq!(dialog.picker_expanded(trigger), Some(false));
        }
    }

    #[test]
    fn settings_keeps_navigation_and_header_positions_across_pages() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        let nav = |layout: &SettingsLayout| {
            layout
                .controls
                .iter()
                .copied()
                .filter(|(control, _)| control.is_settings_navigation())
                .collect::<Vec<_>>()
        };
        for (w, h, dpi) in [
            (320., 460., 1.),
            (470., 600., 1.),
            (584., 640., 1.),
            (743., 640., 1.),
            (744., 640., 1.),
            (1050., 780., 1.),
            (1280., 920., 2.),
        ] {
            dialog.activate(AssignmentsPage);
            let original = dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
            let (_, close) = original
                .controls
                .iter()
                .find(|(control, _)| *control == CloseSettings)
                .copied()
                .unwrap();
            let unit = original.unit;
            if let Some(rail) = original.rail {
                let scoped = |scope| {
                    original
                        .controls
                        .iter()
                        .find(|(control, _)| *control == scope)
                        .unwrap()
                        .1
                };
                let workspace = scoped(WorkspaceScopeHeading);
                let client = scoped(ClientScopeHeading);
                assert!(workspace.y < client.y);
                assert!(workspace.bottom() <= scoped(WorkspacePage).y);
                assert!(scoped(StatusPage).bottom() <= client.y);
                assert!(client.bottom() <= scoped(PreferencesPage).y);
                assert!((rail.x - original.modal.x - 13. * unit).abs() < 0.001);
                assert!((rail.y - original.title.bottom() - 13. * unit).abs() < 0.001);
                assert!((workspace.x - rail.x - 9. * unit).abs() < 0.001);
                assert!((workspace.y - rail.y - 9. * unit).abs() < 0.001);
            }
            for tab in [WidgetsPage, CustomWidgetsPage] {
                let (_, bounds) = nav(&original)
                    .into_iter()
                    .find(|(control, _)| *control == tab)
                    .unwrap();
                dialog.click(
                    bounds.x + bounds.width / 2.,
                    bounds.y + bounds.height / 2.,
                    w,
                    h,
                    dpi,
                );
                let layout = dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
                assert!(dialog.page_selected(tab));
                assert_eq!(dialog.heading(), dialog.label(tab));
                assert_eq!(layout.modal, original.modal);
                assert_eq!(layout.section, original.section);
                assert_eq!(nav(&layout), nav(&original));
                for (control, rect) in &layout.controls {
                    let valid = if *control == CloseSettings {
                        *rect == close
                            && rect.y >= layout.title.y
                            && rect.bottom() <= layout.title.bottom()
                            && (rect.height - crate::layout::BUTTON_HEIGHT * dpi).abs() < 0.001
                            && (rect.width - rect.height).abs() < 0.001
                            && (layout.modal.right() - rect.right() - 13. * dpi).abs() <= 1.
                    } else if control.is_settings_navigation()
                        || control.settings_scope_heading().is_some()
                    {
                        rect.right() <= layout.section.x || rect.bottom() <= layout.section.y
                    } else {
                        rect.y >= layout.guidance.bottom()
                    };
                    assert!(
                        valid,
                        "{control:?} on {tab:?} at {w} × {h}, dpi {dpi}: {rect:?}, title {:?}, guidance {:?}, previous close {close:?}",
                        layout.title, layout.guidance
                    );
                }
            }
            assert!(matches!(
                dialog.click(
                    close.x + close.width / 2.,
                    close.y + close.height / 2.,
                    w,
                    h,
                    dpi
                ),
                SettingsAction::Cancel
            ));
        }
    }

    #[test]
    fn settings_keeps_standard_control_sizes_in_a_tall_compact_window() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.activate(WorkspacePage);
        let modal = dialog.modal_rect(320., 640., 1.);
        let layout = dialog.layout(modal, 1.);
        let size = |control| {
            layout
                .controls
                .iter()
                .find(|(candidate, _)| *candidate == control)
                .unwrap()
                .1
                .height
        };
        assert_eq!(layout.unit, 1.);
        assert_eq!(size(WorkspacePage), crate::layout::BUTTON_HEIGHT);
        assert_eq!(size(CloseSettings), crate::layout::BUTTON_HEIGHT);
        assert_eq!(size(WorkspaceName), crate::layout::FIELD_HEIGHT);
    }

    #[test]
    fn pane_widget_actions_have_room_for_full_labels_on_a_wide_view() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.set_automatic_widgets(true, true);
        dialog.activate(WidgetsPage);
        let layout = dialog.layout(dialog.modal_rect(1000., 720., 1.), 1.);
        for control in [ServiceWidget, RunnerWidget] {
            let (_, bounds) = layout.controls.iter().find(|(c, _)| *c == control).unwrap();
            assert!(dialog.label(control).starts_with("Remove "));
            assert!(bounds.width >= 170. * layout.unit);
        }
    }

    #[test]
    fn standalone_output_scrolls_through_a_compact_viewport() {
        let (width, height, dpi) = (375., 320., 1.);
        let mut dialog = SettingsDialog::default();
        dialog.open_runner_failure(
            WorkspaceId::new(),
            daedalus_proto::FailureTrace {
                pane_id: PaneId::new(),
                command: None,
                exit_code: 9,
                cwd: None,
                output: (1..=35)
                    .map(|row| format!("Output line {row}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                captured_at_ms: 0,
                git_branch: None,
                git_diff_stat: None,
                runner_assignment: None,
            },
        );
        let modal = dialog.modal_rect(width, height, dpi);
        let start = dialog.layout(modal, dpi);
        assert!(start.scrollbar.is_some());
        assert!(start.guidance.height > 0.);
        let last_line = CustomDetail(36);
        let last_line_visible = |layout: &SettingsLayout| {
            layout
                .controls
                .iter()
                .any(|(control, _)| *control == last_line)
        };
        assert!(!last_line_visible(&start));
        let footer = |layout: &SettingsLayout| {
            layout
                .controls
                .iter()
                .find(|(control, _)| *control == ForwardOutput)
                .unwrap()
                .1
        };
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, RunnerRecipient);
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, ForwardOutput);
        let press = |dialog: &mut SettingsDialog, key| {
            assert!(dialog.scroll_output_key(&Key::Named(key), width, height, dpi));
        };
        press(&mut dialog, NamedKey::PageDown);
        assert!(dialog.first_row > 1);
        press(&mut dialog, NamedKey::End);
        let end = dialog.layout(modal, dpi);
        assert!(last_line_visible(&end));
        assert_eq!(footer(&start), footer(&end));
        assert_eq!(dialog.focus, ForwardOutput);
        press(&mut dialog, NamedKey::PageUp);
        assert!(!last_line_visible(&dialog.layout(modal, dpi)));
        press(&mut dialog, NamedKey::Home);
        press(&mut dialog, NamedKey::ArrowDown);
        assert_eq!(dialog.first_row, 1);
        dialog.scroll_at(1, width, height, dpi);
        assert_eq!(dialog.first_row, 0);
        let close = start
            .controls
            .iter()
            .find(|(control, _)| *control == Cancel)
            .unwrap()
            .1;
        let size = crate::layout::BUTTON_HEIGHT * start.unit;
        assert_eq!((close.width, close.height), (size, size));
        assert_eq!(footer(&start).height, size);
        let forward = footer(&start);
        assert!(matches!(
            dialog.click(forward.x + 1., forward.y + 1., width, height, dpi),
            SettingsAction::ForwardRunnerFailure(_, _)
        ));
    }

    #[test]
    fn compact_widget_report_scrolls_to_the_first_and_last_reading() {
        use daedalus_proto::workbench::{
            WidgetInstance, WidgetResult, WorkbenchState, WorkspaceDocument,
        };
        let (width, height, dpi) = (600., 480., 1.5);
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.open_custom_page();
        let mut document = WorkspaceDocument::new("Build".into());
        document.widgets.push(WidgetInstance {
            id: "checks".into(),
            name: "Checks".into(),
            pinned: true,
            template: None,
            definition: Some(Default::default()),
        });
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
        dialog.widget_workspace = Some(WorkspaceId::new());
        assert!(dialog.open_widget_report(0));
        dialog.custom.preview = Some(WidgetResult {
            label: "Ready".into(),
            level: StatusLevel::Ok,
            details: (1..=15)
                .map(|row| (format!("Reading {row}"), "Value".into()))
                .collect(),
            observed_keys: Default::default(),
            element_values: Default::default(),
        });
        let modal = dialog.modal_rect(width, height, dpi);
        let visible = |dialog: &SettingsDialog, control| {
            dialog
                .layout(modal, dpi)
                .controls
                .iter()
                .any(|(candidate, _)| *candidate == control)
        };
        let key = |dialog: &mut SettingsDialog, key| {
            assert!(dialog.scroll_output_key(&Key::Named(key), width, height, dpi));
        };
        assert!(visible(&dialog, CustomDetail(0)));
        assert!(visible(&dialog, CustomRefresh));
        assert!(
            dialog
                .control_order()
                .any(|control| control == CustomDetail(14))
        );
        assert!(!visible(&dialog, CustomDetail(14)));
        key(&mut dialog, NamedKey::PageDown);
        assert!(dialog.layout(modal, dpi).first_row > 0);
        key(&mut dialog, NamedKey::End);
        assert!(visible(&dialog, CustomDetail(14)));
        assert!(visible(&dialog, CustomRefresh));
        assert_eq!(dialog.focus, CloseSettings);
        key(&mut dialog, NamedKey::Home);
        assert!(visible(&dialog, CustomDetail(0)));
        assert!(!visible(&dialog, CustomDetail(14)));
        assert_eq!(dialog.focus, CloseSettings);

        dialog.scroll_at(-8, width, height, dpi);
        assert!(visible(&dialog, CustomDetail(8)));
        assert_eq!(dialog.focus, CloseSettings);

        let output = dialog.custom.preview.clone().unwrap();
        dialog.show_inline_widget_output(output);
        key(&mut dialog, NamedKey::End);
        assert!(visible(&dialog, CustomDetail(14)));
        key(&mut dialog, NamedKey::Home);
        assert_eq!(dialog.layout(modal, dpi).first_row, 0);
        assert!(!visible(&dialog, CustomDetail(14)));
        key(&mut dialog, NamedKey::ArrowDown);
        assert!(visible(&dialog, CustomDetail(0)));
    }

    #[test]
    fn compact_pane_widget_groups_stack_controls_and_keep_save_visible() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(WidgetsPage);
        let modal = dialog.modal_rect(440., 620., 1.);
        let initial = dialog.layout(modal, 1.);
        let rect = |layout: &SettingsLayout, control| {
            layout
                .controls
                .iter()
                .find(|(c, _)| *c == control)
                .unwrap()
                .1
        };
        let service_heading = initial
            .pane_widget_groups
            .iter()
            .find(|group| group.group == PaneWidgetGroup::Service)
            .unwrap()
            .heading
            .unwrap();
        let visibility = rect(
            &initial,
            PaneWidgetVisibility(daedalus_proto::PaneRole::Service),
        );
        let preset = rect(&initial, ServicePreset);
        assert!(service_heading.bottom() <= visibility.y);
        assert!(visibility.bottom() <= preset.y);
        assert_eq!(visibility.x, preset.x);

        dialog.set_focus(RunnerWarnings);
        let end = dialog.layout(modal, 1.);
        let warnings = rect(&end, RunnerWarnings);
        let save = rect(&end, Save);
        assert!(warnings.bottom() <= save.y);
        assert_eq!(save, rect(&initial, Save));

        dialog.activate(RunnerWarnings);
        let expanded = dialog.layout(modal, 1.);
        let first = rect(&expanded, ChooseRunnerWarnings(None));
        let last = rect(&expanded, ChooseRunnerWarnings(Some(false)));
        assert!(rect(&expanded, RunnerWarnings).bottom() <= first.y);
        assert!(first.bottom() <= last.y);
        assert!(last.bottom() <= save.y);
        assert_eq!(rect(&expanded, Save), save);
    }

    #[test]
    fn launch_presets_scroll_to_choices_beyond_the_first_four() {
        let entries = (0..10)
            .map(|index| Assignment {
                id: format!("checks-{index}"),
                name: format!("Checks {index}"),
                role: PaneRole::Runner,
                argv: vec!["cargo".into(), "test".into()],
            })
            .collect();
        let mut dialog = SettingsDialog::default();
        dialog.begin(entries);
        dialog.activate(AssignmentsPage);
        let choices: Vec<_> = dialog
            .control_order()
            .filter(|control| matches!(control, SelectAssignment(_)))
            .collect();
        assert_eq!(choices, (0..10).map(SelectAssignment).collect::<Vec<_>>());

        let (w, h, dpi) = (900., 420., 1.);
        let modal = dialog.modal_rect(w, h, dpi);
        let last = SelectAssignment(9);
        let (_, save) = dialog
            .layout(modal, dpi)
            .controls
            .into_iter()
            .find(|(control, _)| *control == Save)
            .unwrap();
        dialog.set_focus(last);
        let layout = dialog.layout(modal, dpi);
        assert!(layout.scrollbar.is_some());
        let (_, preset) = layout
            .controls
            .iter()
            .find(|(control, _)| *control == last)
            .expect("the last preset is visible");
        assert_eq!(preset.height, crate::layout::BUTTON_HEIGHT * layout.unit);
        assert!(layout.controls.contains(&(Save, save)));
        dialog.activate(last);
        assert_eq!(dialog.value(Name), Some("Checks 9"));
        let expanded_revision = dialog.revision();
        dialog.activate(TogglePresetList);
        assert_ne!(dialog.revision(), expanded_revision);
        assert_eq!(dialog.picker_expanded(TogglePresetList), Some(false));
        assert_eq!(
            dialog
                .control_order()
                .filter(|control| matches!(control, SelectAssignment(_)))
                .collect::<Vec<_>>(),
            [SelectAssignment(8), SelectAssignment(9)],
        );
        dialog.activate(TogglePresetList);
        assert_eq!(dialog.picker_expanded(TogglePresetList), Some(true));
        assert_eq!(dialog.focus, SelectAssignment(0));
        assert_eq!(dialog.value(Name), Some("Checks 9"));
        dialog.activate(Next);
        assert_eq!(dialog.value(Name), Some("Checks 0"));
    }

    #[test]
    fn settings_scrolls_content_without_shrinking_and_keeps_actions_visible() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let id = WorkspaceId::new();
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(id);
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        dialog.activate(CustomNew);
        let (w, h, dpi) = (700., 450., 1.);
        let layout_for = |dialog: &SettingsDialog| dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
        let initial = layout_for(&dialog);
        let rect = |layout: &SettingsLayout, control| {
            layout
                .controls
                .iter()
                .find(|(c, _)| *c == control)
                .map(|(_, r)| *r)
        };
        assert_eq!(initial.unit, 1.);
        assert!(initial.scrollbar.is_some());
        assert!(rect(&initial, CustomName).is_some());
        let save = rect(&initial, CustomSave).unwrap();

        dialog.scroll_at(-10, w, h, dpi);
        let end = layout_for(&dialog);
        assert_eq!(rect(&end, CustomSave), Some(save));
        assert!(rect(&end, CustomPreview).is_some());
        assert!(rect(&end, CustomName).is_none());
        assert_eq!(dialog.focus, CustomEditorDefinition);

        dialog.set_focus(CustomName);
        assert!(rect(&layout_for(&dialog), CustomName).is_some());
    }

    #[test]
    fn direct_appearance_choices_update_local_preview_before_keyboard_save() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(WorkspaceId::new());
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        dialog.open_custom_page();
        dialog.activate(CustomNew);
        dialog.set_value(CustomName, "Build");
        dialog.activate(CustomAppearance);
        assert!(matches!(
            dialog.activate(StyleChoice(WidgetStyle::Led)),
            SettingsAction::None
        ));
        dialog.key(&Key::Named(NamedKey::ArrowRight), ModifiersState::empty());
        assert_eq!(dialog.focus, StyleChoice(WidgetStyle::Badge));
        assert!(dialog.page_selected(dialog.focus));
        dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
        assert_eq!(dialog.focus, StyleChoice(WidgetStyle::Led));
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, DensityChoice(WidgetDensity::Standard));
        assert!(matches!(
            dialog.activate(SurfaceChoice(WidgetSurface::Outline)),
            SettingsAction::None
        ));
        dialog.set_value(CustomAccent, "#ffa62e");

        let layout = dialog.layout(dialog.modal_rect(1000., 700., 1.), 1.);
        let sample = dialog
            .appearance_sample(layout.preview.unwrap(), layout.unit)
            .unwrap();
        assert_eq!(sample.display.style, WidgetStyle::Led);
        assert_eq!(sample.display.appearance.surface, WidgetSurface::Outline);
        assert_eq!(sample.display.appearance.accent_rgb(), Some([255, 166, 46]));
        assert_eq!(sample.name, "Build");
        assert_eq!(sample.result.label, "Ready");
        assert_eq!((sample.bounds.width, sample.bounds.height), (190., 24.));

        dialog.set_focus(CustomAppearance);
        let reference = dialog.layout(dialog.modal_rect(816., 568., 1.), 1.);
        assert_eq!(
            reference
                .widget_appearance_groups
                .iter()
                .map(|section| section.group.label())
                .collect::<Vec<_>>(),
            ["Style", "Density", "Surface", "Status display"]
        );
        assert!(
            reference
                .controls
                .iter()
                .any(|(control, _)| *control == CustomWidth)
        );

        assert!(matches!(
            dialog.key(&Key::Character("s".into()), ModifiersState::CONTROL),
            SettingsAction::Workbench { .. }
        ));
    }

    #[test]
    fn assignments_omit_cargo_presets_and_keep_saved_cargo_commands_editable() {
        let mut dialog = SettingsDialog::default();
        let saved = crate::assignments::CargoPreset::Check.assignment();
        dialog.begin(vec![saved.clone()]);
        let labels: Vec<_> = dialog.control_order().map(|c| dialog.label(c)).collect();
        assert!(
            !labels
                .iter()
                .any(|label| matches!(label.as_str(), "+ Cargo Test" | "+ Cargo Check"))
        );
        assert!(labels.iter().any(|label| label == "+ Command"));
        dialog.set_value(Argument(1), "--all-targets");
        let SettingsAction::Launch(entries, id) = dialog.activate(Launch) else {
            panic!("expected launch");
        };
        assert_eq!(entries[0].role, PaneRole::Runner);
        assert_eq!(entries[0].argv, ["cargo", "check", "--all-targets"]);
        assert_eq!(entries[0].id, saved.id);
        assert_eq!(id, [saved.id]);
    }

    #[test]
    fn failed_launches_offer_a_focused_retry_in_launch_presets() {
        let mut dialog = SettingsDialog::default();
        let entry = crate::assignments::CargoPreset::Check.assignment();
        let workspace = WorkspaceId::new();
        dialog.begin(vec![entry.clone()]);
        assert!(!dialog.enabled(RetryPresetLaunch));
        let request = dialog.start_preset_launch(workspace);
        assert!(dialog.is_saving());
        assert_eq!(dialog.hint(), "Starting terminals…");
        assert!(!dialog.finish_preset_launch(workspace, request + 1, Ok(Vec::new())));
        assert!(dialog.finish_preset_launch(
            workspace,
            request,
            Ok(vec![(entry.clone(), "Executable missing".into())])
        ));
        assert!(dialog.open);
        assert_eq!(dialog.focus, RetryPresetLaunch);
        assert!(dialog.enabled(RetryPresetLaunch));
        assert_eq!(dialog.failed_presets(), vec![entry]);
        assert!(
            dialog
                .label(PresetLaunchFailure(0))
                .contains("Executable missing")
        );
        let layout = dialog.layout(dialog.modal_rect(550., 420., 1.), 1.);
        let (_, retry_rect) = layout
            .controls
            .iter()
            .find(|(control, _)| *control == RetryPresetLaunch)
            .expect("focus keeps Retry visible at this window size");
        assert!(retry_rect.width <= 192. * layout.unit);
        assert!(matches!(
            dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
            SettingsAction::RetryPresetLaunch
        ));

        let request = dialog.start_preset_launch(workspace);
        dialog.fail_uncertain_preset_launch();
        assert_eq!(dialog.focus, Cancel);
        assert!(!dialog.enabled(RetryPresetLaunch));
        assert!(!dialog.finish_preset_launch(workspace, request, Ok(Vec::new())));
        assert!(dialog.hint().contains("Check which terminals started"));
    }

    #[test]
    fn successful_preset_launch_keeps_the_editor_open_with_safe_focus() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(Claude);
        dialog.activate(Codex);
        dialog.activate(SelectAssignment(0));
        dialog.activate(Launch);
        let workspace = WorkspaceId::new();
        let launch = dialog.start_preset_launch(workspace);
        assert!(dialog.finish_preset_launch(workspace, launch, Ok(Vec::new())));
        assert!(dialog.open);
        assert_eq!(dialog.value(Name), Some("claude"));
        assert_eq!(dialog.focus, SelectAssignment(0));
        assert!(!dialog.enabled(RetryPresetLaunch));
        assert_eq!(
            dialog.preset_launch_feedback(),
            Some((
                "Shared settings saved and selected terminals started.",
                false
            ))
        );
        assert!(matches!(
            dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
            SettingsAction::None
        ));
        assert!(dialog.open);
        dialog.activate(Name);
        assert!(dialog.hint().contains("All text selected"));
        dialog.insert_text("Post-launch edit");
        assert_eq!(dialog.preset_launch_feedback(), None);
    }

    #[test]
    fn plain_preset_save_preserves_unchanged_marks_and_clears_an_old_retry() {
        let saved = crate::assignments::CargoPreset::Check.assignment();
        let workspace = WorkspaceId::new();
        let mut dialog = SettingsDialog::default();
        dialog.begin(vec![saved.clone()]);
        dialog.activate(LaunchAfterSaving);
        dialog.adopt_saved_assignments(vec![saved.clone()], false);
        assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(true));

        let request = dialog.start_preset_launch(workspace);
        assert!(dialog.finish_preset_launch(
            workspace,
            request,
            Ok(vec![(saved.clone(), "Executable missing".into())])
        ));
        assert!(dialog.enabled(RetryPresetLaunch));
        let request = dialog.start_save(workspace, Vec::new(), vec![saved.clone()]);
        assert_eq!(
            dialog.finish_save(workspace, request, true),
            Some(Vec::new())
        );
        dialog.confirm_preset_save();
        assert_eq!(dialog.focus, SelectAssignment(0));
        assert_eq!(
            dialog.preset_launch_feedback(),
            Some(("Shared settings saved.", false))
        );
        assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(true));
        assert!(!dialog.enabled(RetryPresetLaunch));

        dialog.set_value(Name, "Next edit");
        let SettingsAction::Save(changed) = dialog.activate(Save) else {
            panic!("expected save")
        };
        let request = dialog.start_save(workspace, Vec::new(), changed.clone());
        assert_eq!(
            dialog.finish_save(workspace, request, true),
            Some(Vec::new())
        );
        dialog.confirm_preset_save();
        assert_eq!(dialog.value(Name), Some("Next edit"));
        assert_eq!(dialog.setup_baseline.assignments, Some(changed));
        assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(false));

        dialog.begin(Vec::new());
        dialog.confirm_preset_save();
        assert_eq!(dialog.focus, AssignmentsPage);
        assert!(matches!(
            dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
            SettingsAction::None
        ));
        assert!(dialog.open);
    }

    #[test]
    fn launch_presets_keep_marks_by_draft_until_removed_or_reopened() {
        let kinds = [Claude, Agy, Codex];
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        for preset in kinds {
            dialog.activate(preset);
        }
        let mark = LaunchAfterSaving;
        assert!(dialog.control_order().any(|control| control == mark));
        assert_eq!(dialog.checkbox_checked(mark), Some(false));
        dialog.activate(SelectAssignment(1));
        dialog.set_focus(mark);
        dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
        dialog.activate(SelectAssignment(0));
        dialog.activate(mark);
        dialog.activate(SelectAssignment(2));
        let SettingsAction::Save(saved) = dialog.activate(Save) else {
            panic!("plain Save must never launch a marked preset");
        };
        let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
            panic!("expected a launch plan");
        };
        assert_eq!(planned, [saved[0].id.as_str(), saved[1].id.as_str()]);

        dialog.activate(SelectAssignment(0));
        assert_eq!(dialog.checkbox_checked(mark), Some(true));
        dialog.activate(Remove);
        let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
            panic!("expected the remaining mark to survive removal");
        };
        assert_eq!(planned, [saved[1].id.as_str()]);
        dialog.begin(saved.clone());
        dialog.activate(SelectAssignment(2));
        let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
            panic!("expected the open preset to launch without marks");
        };
        assert_eq!(planned, [saved[2].id.as_str()]);
    }

    #[test]
    fn editing_preserves_argument_boundaries_and_selection() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(Codex);
        dialog.activate(Add);
        dialog.insert_text("Test");
        dialog.activate(Executable);
        dialog.insert_text("printf");
        for arg in ["", "two words", "$HOME", "discard", "α"] {
            dialog.activate(AddArgument);
            dialog.insert_text(arg);
        }
        dialog.activate(DropArgument(3));
        let SettingsAction::Launch(entries, id) = dialog.activate(Launch) else {
            panic!("expected launch");
        };
        assert_eq!(id, [entries[1].id.clone()]);
        assert_eq!(entries[1].argv, ["printf", "", "two words", "$HOME", "α"]);
        dialog.begin(entries);
        dialog.activate(Next);
        dialog.activate(Remove);
        let SettingsAction::Save(entries) = dialog.activate(Save) else {
            panic!("expected save");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "codex");
    }

    #[test]
    fn keyboard_edits_and_mouse_presets_share_the_same_controls() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        let (w, h, dpi) = (850.0, 600.0, 1.5);
        let click = |dialog: &mut SettingsDialog, control| {
            let (_, r) = dialog
                .layout(dialog.modal_rect(w, h, dpi), dpi)
                .controls
                .into_iter()
                .find(|(c, _)| *c == control)
                .unwrap();
            dialog.click(r.x + r.width * 0.5, r.y + r.height * 0.5, w, h, dpi)
        };
        click(&mut dialog, Claude);
        dialog.insert_text("αβ");
        dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
        dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
        assert!(dialog.accessibility_description().contains("α β"));
        dialog.key(&Key::Named(NamedKey::Backspace), ModifiersState::empty());
        dialog.scroll_at(20, w, h, dpi);
        click(&mut dialog, Agy);
        dialog.activate(SelectAssignment(0));
        let SettingsAction::Launch(entries, id) = click(&mut dialog, Launch) else {
            panic!()
        };
        assert_eq!(entries[0].name, "αβ");
        assert_eq!(id, [entries[0].id.clone()]);
    }

    #[test]
    fn keyboard_presets_and_long_unicode_names_keep_focus_visible() {
        use unicode_width::UnicodeWidthStr;
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
        assert_eq!(dialog.focus, Name);
        dialog.insert_text("Example 長いコマンド é");
        dialog.activate(Name);
        assert!(dialog.hint().contains("All text selected"));
        let visible = dialog.visible_label(Name, 18);
        assert!(visible.starts_with("Name   …") && visible.ends_with("é│"));
        assert!(visible.width() <= 18);
        dialog.key(&Key::Named(NamedKey::Home), ModifiersState::empty());
        assert!(
            dialog
                .visible_label(Name, 18)
                .starts_with("Name   │Example")
        );
    }

    #[test]
    fn invalid_drafts_focus_the_field_and_block_launch() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(Claude);
        dialog.activate(Executable);
        dialog.insert_text("");
        assert!(matches!(dialog.activate(Launch), SettingsAction::None));
        assert_eq!(dialog.focus, Executable);
        assert!(dialog.error.is_some());
    }

    #[test]
    fn arguments_scroll_with_keyboard_focus_and_reveal_validation_errors() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(vec![]);
        dialog.activate(Codex);
        let last = 11;
        for i in 0..=last {
            dialog.activate(AddArgument);
            dialog.insert_text(&format!("arg{i}"));
        }
        let visible = |dialog: &SettingsDialog, control| {
            let modal = dialog.modal_rect(640., 480., 1.);
            dialog
                .layout(modal, 1.)
                .controls
                .iter()
                .any(|(item, _)| *item == control)
        };
        assert_eq!(dialog.focus, Argument(last));
        assert!(visible(&dialog, Argument(last)));
        let arguments: Vec<_> = dialog
            .control_order()
            .filter_map(|control| match control {
                Argument(index) => Some(index),
                _ => None,
            })
            .collect();
        assert_eq!(arguments, (0..=last).collect::<Vec<_>>());

        dialog.activate(Argument(0));
        assert!(visible(&dialog, Argument(0)));
        assert!(!visible(&dialog, Argument(last)));
        for _ in 0..(2 * last) {
            dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        }
        assert_eq!(dialog.focus, Argument(last));
        assert!(visible(&dialog, Argument(last)));
        assert!(!visible(&dialog, Argument(0)));

        let SettingsAction::Save(mut saved) = dialog.activate(Save) else {
            panic!("valid arguments should save");
        };
        saved[0].argv[1 + last] = "bad\0argument".into();
        dialog.begin(saved);
        dialog.activate(Save);
        assert_eq!(dialog.focus, Argument(last));
        assert!(visible(&dialog, Argument(last)));
        assert!(
            dialog
                .accessibility_description()
                .contains("null character")
        );
        dialog.activate(DropArgument(last));
        assert_eq!(dialog.focus, Argument(last - 1));
        assert!(visible(&dialog, Argument(last - 1)));
        let SettingsAction::Save(entries) = dialog.activate(Save) else {
            panic!("could not save corrected arguments");
        };
        assert_eq!(entries[0].argv.len(), 1 + last);
    }

    #[test]
    fn enter_edits_one_multiline_argument_without_splitting_argv() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(Claude);
        dialog.activate(AddArgument);
        dialog.insert_text("first");
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
        dialog.insert_text("second");
        assert_eq!(dialog.value(Argument(0)), Some("first\nsecond"));
        assert_eq!(
            dialog.multiline_display_lines(Argument(0), 30, 56.),
            ["first", "second│"]
        );
        let key = |dialog: &mut SettingsDialog, key| {
            dialog.key(&Key::Named(key), ModifiersState::empty())
        };
        key(&mut dialog, NamedKey::Home);
        assert_eq!(dialog.selection(Argument(0)), 6..6);
        key(&mut dialog, NamedKey::ArrowUp);
        assert_eq!(dialog.selection(Argument(0)), 0..0);
        key(&mut dialog, NamedKey::End);
        key(&mut dialog, NamedKey::ArrowDown);
        assert_eq!(dialog.selection(Argument(0)), 11..11);
        let modal = dialog.modal_rect(470., 360., 1.);
        let layout = dialog.layout(modal, 1.);
        let argument = layout
            .controls
            .iter()
            .find(|(control, _)| *control == Argument(0))
            .unwrap()
            .1;
        assert!(argument.bottom() <= layout.hint.y);
        assert!(
            dialog
                .multiline_display_lines(Argument(0), 30, argument.height / layout.unit)
                .iter()
                .any(|line| line.contains("secon│d"))
        );
        let SettingsAction::Save(entries) = dialog.activate(Save) else {
            panic!("expected Save")
        };
        assert_eq!(entries[0].argv, ["claude", "first\nsecond"]);
    }

    #[test]
    fn multiline_argument_navigation_treats_crlf_as_one_break() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(Claude);
        dialog.activate(AddArgument);
        let key = |dialog: &mut SettingsDialog, key| {
            dialog.key(&Key::Named(key), ModifiersState::empty())
        };
        dialog.set_value(Argument(0), "a\r\nβ");
        key(&mut dialog, NamedKey::Home);
        key(&mut dialog, NamedKey::ArrowLeft);
        assert_eq!(dialog.selection(Argument(0)), 1..1);
        key(&mut dialog, NamedKey::Delete);
        assert_eq!(dialog.value(Argument(0)), Some("aβ"));

        dialog.set_value(Argument(0), "a\r\nβ");
        key(&mut dialog, NamedKey::Home);
        key(&mut dialog, NamedKey::Backspace);
        assert_eq!(dialog.value(Argument(0)), Some("aβ"));
    }

    #[test]
    fn executable_presets_replace_only_the_command() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        assert!(!dialog.enabled(ExecutablePreset));
        dialog.activate(Claude);
        dialog.activate(AddArgument);
        dialog.set_value(Argument(0), "two words");

        dialog.activate(ExecutablePreset);
        assert!(
            dialog
                .picker_option_selected(ChooseExecutablePreset(PresetExecutable::Claude))
                .unwrap()
        );
        for _ in 0..3 {
            dialog.key(&Key::Named(NamedKey::ArrowDown), ModifiersState::empty());
        }
        let cargo = ChooseExecutablePreset(PresetExecutable::Cargo);
        assert_eq!(dialog.focus, cargo);
        let layout = dialog.layout(dialog.modal_rect(550., 420., 1.), 1.);
        assert!(layout.controls.iter().any(|(control, _)| *control == cargo));
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
        assert_eq!(dialog.focus, ExecutablePreset);
        assert_eq!(dialog.value(Executable), Some("cargo"));

        dialog.activate(ExecutablePreset);
        dialog.key(&Key::Named(NamedKey::Escape), ModifiersState::empty());
        assert_eq!(dialog.picker_expanded(ExecutablePreset), Some(false));
        assert_eq!(dialog.value(Executable), Some("cargo"));
        dialog.activate(ExecutablePreset);
        dialog.activate(ChooseExecutablePreset(PresetExecutable::Custom));
        assert_eq!(dialog.focus, Executable);
        assert_eq!(dialog.selection(Executable), 0.."cargo".len());
        dialog.insert_text("./my tool");
        assert_eq!(
            dialog.label(ExecutablePreset),
            "Executable preset · Custom executable"
        );
        let SettingsAction::Save(entries) = dialog.activate(Save) else {
            panic!("expected the draft to be saved");
        };
        assert_eq!(entries[0].argv, ["./my tool", "two words"]);
        assert_eq!(entries[0].name, "claude");
        assert_eq!(entries[0].role, PaneRole::Agent);
    }

    #[test]
    fn assignment_role_opens_choices_and_escape_leaves_the_draft_unchanged() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(vec![]);
        dialog.activate(Claude);
        dialog.activate(Role);
        assert!(
            dialog
                .control_order()
                .any(|control| dialog.label(control) == "Runner")
        );
        assert_eq!(dialog.label(Role), "Role · Agent");
        assert!(matches!(
            dialog.key(&Key::Named(NamedKey::Escape), ModifiersState::empty()),
            SettingsAction::None
        ));
        assert_eq!(dialog.focus, Role);
        assert!(
            !dialog
                .control_order()
                .any(|control| dialog.label(control) == "Runner")
        );
        let SettingsAction::Save(entries) = dialog.activate(Save) else {
            panic!("expected the draft to be saved");
        };
        assert_eq!(entries[0].role, PaneRole::Agent);
    }

    #[test]
    fn keyboard_navigation_replaces_selection_and_saves_a_changed_assignment_role() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(vec![]);
        let named = |dialog: &mut SettingsDialog, key| {
            dialog.key(&Key::Named(key), ModifiersState::empty())
        };
        dialog.activate(Claude);
        named(&mut dialog, NamedKey::ArrowLeft);
        assert_eq!(dialog.selection(Name), 0..0);
        named(&mut dialog, NamedKey::Delete);
        assert_eq!(dialog.value(Name), Some("laude"));
        named(&mut dialog, NamedKey::End);
        named(&mut dialog, NamedKey::Backspace);
        dialog.key(&Key::Character("a".into()), ModifiersState::CONTROL);
        assert_eq!(dialog.selection(Name), 0..4);
        dialog.key(&Key::Character("build".into()), ModifiersState::empty());
        named(&mut dialog, NamedKey::Tab);
        assert_eq!(dialog.focus, Role);
        named(&mut dialog, NamedKey::Enter);
        named(&mut dialog, NamedKey::Tab);
        assert_eq!(dialog.focus, ChooseRole(PaneRole::Agent));
        named(&mut dialog, NamedKey::ArrowDown);
        named(&mut dialog, NamedKey::ArrowDown);
        assert_eq!(dialog.focus, ChooseRole(PaneRole::Runner));
        named(&mut dialog, NamedKey::Enter);
        assert_eq!(dialog.focus, Role);
        assert_eq!(dialog.label(Role), "Role · Runner");
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
        assert_eq!(dialog.focus, Name);
        let SettingsAction::Save(entries) =
            dialog.key(&Key::Character("s".into()), ModifiersState::CONTROL)
        else {
            panic!("save shortcut was ignored");
        };
        assert_eq!(entries[0].name, "build");
        assert_eq!(entries[0].role, PaneRole::Runner);
        assert_eq!(entries[0].argv, ["claude"]);
        assert!(matches!(
            named(&mut dialog, NamedKey::Escape),
            SettingsAction::Cancel
        ));
    }
}
