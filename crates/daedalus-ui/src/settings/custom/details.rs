use super::{Control, SettingsDialog};
use crate::layout::footer::widget_progress_reading;
use crate::settings::OutputRow;
use Control::*;
use daedalus_proto::workbench::{
    WidgetAction, WidgetDefinition, WidgetElement, WidgetResult, WorkbenchState,
};
use daedalus_proto::{ClientMessage, StatusLevel, WorkspaceId};
use std::borrow::Cow;

impl SettingsDialog {
    pub(super) fn detail_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages];
        if self.is_widget_report()
            && self
                .custom
                .preview
                .as_ref()
                .is_some_and(|result| result.details.is_empty())
            && self.composed_detail_count() == 0
        {
            rows.push(vec![CustomPreviewHeading]);
        }
        if self.inline_widget_output().is_none() {
            self.append_detail_rows(&mut rows);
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
        rows.extend(
            actions
                .chunks(columns)
                .map(|row| row.iter().copied().map(CustomViewAction).collect()),
        );
        if self.is_widget_report() {
            rows.push(vec![CustomManage]);
            if self.custom.manage_report {
                rows.extend([
                    vec![CustomEdit, CustomPin],
                    vec![CustomMove, CustomMoveLater],
                    vec![CustomSaveTemplate, CustomRemove],
                ]);
            }
            rows.push(vec![CustomRefresh, CustomBack, Cancel]);
        } else {
            rows.push(vec![CustomRefresh, CustomEdit]);
            if self.inline_widget_output().is_some() {
                self.append_detail_rows(&mut rows);
            }
            rows.push(vec![CustomBack, Cancel]);
        }
        rows
    }

    pub(super) fn detail_label(&self, control: Control) -> Option<String> {
        Some(match control {
            CustomRefresh => "Refresh widget".into(),
            CustomPreviewHeading => "Preview result".into(),
            CustomDetail(index) if self.custom.sharing.active => self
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
        &self,
        id: WorkspaceId,
        control: Control,
    ) -> Result<Option<ClientMessage>, String> {
        let editor = &self.custom;
        match control {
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

    pub(super) fn widget_action_focus_in(&self, snapshot: &WorkbenchState) -> Option<Control> {
        let CustomViewAction(index) = self.focus else {
            return None;
        };
        let selected = self.custom.selected()?;
        let action = self.selected_widget_definition()?.actions.get(index)?;
        let definition = snapshot
            .document
            .widgets
            .iter()
            .find(|widget| widget.id == selected.id)
            .and_then(|widget| snapshot.document.widget_definition(widget));
        Some(definition.map_or(CustomNew, |definition| {
            definition
                .actions
                .iter()
                .position(|candidate| candidate == action)
                .map_or(CustomRefresh, CustomViewAction)
        }))
    }

    pub fn widget_runner_request(
        &self,
        request: &ClientMessage,
        (cols, rows): (u16, u16),
    ) -> Option<ClientMessage> {
        let ClientMessage::InvokeWidgetAction {
            workspace_id,
            widget,
            action,
        } = request
        else {
            return None;
        };
        let state = self.custom.state.as_ref()?;
        let selected = self
            .custom
            .selected()
            .filter(|selected| selected.id == *widget)?;
        let definition = state.document.widget_definition(selected)?;
        let named = definition
            .actions
            .iter()
            .find(|named| named.id == *action)?;
        if !matches!(
            named.action,
            WidgetAction::Command {
                run_in_runner: true,
                ..
            }
        ) {
            return None;
        }
        let displayed = definition
            .display
            .elements
            .iter()
            .any(|element| element.action_id() == Some(action.as_str()));
        if !displayed && definition.display.primary_action.as_ref() != Some(action) {
            return None;
        }
        Some(ClientMessage::ActivateWidget {
            workspace_id: *workspace_id,
            widget: widget.clone(),
            revision: state.revision,
            action: displayed.then(|| action.clone()),
            cols,
            rows,
        })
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

    pub(in crate::settings) fn output_rows(&self) -> impl Iterator<Item = OutputRow<'_>> {
        self.custom
            .preview
            .as_ref()
            .filter(|_| self.custom.action_output)
            .into_iter()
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

    pub(crate) fn widget_report_readings(
        &self,
    ) -> impl Iterator<Item = (Option<&str>, Cow<'_, str>)> {
        let result = self.custom.preview.as_ref();
        self.composed_details()
            .map(move |element| {
                if let Some((label, value)) = composed_metric(element, result) {
                    (Some(label), value)
                } else {
                    (
                        None,
                        Cow::Owned(composed_detail(element, result).unwrap_or_default()),
                    )
                }
            })
            .chain(
                self.result_detail_lines()
                    .map(|(label, value)| (label, Cow::Borrowed(value))),
            )
    }

    pub fn show_inline_widget_output(&mut self, result: WidgetResult) {
        self.custom.action_output = true;
        self.custom.preview = Some(result);
        self.first_row = 0;
    }

    pub fn accept_widget_report_refresh(&mut self, result: WidgetResult) {
        if self.custom.action_output {
            self.custom.action_output = false;
            self.first_row = 0;
        }
        self.update_widget_detail_result(result);
    }

    pub fn widget_report_freshness(&self) -> String {
        let read = self
            .custom
            .report_read_at
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(
                || "Unavailable".into(),
                |duration| {
                    let seconds = duration.as_secs() % 86_400;
                    format!(
                        "{:02}:{:02}:{:02} UTC",
                        seconds / 3600,
                        seconds / 60 % 60,
                        seconds % 60
                    )
                },
            );
        format!("Last read · {read}")
    }

    pub fn update_widget_detail_result(&mut self, result: WidgetResult) {
        self.custom.preview = Some(result);
        self.custom.report_read_at = Some(std::time::SystemTime::now());
    }

    pub(in crate::settings) fn detail_line_count(&self) -> usize {
        if self.is_standalone_output() || self.inline_widget_output().is_some() {
            return self.output_rows().count();
        }
        if self.custom.sharing.active {
            return self.custom.import_lines().len();
        }
        self.composed_detail_count() + self.result_detail_lines().count()
    }

    pub(in crate::settings) fn append_detail_rows(&self, rows: &mut Vec<Vec<Control>>) {
        rows.extend((0..self.detail_line_count()).map(|index| vec![CustomDetail(index)]));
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
