use daedalus_proto::workbench::{
    WidgetDefinition, WidgetInstance, WidgetLibrary, WidgetResult, WidgetTemplate, WorkbenchState,
    WorkspaceDocument, WorkspaceImportPreview,
};
use daedalus_proto::{ClientMessage, WorkspaceId};

mod advanced;
mod draft;
mod elements;
mod fields;
mod import_review;

pub use advanced::AdvancedField;
pub(crate) use advanced::AdvancedFields;
pub use draft::WidgetDraft;
pub(crate) use draft::{AppearanceInputError, DraftExitBaseline};
use draft::{PendingWidgetSave, TemplateChoice};
pub use elements::WidgetElementKind;
use import_review::ImportReview;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default)]
enum WidgetSelection {
    #[default]
    First,
    Selected(String),
    Cleared,
}

#[derive(Clone, Debug)]
struct ReportRefresh {
    session: uuid::Uuid,
    token: uuid::Uuid,
    outcome: Option<Result<(), String>>,
}

#[derive(Clone, Debug, Default)]
pub struct WidgetEditor {
    pub state: Option<WorkbenchState>,
    pub library: WidgetLibrary,
    template_library_loaded: bool,
    template_import: Option<uuid::Uuid>,
    selection: WidgetSelection,
    pub draft: Option<WidgetDraft>,
    pub preview: Option<WidgetResult>,
    pub preview_stale: bool,
    pub manage_report: bool,
    pub report_read_at: Option<std::time::SystemTime>,
    pub sharing: bool,
    pub showing_details: bool,
    pub action_output: bool,
    pub advanced: bool,
    pub definition_json: String,
    pub(crate) definition_json_baseline: String,
    pub path: String,
    pub new_root: String,
    pub creation: Option<daedalus_proto::workbench::WorkspaceCreationPreview>,
    pub import: Option<WorkspaceImportPreview>,
    pub resolutions: std::collections::BTreeMap<String, daedalus_proto::workbench::ConflictChoice>,
    widget_test: Option<(uuid::Uuid, String, WidgetDefinition)>,
    tested_widget: Option<(String, WidgetDefinition)>,
    detail_session: Option<uuid::Uuid>,
    report_refresh: Option<ReportRefresh>,
    import_review: ImportReview,
}

pub enum WidgetSaveOutcome {
    Closed(Option<usize>),
    Retained,
    Changed,
}

impl WidgetEditor {
    pub fn accept_template_library(&mut self, library: WidgetLibrary) {
        self.template_library_loaded = true;
        self.library = library;
    }

    pub(crate) fn template_library_loaded(&self) -> bool {
        self.template_library_loaded
    }

    pub(crate) fn can_update_template_library(&self) -> bool {
        self.template_library_loaded && self.template_import.is_none()
    }

    pub(crate) fn start_template_import(&mut self) -> Option<uuid::Uuid> {
        let token = self
            .can_update_template_library()
            .then(uuid::Uuid::new_v4)?;
        self.template_import = Some(token);
        Some(token)
    }

    pub fn matches_template_import(&self, token: uuid::Uuid) -> bool {
        self.template_import == Some(token)
    }

    pub fn finish_template_import(&mut self, token: uuid::Uuid) {
        self.template_import.take_if(|pending| *pending == token);
    }

    pub fn interrupt_template_import(&mut self) -> bool {
        self.template_import.take().is_some()
    }

    pub fn open_details(&mut self, index: usize) -> bool {
        let Some(widget) = self
            .state
            .as_ref()
            .and_then(|state| state.document.widgets.get(index))
        else {
            return false;
        };
        self.selection = WidgetSelection::Selected(widget.id.clone());
        self.showing_details = true;
        self.action_output = false;
        self.detail_session = Some(uuid::Uuid::new_v4());
        self.report_refresh = None;
        true
    }

    pub(crate) fn close_details(&mut self) {
        self.manage_report = false;
        self.report_read_at = None;
        self.showing_details = false;
        self.detail_session = None;
        self.report_refresh = None;
    }

    pub(crate) fn clear_report_refresh(&mut self) {
        self.report_refresh = None;
    }

    pub(crate) fn attach_report_refresh(&mut self, token: uuid::Uuid) -> bool {
        let Some(session) = self.detail_session else {
            return false;
        };
        self.report_refresh = Some(ReportRefresh {
            session,
            token,
            outcome: None,
        });
        true
    }

    fn active_report_refresh(&self) -> Option<&ReportRefresh> {
        self.report_refresh
            .as_ref()
            .filter(|refresh| self.showing_details && self.detail_session == Some(refresh.session))
    }

    pub fn matches_report_refresh(&self, token: uuid::Uuid) -> bool {
        self.active_report_refresh()
            .is_some_and(|refresh| refresh.token == token && refresh.outcome.is_none())
    }

    pub fn finish_report_refresh(&mut self, token: uuid::Uuid, outcome: Result<(), String>) {
        if self.matches_report_refresh(token)
            && let Some(refresh) = &mut self.report_refresh
        {
            refresh.outcome = Some(outcome);
        }
    }

    pub fn interrupt_report_refresh(&mut self) {
        if let Some(token) = self.active_report_refresh().map(|refresh| refresh.token) {
            self.finish_report_refresh(
                token,
                Err("Connection lost. Refresh again after reconnecting.".into()),
            );
        }
    }

    pub(crate) fn report_refresh_feedback(&self) -> Option<(&str, bool)> {
        Some(match &self.active_report_refresh()?.outcome {
            None => ("Refreshing widget result…", false),
            Some(Ok(())) => ("Widget result refreshed.", false),
            Some(Err(message)) => (message.as_str(), true),
        })
    }

    pub(crate) fn detail_session(&self) -> Option<uuid::Uuid> {
        self.detail_session
    }

    pub fn matches_detail_session(&self, widget: &str, session: uuid::Uuid) -> bool {
        self.showing_details
            && self.detail_session == Some(session)
            && self
                .selected()
                .is_some_and(|selected| selected.id == widget)
    }

    pub(crate) fn start_widget_test(
        &mut self,
        name: &str,
        definition: &WidgetDefinition,
    ) -> Option<uuid::Uuid> {
        if self
            .widget_test
            .as_ref()
            .is_some_and(|(_, pending_name, pending_definition)| {
                pending_name == name && pending_definition == definition
            })
        {
            return None;
        }
        let token = uuid::Uuid::new_v4();
        self.preview = None;
        self.tested_widget = None;
        self.preview_stale = false;
        self.widget_test = Some((token, name.into(), definition.clone()));
        Some(token)
    }

    pub fn finish_widget_test(&mut self, token: uuid::Uuid) -> bool {
        let Some((_, name, definition)) = self.widget_test.take_if(|test| test.0 == token) else {
            return false;
        };
        if self.matches_widget_test(&name, &definition) {
            self.tested_widget = Some((name, definition));
            true
        } else {
            false
        }
    }

    fn matches_widget_test(&self, name: &str, definition: &WidgetDefinition) -> bool {
        !self.sharing
            && self
                .draft
                .as_ref()
                .and_then(|draft| draft.build().ok())
                .is_some_and(|widget| {
                    widget.name == name && &widget.definition.unwrap_or_default() == definition
                })
    }

    pub(crate) fn tested_widget_definition(&self) -> Option<&WidgetDefinition> {
        self.tested_widget_sample()
            .map(|(_, definition, _)| definition)
    }

    pub(crate) fn tested_widget_sample(&self) -> Option<(&str, &WidgetDefinition, &WidgetResult)> {
        let (name, definition) = self.tested_widget.as_ref()?;
        self.draft.as_ref()?;
        Some((name, definition, self.preview.as_ref()?))
    }

    pub(crate) fn observed_keys(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.tested_widget_sample()
            .into_iter()
            .flat_map(|(_, _, result)| &result.observed_keys)
            .flat_map(|(source, keys)| {
                keys.iter()
                    .filter(|key| !key.contains(','))
                    .map(move |key| (source.clone(), key.clone()))
            })
    }

    pub(crate) fn missing_preview_fields(&self) -> Vec<String> {
        let Some((_, definition, result)) = self.tested_widget_sample() else {
            return Vec::new();
        };
        if result.observed_keys.is_empty() {
            return Vec::new();
        }
        definition
            .display
            .summary
            .iter()
            .chain(&definition.display.details)
            .chain(
                definition
                    .display
                    .elements
                    .iter()
                    .filter_map(|element| element.value_field()),
            )
            .filter(|field| {
                !result
                    .observed_keys
                    .get(&field.source)
                    .is_some_and(|keys| keys.contains(&field.field))
            })
            .map(|field| format!("{}:{}", field.source, field.field))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub(crate) fn has_current_widget_test(&self) -> bool {
        self.tested_widget
            .as_ref()
            .is_some_and(|(name, definition)| {
                self.preview.is_some() && self.matches_widget_test(name, definition)
            })
    }

    pub fn clear_preview(&mut self) {
        self.preview_stale |=
            self.draft.is_some() && (self.preview.is_some() || self.widget_test.is_some());
        self.preview = None;
        self.tested_widget = None;
        self.widget_test = None;
    }

    pub fn interrupt_previews(&mut self) -> bool {
        let widget_test_running = self.widget_test.take().is_some();
        let import_review_running = self.import_review.token.take().is_some();
        widget_test_running || import_review_running
    }

    pub fn selected(&self) -> Option<&WidgetInstance> {
        self.state
            .as_ref()?
            .document
            .widgets
            .get(self.selected_index()?)
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        let widgets = &self.state.as_ref()?.document.widgets;
        match &self.selection {
            WidgetSelection::First => (!widgets.is_empty()).then_some(0),
            WidgetSelection::Selected(id) => widgets.iter().position(|widget| widget.id == *id),
            WidgetSelection::Cleared => None,
        }
    }

    pub(crate) fn select(&mut self, index: usize) {
        if let Some(widget) = self
            .state
            .as_ref()
            .and_then(|state| state.document.widgets.get(index))
        {
            self.selection = WidgetSelection::Selected(widget.id.clone());
        }
    }

    pub(crate) fn edit_library_template(&mut self, template: WidgetTemplate, existing: bool) {
        self.close_details();
        self.clear_preview();
        self.advanced = false;
        self.sharing = false;
        let widget = WidgetInstance {
            id: template.id,
            name: template.name,
            pinned: false,
            template: None,
            definition: None,
        };
        self.preview_stale = false;
        self.draft = Some(WidgetDraft::new(
            self.library.revision,
            widget,
            template.definition,
            existing,
        ));
    }

    pub fn edit(&mut self) {
        let Some(state) = &self.state else { return };
        let Some(widget) = self.selected() else {
            return;
        };
        let definition = state
            .document
            .widget_definition(widget)
            .cloned()
            .unwrap_or_default();
        let (revision, widget) = (state.revision, widget.clone());
        self.clear_preview();
        self.preview_stale = false;
        self.draft = Some(WidgetDraft::new(revision, widget, definition, true));
    }

    pub fn create(&mut self) {
        let Some(revision) = self.state.as_ref().map(|state| state.revision) else {
            return;
        };
        self.clear_preview();
        let widget = WidgetInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: String::new(),
            pinned: true,
            template: None,
            definition: None,
        };
        self.preview_stale = false;
        self.draft = Some(WidgetDraft::new(
            revision,
            widget,
            WidgetDefinition::default(),
            false,
        ));
    }

    pub(crate) fn widget_template_options(&self) -> impl Iterator<Item = &WidgetTemplate> {
        // Keep the workspace's embedded definition when the same template is also in the library.
        let embedded = self
            .state
            .as_ref()
            .map_or(&[][..], |state| state.document.templates.as_slice());
        let library = &self.library.templates;
        library
            .iter()
            .map(|template| {
                embedded
                    .iter()
                    .find(|local| local.id == template.id)
                    .unwrap_or(template)
            })
            .chain(
                embedded
                    .iter()
                    .filter(|local| !library.iter().any(|template| template.id == local.id)),
            )
    }

    pub(crate) fn selected_widget_template_id(&self) -> Option<&str> {
        let draft = self.draft.as_ref()?;
        match draft.template_choice.as_ref() {
            Some(TemplateChoice::Selected(template)) => Some(&template.id),
            Some(TemplateChoice::Blank) => None,
            None => draft.widget.template.as_deref(),
        }
    }

    pub(crate) fn selected_widget_template_name(&self) -> Option<&str> {
        let draft = self.draft.as_ref()?;
        if let Some(TemplateChoice::Selected(template)) = draft.template_choice.as_ref() {
            return Some(&template.name);
        }
        let id = self.selected_widget_template_id()?;
        Some(
            self.widget_template_options()
                .find(|template| template.id == id)
                .or(draft.template.as_ref())
                .map_or(id, |template| template.name.as_str()),
        )
    }

    pub(crate) fn stage_widget_template(&mut self, index: Option<usize>) {
        let choice = match index {
            Some(index) => self
                .widget_template_options()
                .nth(index)
                .cloned()
                .map(Box::new)
                .map(TemplateChoice::Selected),
            None => Some(TemplateChoice::Blank),
        };
        if let Some(draft) = &mut self.draft {
            draft.template_choice = choice;
        }
    }

    pub(crate) fn can_load_widget_template(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| match draft.template_choice {
                Some(TemplateChoice::Selected(_)) => true,
                Some(TemplateChoice::Blank) => draft.widget.template.is_some(),
                None => self
                    .selected_widget_template_id()
                    .is_some_and(|id| self.widget_template_options().any(|option| option.id == id)),
            })
    }

    pub(crate) fn load_widget_template(&mut self) -> Result<&'static str, &'static str> {
        let draft = self
            .draft
            .as_ref()
            .ok_or("Open a widget to load a template.")?;
        let selected = match draft.template_choice.as_ref() {
            Some(TemplateChoice::Selected(template)) => {
                if !self
                    .widget_template_options()
                    .any(|option| option == template.as_ref())
                {
                    return Err("The selected template changed. Select it again before loading.");
                }
                Some(template.as_ref().clone())
            }
            Some(TemplateChoice::Blank) => None,
            None => {
                let id = draft
                    .widget
                    .template
                    .as_deref()
                    .ok_or("Select a template first.")?;
                Some(
                    self.widget_template_options()
                        .find(|option| option.id == id)
                        .cloned()
                        .ok_or("The selected template is unavailable.")?,
                )
            }
        };
        let draft = self.draft.as_mut().expect("open widget");
        draft.template_choice = None;
        let notice = if let Some(template) = selected {
            draft.set_template(&template);
            "Template loaded. Review the draft before saving."
        } else {
            draft.template = None;
            draft.widget.template = None;
            "Template link removed."
        };
        self.clear_preview();
        Ok(notice)
    }

    pub fn update(
        &self,
        id: WorkspaceId,
        edit: impl FnOnce(&mut WorkspaceDocument),
    ) -> Option<ClientMessage> {
        let state = self.state.as_ref()?;
        let mut document = state.document.clone();
        edit(&mut document);
        Some(ClientMessage::UpdateWorkbench {
            workspace_id: id,
            revision: state.revision,
            document,
            layout_only: false,
            edit: Some(daedalus_proto::workbench::WorkbenchEdit::Widgets),
        })
    }

    pub(crate) fn update_selected(
        &self,
        id: WorkspaceId,
        edit: impl FnOnce(&mut Vec<WidgetInstance>, usize),
    ) -> Option<ClientMessage> {
        let index = self.selected_index()?;
        self.update(id, |document| edit(&mut document.widgets, index))
    }

    pub fn accept_snapshot(&mut self, snapshot: WorkbenchState) {
        if let Some(previous) = &self.state
            && let Some(draft) = &mut self.draft
            && draft.revision == previous.revision
        {
            let before = previous
                .document
                .widgets
                .iter()
                .find(|w| w.id == draft.widget.id);
            let after = snapshot
                .document
                .widgets
                .iter()
                .find(|w| w.id == draft.widget.id);
            if before == after
                && before.and_then(|w| previous.document.widget_definition(w))
                    == after.and_then(|w| snapshot.document.widget_definition(w))
            {
                draft.revision = snapshot.revision;
            }
        }
        if self.showing_details
            && let Some(selected) = self.selected()
        {
            let previous = self
                .state
                .as_ref()
                .and_then(|state| state.document.widget_definition(selected));
            let next_widget = snapshot
                .document
                .widgets
                .iter()
                .find(|widget| widget.id == selected.id);
            let next = next_widget.and_then(|widget| snapshot.document.widget_definition(widget));
            let definition_changed = previous != next;
            let widget_changed = Some(selected) != next_widget || definition_changed;
            let clear_action_output = self.action_output && widget_changed;
            if widget_changed {
                self.clear_report_refresh();
                self.detail_session = Some(uuid::Uuid::new_v4());
            }
            if clear_action_output {
                self.action_output = false;
                self.preview = None;
            }
        }
        let widgets = &snapshot.document.widgets;
        match &self.selection {
            WidgetSelection::First => {
                if let Some(widget) = widgets.first() {
                    self.selection = WidgetSelection::Selected(widget.id.clone());
                }
            }
            WidgetSelection::Selected(id) if !widgets.iter().any(|widget| widget.id == *id) => {
                self.selection = WidgetSelection::Cleared;
                self.close_details();
                if self.draft.is_none() {
                    self.clear_preview();
                }
            }
            _ => {}
        }
        self.state = Some(snapshot);
    }

    pub fn is_saving_widget(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.pending_save.is_some())
    }

    pub(crate) fn start_widget_save(&mut self, request: &ClientMessage) -> Option<uuid::Uuid> {
        let ClientMessage::UpdateWorkbench { document, .. } = request else {
            return None;
        };
        let draft = self.draft.as_mut()?;
        if draft.pending_save.is_some() {
            return None;
        }
        let widget = document
            .widgets
            .iter()
            .find(|widget| widget.id == draft.widget.id)?;
        let token = uuid::Uuid::new_v4();
        draft.newer_edits_retained = false;
        draft.pending_save = Some(PendingWidgetSave {
            token,
            widget: widget.clone(),
            definition: document.widget_definition(widget).cloned(),
            exit_baseline: draft.exit_baseline(),
        });
        Some(token)
    }

    pub fn cancel_widget_save(&mut self, token: Option<uuid::Uuid>) -> bool {
        let Some(draft) = self.draft.as_mut() else {
            return false;
        };
        if draft
            .pending_save
            .as_ref()
            .is_some_and(|pending| token.is_none_or(|token| pending.token == token))
        {
            draft.pending_save = None;
            return true;
        }
        false
    }

    pub fn finish_widget_save(
        &mut self,
        token: uuid::Uuid,
        accepted: &WorkbenchState,
    ) -> Option<WidgetSaveOutcome> {
        let draft = self.draft.as_mut()?;
        if draft.pending_save.as_ref()?.token != token {
            return None;
        }
        let pending = draft.pending_save.take()?;
        let matches = |document: &WorkspaceDocument| {
            document.widgets.contains(&pending.widget)
                && document.widget_definition(&pending.widget) == pending.definition.as_ref()
        };
        let Some(current) = self
            .state
            .as_ref()
            .filter(|state| state.revision >= accepted.revision)
        else {
            return Some(WidgetSaveOutcome::Changed);
        };
        if !matches(&accepted.document) || !matches(&current.document) {
            return Some(WidgetSaveOutcome::Changed);
        }
        draft.revision = current.revision;
        draft.existing = true;
        let has_raw_edits = self.advanced && self.definition_json != self.definition_json_baseline;
        let has_newer_edits = has_raw_edits
            || draft.advanced_text_changed(pending.exit_baseline.advanced.as_ref())
            || draft.build_for_document(&current.document).as_ref() != Ok(&pending.widget);
        draft.widget.definition = pending.widget.definition;
        draft.accept_exit_baseline(pending.exit_baseline);
        self.selection = WidgetSelection::Selected(draft.widget.id.clone());
        if has_newer_edits {
            draft.newer_edits_retained = true;
            Some(WidgetSaveOutcome::Retained)
        } else {
            self.draft = None;
            self.advanced = false;
            self.clear_preview();
            Some(WidgetSaveOutcome::Closed(self.selected_index()))
        }
    }

    pub(crate) fn widget_draft_conflicted(&self) -> bool {
        self.draft
            .as_ref()
            .zip(self.state.as_ref())
            .is_some_and(|(draft, state)| {
                draft.pending_save.is_none() && draft.revision != state.revision
            })
    }

    pub(crate) fn saved_widget_for_draft(&self) -> Option<&WidgetInstance> {
        let draft = self.draft.as_ref().filter(|draft| draft.existing)?;
        let id = &draft.widget.id;
        self.state
            .as_ref()?
            .document
            .widgets
            .iter()
            .find(|widget| &widget.id == id)
    }

    // True means the saved definition replaced the draft. A deleted widget keeps its draft.
    pub(crate) fn reload_widget_draft(&mut self) -> Option<bool> {
        if !self.widget_draft_conflicted() {
            return None;
        }
        let state = self.state.as_ref()?;
        let restored = if let Some(widget) = self.saved_widget_for_draft() {
            let definition = state
                .document
                .widget_definition(widget)
                .cloned()
                .unwrap_or_default();
            self.draft = Some(WidgetDraft::new(
                state.revision,
                widget.clone(),
                definition,
                true,
            ));
            self.advanced = false;
            self.definition_json.clear();
            self.definition_json_baseline.clear();
            true
        } else {
            let draft = self.draft.as_mut()?;
            draft.revision = state.revision;
            draft.existing = false;
            draft.invalidate_exit_baseline();
            if draft.template.is_none()
                && draft.widget.template.as_ref().is_some_and(|id| {
                    !state
                        .document
                        .templates
                        .iter()
                        .any(|template| &template.id == id)
                })
            {
                draft.widget.template = None;
            }
            false
        };
        self.clear_preview();
        if restored {
            self.preview_stale = false;
        }
        Some(restored)
    }

    pub fn save(&self, id: WorkspaceId) -> Result<ClientMessage, String> {
        let draft = self.draft.as_ref().ok_or("Open a widget to edit it")?;
        let state = self
            .state
            .as_ref()
            .ok_or("Workspace settings are still loading")?;
        if state.revision != draft.revision {
            return Err("The workspace changed while editing. Review the current widget definition before saving.".into());
        }
        let widget = draft.build_for_document(&state.document)?;
        if !draft.existing
            && state
                .document
                .widgets
                .iter()
                .any(|entry| entry.id == widget.id)
        {
            return Err("A widget with that ID already exists.".into());
        }
        self.update(id, |document| {
            if let Some(template) = draft.template.as_ref()
                && !document
                    .templates
                    .iter()
                    .any(|candidate| candidate.id == template.id)
            {
                document.templates.push(template.clone());
            }
            if let Some(existing) = document
                .widgets
                .iter_mut()
                .find(|existing| existing.id == widget.id)
            {
                *existing = widget;
            } else {
                document.widgets.push(widget);
            }
        })
        .ok_or_else(|| "Workspace settings are still loading".into())
    }
}
