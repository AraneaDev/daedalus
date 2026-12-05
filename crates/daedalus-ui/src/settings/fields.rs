use super::{Control, Control::*, Page, SettingsDialog};

impl SettingsDialog {
    pub(super) fn field(&mut self) -> Option<&mut String> {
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
}
