use super::{Control, SettingsDialog};
use crate::layout::footer::widget_progress_reading;
use crate::settings::OutputRow;
use Control::*;
use daedalus_proto::workbench::{WidgetDefinition, WidgetElement, WidgetResult};
use daedalus_proto::{ClientMessage, StatusLevel, WorkspaceId};
use std::borrow::Cow;

const ACTION_PAGE_SIZE: usize = 8;

impl SettingsDialog {
    pub(super) fn detail_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages];
        let mut footer = Vec::new();
        if self.inline_widget_output().is_none() {
            self.append_detail_rows(&mut rows);
            if self.is_widget_report()
                && rows
                    .last()
                    .is_some_and(|row| row.contains(&CustomDetailNext))
            {
                footer = rows.pop().unwrap();
            }
        }
        let actions = self.detail_actions();
        let columns = if self
            .selected_widget_definition()
            .is_some_and(|definition| !definition.display.elements.is_empty())
        {
            2
        } else {
            1
        };
        if let Some(page) = actions
            .chunks(ACTION_PAGE_SIZE)
            .nth(self.custom.detail_action_page)
        {
            rows.extend(
                page.chunks(columns)
                    .map(|row| row.iter().copied().map(CustomViewAction).collect()),
            );
        }
        if actions.len() > ACTION_PAGE_SIZE {
            rows.push(vec![CustomActionPrev, CustomActionNext]);
        }
        rows.push(vec![CustomRefresh, CustomEdit]);
        if self.inline_widget_output().is_some() {
            self.append_detail_rows(&mut rows);
        }
        footer.extend([CustomBack, Cancel]);
        rows.push(footer);
        rows
    }

    pub(super) fn detail_label(&self, control: Control) -> Option<String> {
        Some(match control {
            CustomRefresh => "Refresh widget".into(),
            CustomPreviewHeading => "Preview result".into(),
            CustomDetailPrev if self.is_standalone_output() => "Previous".into(),
            CustomDetailNext if self.is_standalone_output() => "Next".into(),
            CustomDetailPrev => "‹ Previous lines".into(),
            CustomDetailNext => "Next lines ›".into(),
            CustomActionPrev => "‹ Previous actions".into(),
            CustomActionNext => "Next actions ›".into(),
            CustomDetail(index) if self.custom.sharing => self
                .custom
                .import_lines()
                .get(index)
                .cloned()
                .unwrap_or_default(),
            CustomDetail(index) => self.detail_line(index).unwrap_or_default(),
            CustomViewAction(index) => self
                .selected_widget_definition()
                .and_then(|definition| definition.actions.get(index))
                .map_or_else(String::new, |action| action.label.clone()),
            _ => return None,
        })
    }

    pub(super) fn detail_command(
        &mut self,
        id: WorkspaceId,
        control: Control,
    ) -> Result<Option<ClientMessage>, String> {
        let editor = &mut self.custom;
        match control {
            CustomDetailPrev | CustomDetailNext => {
                let page = if control == CustomDetailPrev {
                    editor.detail_page.saturating_sub(1)
                } else {
                    editor.detail_page + 1
                };
                if self.is_widget_report() {
                    self.set_report_page(page);
                } else {
                    self.custom.detail_page = page;
                }
            }
            CustomActionPrev => {
                editor.detail_action_page = editor.detail_action_page.saturating_sub(1)
            }
            CustomActionNext => editor.detail_action_page += 1,
            CustomRefresh => {
                let widget = editor.selected().ok_or("Select a widget to refresh")?;
                return Ok(Some(ClientMessage::GetWidgetResults {
                    workspace_id: id,
                    refresh: Some(widget.id.clone()),
                }));
            }
            CustomViewAction(index) => {
                let widget = editor.selected().ok_or("Select a widget")?;
                let state = editor
                    .state
                    .as_ref()
                    .ok_or("Workspace settings are still loading")?;
                let definition = state
                    .document
                    .widget_definition(widget)
                    .ok_or("No widget definition")?;
                let action = definition.actions.get(index).ok_or("Select an action")?;
                return Ok(Some(ClientMessage::InvokeWidgetAction {
                    workspace_id: id,
                    widget: widget.id.clone(),
                    action: action.id.clone(),
                }));
            }
            _ => {}
        }
        Ok(None)
    }

    fn selected_widget_definition(&self) -> Option<&WidgetDefinition> {
        self.custom
            .state
            .as_ref()?
            .document
            .widget_definition(self.custom.selected()?)
    }

    fn detail_actions(&self) -> Vec<usize> {
        let Some(definition) = self.selected_widget_definition() else {
            return Vec::new();
        };
        let mut indices = Vec::new();
        for element in &definition.display.elements {
            if let WidgetElement::Button { action } = element
                && let Some(index) = definition
                    .actions
                    .iter()
                    .position(|named| named.id == *action)
                && !indices.contains(&index)
            {
                indices.push(index);
            }
        }
        for index in 0..definition.actions.len() {
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
        indices
    }

    pub(super) fn has_next_action_page(&self) -> bool {
        (self.custom.detail_action_page + 1) * ACTION_PAGE_SIZE < self.detail_actions().len()
    }

    fn composed_details(&self) -> impl Iterator<Item = &WidgetElement> {
        let tested = self.custom.tested_widget_definition();
        let definition = tested.or_else(|| self.selected_widget_definition());
        let status = tested
            .filter(|definition| !definition.display.elements.contains(&WidgetElement::Status))
            .map(|_| &WidgetElement::Status);
        status.into_iter().chain(
            definition
                .filter(|_| !self.custom.action_output)
                .into_iter()
                .flat_map(|definition| &definition.display.elements)
                .filter(|element| !matches!(element, WidgetElement::Button { .. })),
        )
    }

    pub(in crate::settings) fn composed_detail_count(&self) -> usize {
        self.composed_details().count()
    }

    pub(in crate::settings) fn is_composed_detail(&self, index: usize) -> bool {
        self.composed_details().nth(index).is_some()
    }

    fn output_rows(&self) -> impl Iterator<Item = OutputRow<'_>> {
        self.custom
            .preview
            .iter()
            .flat_map(|result| &result.details)
            .flat_map(|(label, value)| {
                let code = value.contains('\n')
                    || (self.output_runner.is_some()
                        && matches!(label.as_str(), "Output" | "Git diff"));
                let header = if code {
                    (!value.is_empty()).then_some(OutputRow::Heading(label))
                } else {
                    Some(OutputRow::Metadata(label, value))
                };
                header
                    .into_iter()
                    .chain(value.lines().filter(move |_| code).map(OutputRow::Code))
            })
    }

    pub(crate) fn output_row(&self, index: usize) -> Option<OutputRow<'_>> {
        if !self.is_standalone_output() && self.inline_widget_output().is_none() {
            return None;
        }
        self.output_rows().nth(index)
    }

    pub fn is_output_heading(&self, control: Control) -> bool {
        control == CustomPreviewHeading
            || matches!(control, CustomDetail(index) if matches!(self.output_row(index), Some(OutputRow::Heading(_))))
    }

    fn detail_line(&self, index: usize) -> Option<String> {
        if self.is_standalone_output() || self.inline_widget_output().is_some() {
            return self.output_row(index).map(|row| match row {
                OutputRow::Metadata(label, value) => format!("{label} · {value}"),
                OutputRow::Heading(text) | OutputRow::Code(text) => text.to_owned(),
            });
        }
        let mut composed = self.composed_details();
        let count = self.composed_detail_count();
        let result = self.custom.preview.as_ref();
        if index < count {
            return composed
                .nth(index)
                .and_then(|element| composed_detail(element, result));
        }
        let (label, value) = self.result_detail_lines().nth(index - count)?;
        Some(label.map_or_else(|| value.to_owned(), |label| format!("{label} · {value}")))
    }

    fn result_detail_lines(&self) -> impl Iterator<Item = (Option<&str>, &str)> {
        self.custom
            .preview
            .iter()
            .flat_map(|result| &result.details)
            .flat_map(|(label, value)| {
                value
                    .lines()
                    .chain(value.is_empty().then_some(""))
                    .enumerate()
                    .map(|(line, value)| ((line == 0).then_some(label.as_str()), value))
            })
    }

    pub(crate) fn widget_report_reading(
        &self,
        control: Control,
    ) -> Option<(Option<&str>, Cow<'_, str>)> {
        let CustomDetail(index) = control else {
            return None;
        };
        if !self.is_widget_report_text(control) {
            return None;
        }
        if let Some(element) = self.composed_details().nth(index) {
            let (label, value) = composed_metric(element, self.custom.preview.as_ref())?;
            return Some((Some(label), value));
        }
        let (label, value) = self
            .result_detail_lines()
            .nth(index - self.composed_detail_count())?;
        Some((label, Cow::Borrowed(value)))
    }

    pub fn accept_widget_report_refresh(&mut self, result: WidgetResult) {
        if self.custom.action_output {
            self.custom.action_output = false;
            self.custom.detail_page = 0;
            self.first_row = 0;
        }
        self.update_widget_detail_result(result);
    }

    pub fn update_widget_detail_result(&mut self, result: WidgetResult) {
        self.custom.preview = Some(result);
        if self.custom.detail_page > 0 {
            let last_page = self.last_detail_page();
            self.custom.detail_page = self.custom.detail_page.min(last_page);
        }
    }

    pub(in crate::settings) fn detail_line_count(&self) -> usize {
        if self.is_standalone_output() || self.inline_widget_output().is_some() {
            return self.output_rows().count();
        }
        if self.custom.sharing {
            return self.custom.import_lines().len();
        }
        self.composed_detail_count() + self.result_detail_lines().count()
    }

    pub(in crate::settings) fn detail_page_size(&self) -> usize {
        if self.is_standalone_output() || self.inline_widget_output().is_some() {
            20
        } else if self.custom.sharing {
            6
        } else {
            8
        }
    }

    pub(in crate::settings) fn last_detail_page(&self) -> usize {
        self.detail_line_count().saturating_sub(1) / self.detail_page_size()
    }

    pub(in crate::settings) fn set_report_page(&mut self, page: usize) {
        self.custom.detail_page = page;
        self.first_row = 0;
        self.focus = if matches!(self.focus, CustomDetailPrev | CustomDetailNext)
            && self.enabled(self.focus)
        {
            self.focus
        } else {
            CloseSettings
        };
        self.revision = self.revision.wrapping_add(1);
    }

    pub(in crate::settings) fn append_detail_rows(&self, rows: &mut Vec<Vec<Control>>) {
        let lines = self.detail_line_count();
        let page_size = self.detail_page_size();
        let start = self.custom.detail_page * page_size;
        rows.extend((start..(start + page_size).min(lines)).map(|index| vec![CustomDetail(index)]));
        if lines > page_size {
            rows.push(vec![CustomDetailPrev, CustomDetailNext]);
        }
    }
}

fn composed_detail(element: &WidgetElement, result: Option<&WidgetResult>) -> Option<String> {
    match element {
        WidgetElement::Label { text } => Some(text.clone()),
        WidgetElement::Status => Some(match result {
            Some(result) => {
                let level = match result.level {
                    StatusLevel::Info => "Info",
                    StatusLevel::Ok => "OK",
                    StatusLevel::Warn => "Warning",
                    StatusLevel::Error => "Error",
                };
                format!("Status · {} ({level})", result.label)
            }
            None => "Status · No status".into(),
        }),
        WidgetElement::Counter { .. } | WidgetElement::Progress { .. } => {
            let (label, value) = composed_metric(element, result)?;
            Some(format!("{label} · {value}"))
        }
        WidgetElement::Button { .. } => None,
    }
}

fn composed_metric<'a>(
    element: &'a WidgetElement,
    result: Option<&'a WidgetResult>,
) -> Option<(&'a str, Cow<'a, str>)> {
    let (field, maximum) = match element {
        WidgetElement::Counter { field } => (field, None),
        WidgetElement::Progress { field, max } => (field, Some(*max)),
        _ => return None,
    };
    let label = field.label.as_deref().unwrap_or(&field.field);
    let value = result.and_then(|result| result.element_value(field));
    let reading = match maximum {
        Some(max) => value
            .and_then(|value| widget_progress_reading(value, max))
            .map_or(Cow::Borrowed("Unavailable"), |(reading, _)| {
                Cow::Owned(format!("{reading} / {max}"))
            }),
        None => Cow::Borrowed(value.unwrap_or("Unavailable")),
    };
    Some((label, reading))
}
