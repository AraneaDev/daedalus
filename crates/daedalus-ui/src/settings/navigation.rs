use super::{Control, Control::*, Page, SettingsAction, SettingsDialog};
use winit::keyboard::{Key, ModifiersState, NamedKey};

impl SettingsDialog {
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
