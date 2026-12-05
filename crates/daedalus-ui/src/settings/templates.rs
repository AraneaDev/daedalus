use super::{Control, SettingsAction, SettingsDialog};
use crate::widget_editor::{DraftExitBaseline, WidgetDraft};
use crate::workbench_operation::WorkbenchOperation;
use Control::*;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::workbench::{WidgetInstance, WidgetLibrary, WidgetTemplate};
use daedalus_proto::{ClientMessage, ResponsePayload};

#[derive(Clone, Debug)]
pub(super) struct TemplateEdit {
    revision: u64,
    review_required: bool,
}

#[derive(Clone, Debug)]
pub(super) struct TemplateWrite {
    token: uuid::Uuid,
    submitted: Option<WidgetTemplate>,
    exit_baseline: Option<DraftExitBaseline>,
}

#[derive(Clone, Debug, Default)]
pub(super) enum TemplateRead {
    #[default]
    Idle,
    Pending(uuid::Uuid),
    Failed(String),
}

impl SettingsDialog {
    pub(super) fn template_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages, vec![NewLibraryTemplate, ReviewLibraryTemplate]];
        let choices = (0..self.custom.library.templates.len())
            .map(SelectTemplate)
            .collect::<Vec<_>>();
        rows.extend(choices.chunks(2).map(<[_]>::to_vec));
        if self.selected_template().is_some() {
            rows.extend([
                vec![UseTemplate, EditLibraryTemplate],
                vec![ExportLibraryTemplate, RemoveLibraryTemplate],
            ]);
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
            NewLibraryTemplate => "New template".into(),
            EditLibraryTemplate => "Edit template".into(),
            RemoveLibraryTemplate => "Remove template".into(),
            ReviewLibraryTemplate => "Review template file".into(),
            ExportLibraryTemplate => "Export template TOML".into(),
            TemplateLibraryEmpty if matches!(self.template_read, TemplateRead::Failed(_)) => {
                "Templates unavailable".into()
            }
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
            UseTemplate => {
                self.selected_template().is_some()
                    && self.custom.state.is_some()
                    && !self.template_library_needs_reload
            }
            NewLibraryTemplate | ReviewLibraryTemplate => self.can_write_library(),
            ExportLibraryTemplate => self.selected_template().is_some(),
            EditLibraryTemplate | RemoveLibraryTemplate => {
                self.can_write_library() && self.selected_template().is_some()
            }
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

    fn can_write_library(&self) -> bool {
        self.custom.can_update_template_library()
            && !self.template_library_needs_reload
            && self.template_write.is_none()
    }

    pub(super) fn template_library_current(&self) -> bool {
        !self.template_library_needs_reload
    }

    pub(super) fn template_library_should_reload(&self) -> bool {
        !matches!(self.template_read, TemplateRead::Pending(_))
            && (self.template_library_needs_reload
                || matches!(self.template_read, TemplateRead::Failed(_)))
    }

    fn empty_template_library_text(&self) -> &'static str {
        match self.template_read {
            TemplateRead::Pending(_) => "Loading templates…",
            TemplateRead::Idle
                if self.template_library_current() && self.custom.template_library_loaded() =>
            {
                "No templates available"
            }
            TemplateRead::Idle | TemplateRead::Failed(_) => "Templates unavailable",
        }
    }

    pub fn widget_template_picker_text(&self) -> &str {
        self.custom
            .selected_widget_template_name()
            .unwrap_or_else(|| {
                if self.custom.widget_template_options().next().is_some() {
                    "No template"
                } else {
                    self.empty_template_library_text()
                }
            })
    }

    fn clear_template_read(&mut self) {
        if let TemplateRead::Failed(message) = std::mem::take(&mut self.template_read)
            && self.error.as_deref() == Some(message.as_str())
        {
            self.error = None;
        }
    }

    pub fn start_template_read(&mut self) -> uuid::Uuid {
        self.clear_template_read();
        let token = uuid::Uuid::new_v4();
        self.template_read = TemplateRead::Pending(token);
        token
    }

    pub fn finish_template_read(
        &mut self,
        token: uuid::Uuid,
        result: Result<WidgetLibrary, String>,
    ) {
        if !matches!(self.template_read, TemplateRead::Pending(current) if current == token) {
            return;
        }
        self.template_read = TemplateRead::Idle;
        match result {
            Ok(library) => self.receive_template_library(library),
            Err(error) => {
                self.error = Some(error.clone());
                self.template_read = TemplateRead::Failed(error);
            }
        }
    }

    pub(super) fn template_save_pending(&self) -> bool {
        self.template_write.is_some()
    }

    pub(super) fn template_edit_conflicted(&self) -> bool {
        self.template_edit.as_ref().is_some_and(|edit| {
            edit.review_required || edit.revision != self.custom.library.revision
        })
    }

    pub(super) fn saved_library_template(&self) -> Option<&WidgetTemplate> {
        let draft = self.custom.draft.as_ref().filter(|draft| draft.existing)?;
        let id = &draft.widget.id;
        self.custom
            .library
            .templates
            .iter()
            .find(|template| &template.id == id)
    }

    fn open_template_editor(&mut self, template: WidgetTemplate, existing: bool) {
        self.selected_template = Some(template.id.clone());
        self.custom.edit_library_template(template, existing);
        self.template_edit = Some(TemplateEdit {
            revision: self.custom.library.revision,
            review_required: false,
        });
        self.focus = CustomName;
        self.select_all = existing;
    }

    pub(super) fn close_template_editor(&mut self) {
        self.template_edit = None;
        self.custom.draft = None;
        self.custom.advanced = false;
        self.custom.clear_preview();
        self.focus = self
            .custom
            .library
            .templates
            .iter()
            .position(|template| Some(&template.id) == self.selected_template.as_ref())
            .map_or(NewLibraryTemplate, SelectTemplate);
    }

    pub(super) fn reload_library_template(&mut self) {
        if let Some(template) = self.saved_library_template().cloned() {
            self.open_template_editor(template, true);
        } else if let Some(draft) = &mut self.custom.draft {
            draft.existing = false;
            draft.invalidate_exit_baseline();
            self.template_edit = Some(TemplateEdit {
                revision: self.custom.library.revision,
                review_required: false,
            });
            self.focus = match self.widget_editor_page() {
                Some(CustomAdvanced) if self.custom.advanced => CustomDefinition,
                Some(CustomAdvanced) => CustomOpenDefinition,
                _ => CustomName,
            };
        }
    }

    fn template_from_draft(&self) -> Result<WidgetTemplate, String> {
        let widget = self
            .custom
            .draft
            .as_ref()
            .ok_or("Open a template to edit it.")?
            .build()?;
        Ok(WidgetTemplate {
            id: widget.id,
            name: widget.name,
            definition: widget.definition.unwrap_or_default(),
        })
    }

    pub(super) fn template_save_request(&self) -> Result<ClientMessage, String> {
        let edit = self
            .template_edit
            .as_ref()
            .ok_or("Open a template to edit it.")?;
        let template = self.template_from_draft()?;
        let mut templates = self.custom.library.templates.clone();
        if let Some(current) = templates.iter_mut().find(|entry| entry.id == template.id) {
            if self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.existing)
            {
                return Err("A template with that ID already exists.".into());
            }
            *current = template;
        } else {
            templates.push(template);
        }
        Ok(ClientMessage::UpdateWidgetTemplates {
            revision: edit.revision,
            templates,
        })
    }

    pub(super) fn start_template_write(
        &mut self,
        submitted: Option<WidgetTemplate>,
    ) -> WorkbenchOperation {
        let token = uuid::Uuid::new_v4();
        let exit_baseline = submitted
            .as_ref()
            .and(self.custom.draft.as_ref())
            .map(WidgetDraft::exit_baseline);
        self.template_write = Some(TemplateWrite {
            token,
            submitted,
            exit_baseline,
        });
        WorkbenchOperation::TemplateWrite(token)
    }

    pub(super) fn pending_template_save(
        &mut self,
        request: &ClientMessage,
    ) -> Option<WorkbenchOperation> {
        let ClientMessage::UpdateWidgetTemplates { templates, .. } = request else {
            return None;
        };
        let id = &self.custom.draft.as_ref()?.widget.id;
        let submitted = templates
            .iter()
            .find(|template| &template.id == id)?
            .clone();
        self.custom.draft.as_mut()?.newer_edits_retained = false;
        Some(self.start_template_write(Some(submitted)))
    }

    pub fn interrupt_template_write(&mut self) {
        if self.template_write.take().is_some() && self.open {
            if let Some(edit) = &mut self.template_edit {
                edit.review_required = true;
            }
            self.error = Some(
                "The daemon did not confirm the update. Review the current template library."
                    .into(),
            );
        }
    }

    pub fn template_library_disconnected(&mut self) {
        self.clear_template_read();
        self.interrupt_template_write();
        self.template_library_needs_reload = true;
        if self.open_picker == Some(CustomTemplate) {
            self.finish_picker_choice(CustomTemplate);
        }
        if let Some(edit) = &mut self.template_edit {
            edit.review_required = true;
        }
    }

    pub fn receive_template_library(&mut self, library: WidgetLibrary) {
        if !self.template_library_needs_reload && self.custom.library.revision > library.revision {
            return;
        }
        if matches!(self.template_read, TemplateRead::Failed(_)) {
            self.clear_template_read();
        }
        self.template_library_needs_reload = false;
        let action_target = match self.focus {
            UseTemplate | EditLibraryTemplate | RemoveLibraryTemplate | ExportLibraryTemplate => {
                self.selected_template().map(|template| template.id.clone())
            }
            _ => None,
        };
        let focused = match self.focus {
            SelectTemplate(index) => self
                .custom
                .library
                .templates
                .get(index)
                .map(|template| template.id.clone()),
            _ => None,
        };
        if self.custom.library.templates != library.templates {
            if self.open_picker == Some(CustomTemplate) {
                self.finish_picker_choice(CustomTemplate);
            } else {
                self.revision = self.revision.wrapping_add(1);
            }
        }
        self.custom.accept_template_library(library);
        if let Some(id) = action_target {
            if self
                .custom
                .library
                .templates
                .iter()
                .any(|template| template.id == id)
            {
                self.selected_template = Some(id);
            } else {
                self.selected_template = None;
                self.focus = TemplatesPage;
            }
        }
        if let Some(id) = focused {
            self.focus = self
                .custom
                .library
                .templates
                .iter()
                .position(|template| template.id == id)
                .map_or(NewLibraryTemplate, SelectTemplate);
        }
    }

    pub fn finish_template_write(
        &mut self,
        token: uuid::Uuid,
        response: Result<ResponsePayload, String>,
    ) {
        let Some(write) = self
            .template_write
            .take_if(|pending| pending.token == token)
        else {
            return;
        };
        match response {
            Ok(ResponsePayload::WidgetLibrary(library)) => {
                let acknowledged = write
                    .submitted
                    .as_ref()
                    .is_none_or(|template| library.templates.contains(template));
                if library.revision >= self.custom.library.revision {
                    self.receive_template_library(library);
                }
                if let Some(submitted) = write.submitted
                    && let Some(edit) = &mut self.template_edit
                {
                    if !acknowledged || !self.custom.library.templates.contains(&submitted) {
                        edit.review_required = true;
                        self.error = Some("The saved definition changed. Review the current template before saving again.".into());
                        return;
                    }
                    let raw_changed = self.custom.advanced
                        && self.custom.definition_json != self.custom.definition_json_baseline;
                    let newer = raw_changed
                        || self.custom.draft.as_ref().is_some_and(|draft| {
                            draft.advanced_text_changed(
                                write
                                    .exit_baseline
                                    .as_ref()
                                    .and_then(|saved| saved.advanced.as_ref()),
                            )
                        })
                        || self.template_from_draft().as_ref() != Ok(&submitted);
                    if newer {
                        self.template_edit = Some(TemplateEdit {
                            revision: self.custom.library.revision,
                            review_required: false,
                        });
                        if let Some(draft) = &mut self.custom.draft {
                            draft.existing = true;
                            draft.newer_edits_retained = true;
                            if let Some(baseline) = write.exit_baseline {
                                draft.accept_exit_baseline(baseline);
                            }
                        }
                    } else {
                        self.close_template_editor();
                        self.template_notice = Some("Template saved.");
                    }
                } else {
                    self.template_notice = Some("Template removed.");
                }
            }
            Ok(ResponsePayload::WidgetLibraryConflict(library)) => {
                if library.revision >= self.custom.library.revision {
                    self.receive_template_library(library);
                }
                if let Some(edit) = &mut self.template_edit {
                    edit.review_required = true;
                }
                self.error = Some("The template library changed. Review the current definitions before trying again.".into());
            }
            Err(error) => self.error = Some(error),
            _ => self.error = Some("Unexpected reply from the template library.".into()),
        }
    }

    pub fn request_template_review(&mut self, text: String) -> SettingsAction {
        if !self.open
            || !self.is_templates_page()
            || self.template_edit.is_some()
            || !self.enabled(ReviewLibraryTemplate)
        {
            return SettingsAction::None;
        }
        let Some(token) = self.custom.start_template_import() else {
            return SettingsAction::None;
        };
        let text = text
            .strip_prefix('\u{feff}')
            .map(str::to_owned)
            .unwrap_or(text);
        SettingsAction::Workbench {
            operation: WorkbenchOperation::ReviewTemplateImport(token),
            request: Box::new(ClientMessage::DecodeWidgetTemplate { text }),
        }
    }

    pub fn finish_template_review(
        &mut self,
        token: uuid::Uuid,
        response: Result<ResponsePayload, String>,
    ) {
        self.custom.finish_template_import(token);
        if !self.is_templates_page() {
            return;
        }
        match response {
            Ok(ResponsePayload::WidgetTemplate(template)) => {
                let existing = self
                    .custom
                    .library
                    .templates
                    .iter()
                    .any(|entry| entry.id == template.id);
                self.open_template_editor(template, existing);
                self.first_row = 0;
            }
            Err(error) => self.error = Some(error),
            _ => self.error = Some("Unexpected reply while reviewing the template file.".into()),
        }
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
            ReviewLibraryTemplate => SettingsAction::PickLibraryTemplate,
            ExportLibraryTemplate => self
                .selected_template()
                .cloned()
                .map_or(SettingsAction::None, |template| {
                    SettingsAction::SaveLibraryTemplateFile(Box::new(template))
                }),
            NewLibraryTemplate => {
                self.open_template_editor(
                    WidgetTemplate {
                        id: uuid::Uuid::new_v4().to_string(),
                        name: String::new(),
                        definition: Default::default(),
                    },
                    false,
                );
                SettingsAction::None
            }
            EditLibraryTemplate => {
                if let Some(template) = self.selected_template().cloned() {
                    self.open_template_editor(template, true);
                }
                SettingsAction::None
            }
            RemoveLibraryTemplate => {
                let Some(template) = self.selected_template() else {
                    return SettingsAction::None;
                };
                let library = &self.custom.library;
                let request = ClientMessage::UpdateWidgetTemplates {
                    revision: library.revision,
                    templates: library
                        .templates
                        .iter()
                        .filter(|entry| entry.id != template.id)
                        .cloned()
                        .collect(),
                };
                SettingsAction::Workbench {
                    operation: self.start_template_write(None),
                    request: Box::new(request),
                }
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
                    operation: crate::workbench_operation::WorkbenchOperation::WidgetMutation {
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
