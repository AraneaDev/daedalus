use super::{Control, SettingsAction, SettingsDialog};
use Control::*;
use daedalus_proto::ClientMessage;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::workbench::{WidgetInstance, WidgetTemplate};

impl SettingsDialog {
    pub(super) fn template_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages];
        let choices = (0..self.custom.library.templates.len())
            .map(SelectTemplate)
            .collect::<Vec<_>>();
        rows.extend(choices.chunks(2).map(<[_]>::to_vec));
        if self.selected_template().is_some() {
            rows.push(vec![UseTemplate]);
        } else {
            rows.push(vec![TemplateLibraryEmpty]);
        }
        rows.push(vec![Cancel]);
        rows
    }

    pub(super) fn template_label(&self, control: Control) -> Option<String> {
        Some(match control {
            TemplatesPage => "Templates".into(),
            SelectTemplate(index) => self.custom.library.templates.get(index)?.name.clone(),
            UseTemplate => "Use template".into(),
            TemplateLibraryEmpty if self.custom.template_library_loaded() => {
                "No widget templates are available.".into()
            }
            TemplateLibraryEmpty => "Loading widget templates…".into(),
            _ => return None,
        })
    }

    pub(super) fn template_enabled(&self, control: Control) -> bool {
        match control {
            SelectTemplate(index) => index < self.custom.library.templates.len(),
            UseTemplate => self.selected_template().is_some() && self.custom.state.is_some(),
            Cancel => true,
            _ => false,
        }
    }

    fn selected_template(&self) -> Option<&WidgetTemplate> {
        self.selected_template
            .as_ref()
            .and_then(|id| {
                self.custom
                    .library
                    .templates
                    .iter()
                    .find(|entry| &entry.id == id)
            })
            .or_else(|| self.custom.library.templates.first())
    }

    pub(super) fn template_selected(&self, index: usize) -> bool {
        self.custom.library.templates.get(index) == self.selected_template()
    }

    pub(super) fn apply_template_control(&mut self, control: Control) -> SettingsAction {
        match control {
            SelectTemplate(index) => {
                self.selected_template = self
                    .custom
                    .library
                    .templates
                    .get(index)
                    .map(|entry| entry.id.clone());
                SettingsAction::None
            }
            UseTemplate => {
                let (Some(workspace_id), Some(state), Some(template)) = (
                    self.widget_workspace,
                    self.custom.state.as_ref(),
                    self.selected_template(),
                ) else {
                    return SettingsAction::None;
                };
                let widget = WidgetInstance {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: template.name.clone(),
                    pinned: false,
                    template: Some(template.id.clone()),
                    definition: None,
                };
                let mut document = state.document.clone();
                if !document
                    .templates
                    .iter()
                    .any(|entry| entry.id == template.id)
                {
                    document.templates.push(template.clone());
                }
                document.widgets.push(widget.clone());
                SettingsAction::Workbench {
                    operation: crate::bridge::WorkbenchOperation::WidgetMutation {
                        action: Box::new(ActionRequest::WidgetCreate {
                            workspace_id,
                            revision: state.revision,
                            widget,
                        }),
                        save_draft: None,
                    },
                    request: Box::new(ClientMessage::UpdateWorkbench {
                        workspace_id,
                        revision: state.revision,
                        document,
                        layout_only: false,
                        edit: Some(daedalus_proto::workbench::WorkbenchEdit::Widgets),
                    }),
                }
            }
            _ => SettingsAction::None,
        }
    }
}
