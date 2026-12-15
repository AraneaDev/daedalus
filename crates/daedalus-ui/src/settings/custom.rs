use super::{Control, SettingsAction, SettingsDialog};
use crate::workbench_operation::WorkbenchOperation;
use Control::*;
use daedalus_proto::{ClientMessage, WorkspaceId};
use uuid::Uuid;

mod definition;
mod details;
mod elements;
pub use elements::ElementCardControl;
mod sharing;

#[cfg(test)]
mod mutation_tests;

// What a widget control asked for, so the typed action needs no reconstruction.
#[derive(Clone, Debug)]
enum WidgetIntent {
    Save { create: bool },
    Duplicate { new_id: String },
    Move { position: usize },
    Pin,
    Remove,
}

fn untyped(request: Option<ClientMessage>) -> Option<(ClientMessage, Option<WidgetIntent>)> {
    request.map(|request| (request, None))
}

#[derive(Clone, Debug)]
pub(super) struct PendingWidgetRefresh {
    widget: String,
    revision: u64,
    token: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetAppearanceGroup {
    Style,
    Density,
    Surface,
    Status,
}

impl WidgetAppearanceGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Style => "Style",
            Self::Density => "Density",
            Self::Surface => "Surface",
            Self::Status => "Status display",
        }
    }
}

impl Control {
    pub fn widget_appearance_group(self) -> Option<WidgetAppearanceGroup> {
        Some(match self {
            StyleChoice(_) => WidgetAppearanceGroup::Style,
            DensityChoice(_) => WidgetAppearanceGroup::Density,
            SurfaceChoice(_) => WidgetAppearanceGroup::Surface,
            StatusChoice(_) => WidgetAppearanceGroup::Status,
            _ => return None,
        })
    }
}

impl SettingsDialog {
    pub(super) fn reattach_widget_refresh(&mut self) {
        let Some(refresh) = self
            .widget_workspace
            .and_then(|workspace| self.pending_widget_refreshes.get(&workspace))
        else {
            return;
        };
        if self
            .custom
            .selected()
            .is_some_and(|widget| widget.id == refresh.widget)
            && self
                .custom
                .state
                .as_ref()
                .is_some_and(|state| state.revision == refresh.revision)
        {
            self.custom.attach_report_refresh(refresh.token);
        }
    }

    pub fn retire_widget_refresh(&mut self, workspace: WorkspaceId, token: Uuid) -> bool {
        if self
            .pending_widget_refreshes
            .get(&workspace)
            .is_some_and(|refresh| refresh.token == token)
        {
            self.pending_widget_refreshes.remove(&workspace);
            return true;
        }
        false
    }

    pub fn interrupt_widget_refreshes(&mut self) {
        self.pending_widget_refreshes.clear();
        self.custom.interrupt_report_refresh();
    }

    pub fn appearance_preview_name(&self) -> Option<&str> {
        let name = self.custom.draft.as_ref()?.widget.name.trim();
        Some(if name.is_empty() { "Widget" } else { name })
    }

    pub fn accept_widget_snapshot(&mut self, snapshot: daedalus_proto::workbench::WorkbenchState) {
        if let Some(trigger @ PanelPreset(_)) = self.open_picker
            && self.panel_presets() != snapshot.document.assignments
        {
            self.finish_picker_choice(trigger);
        }
        if self.open_picker == Some(CustomTemplate)
            && self
                .custom
                .state
                .as_ref()
                .is_none_or(|previous| previous.document.templates != snapshot.document.templates)
        {
            self.finish_picker_choice(CustomTemplate);
        }
        let detail_session = self.custom.detail_session();
        let conflict = self.custom.widget_draft_conflicted();
        let widget_targets_changed = self.custom.state.as_ref().is_some_and(|previous| {
            previous
                .document
                .widgets
                .iter()
                .map(|widget| &widget.id)
                .ne(snapshot.document.widgets.iter().map(|widget| &widget.id))
        });
        let picker_focus = if widget_targets_changed
            && let SelectWidget(index) = self.focus
            && let Some(previous) = &self.custom.state
            && let Some(widget) = previous.document.widgets.get(index)
        {
            Some(
                snapshot
                    .document
                    .widgets
                    .iter()
                    .position(|candidate| candidate.id == widget.id)
                    .map_or(CustomNew, SelectWidget),
            )
        } else {
            None
        };
        let detail_focus = self.widget_action_focus_in(&snapshot);
        self.custom.accept_snapshot(snapshot);
        if let Some(target) = picker_focus {
            self.set_focus(target);
        } else if let Some(target) = detail_focus.filter(|target| *target != self.focus) {
            let navigation_focus_visible = self.navigation_focus_visible;
            self.set_focus(target);
            self.navigation_focus_visible = navigation_focus_visible;
        } else if matches!(self.focus, CustomMove | CustomMoveLater) && !self.enabled(self.focus) {
            let target = self.custom.selected_index().map_or(CustomNew, SelectWidget);
            self.set_focus(target);
        }
        if widget_targets_changed
            || self.custom.detail_session() != detail_session
            || conflict != self.custom.widget_draft_conflicted()
        {
            // The same ordinal Settings control may now refer to a different widget or action.
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn appearance_choice_selected(&self, control: Control) -> bool {
        let Some(draft) = &self.custom.draft else {
            return false;
        };
        let display = &draft.definition.display;
        match control {
            StyleChoice(style) => display.style == style,
            DensityChoice(density) => display.appearance.density == density,
            SurfaceChoice(surface) => display.appearance.surface == surface,
            StatusChoice(status) => display.appearance.status == status,
            CustomCommandSource => !draft.published_source,
            CustomPublishedSource => draft.published_source,
            _ => false,
        }
    }

    pub(super) fn is_widget_chooser(&self) -> bool {
        self.is_custom_page()
            && !self.custom.showing_details
            && !self.custom.sharing.active
            && self.custom.draft.is_none()
    }

    pub(super) fn custom_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        if self.custom.showing_details {
            return self.detail_rows(pages);
        }
        if self.custom.sharing.active {
            return self.sharing_rows(pages);
        }
        if self.custom.draft.is_some() {
            let mut rows = self.definition_rows(pages);
            if !self.custom.advanced && self.custom.has_current_widget_test() {
                let actions = rows.pop().expect("widget editor actions");
                rows.push(vec![CustomPreviewHeading]);
                self.append_detail_rows(&mut rows);
                rows.push(actions);
            }
            let actions = rows.last_mut().expect("widget editor actions");
            if self.widget_exit_prompt().is_some() {
                *actions = vec![CustomKeepEditing, CustomDiscardDraft];
            } else if self.template_edit_conflicted()
                || (self.template_edit.is_none() && self.custom.widget_draft_conflicted())
            {
                actions.insert(0, CustomReloadDefinition);
            }
            return rows;
        }
        let mut rows = vec![pages, vec![CustomNew, CustomSharing]];
        if let Some(state) = &self.custom.state {
            let choices: Vec<_> = (0..state.document.widgets.len())
                .map(SelectWidget)
                .collect();
            rows.extend(choices.chunks(2).map(<[_]>::to_vec));
        }
        if self.custom.selected().is_some() {
            rows.extend([
                vec![CustomEdit, CustomDuplicate, CustomPin],
                vec![CustomMove, CustomMoveLater, CustomRemove],
                vec![CustomInspect],
            ]);
        }
        rows.push(vec![Cancel]);
        rows
    }

    pub(super) fn custom_label(&self, control: Control) -> Option<String> {
        if let Some(label) = self
            .definition_label(control)
            .or_else(|| self.element_label(control))
            .or_else(|| self.detail_label(control))
            .or_else(|| self.sharing_label(control))
        {
            return Some(label);
        }
        let draft = self.custom.draft.as_ref();
        Some(match control {
            CustomWidgetsPage => "Custom widgets".into(),
            CustomNew => "+ New widget".into(),
            SelectWidget(index) => {
                let widget = self.custom.state.as_ref()?.document.widgets.get(index)?;
                widget.name.clone()
            }
            CustomEdit => "Edit widget".into(),
            CustomInspect => "View widget details".into(),
            CustomDuplicate => "Duplicate".into(),
            CustomRemove => "Remove widget".into(),
            CustomMove => "Move earlier".into(),
            CustomMoveLater => "Move later".into(),
            CustomPin if draft.is_some() => "Pin to workspace".into(),
            CustomPin => {
                if self.custom.selected().is_some_and(|widget| widget.pinned) {
                    "Unpin".into()
                } else {
                    "Pin to bar".into()
                }
            }
            CustomSharing => "Import / export".into(),
            CustomSourceHeading => "Source type".into(),
            CustomSourceInAdvanced => "Edit this widget's sources in Advanced.".into(),
            CustomToggleFieldSelectors => {
                if draft.is_some_and(|draft| draft.show_field_selectors) {
                    "Hide advanced field selectors"
                } else {
                    "Advanced field selectors"
                }
                .into()
            }
            CustomToggleElementPreview => if draft.is_some_and(|draft| draft.preview_only) {
                "Show elements"
            } else {
                "Show preview"
            }
            .into(),
            CustomCommandSource => "Command".into(),
            CustomPublishedSource => "Published status".into(),
            CustomObservedHeading => "Observed output keys".into(),
            CustomObservedKey(index) | CustomObservedDetailKey(index) => {
                let (source, key) = self.custom.observed_keys().nth(index)?;
                let action = if matches!(control, CustomObservedDetailKey(_)) {
                    "Use in details"
                } else {
                    "Use for bar"
                };
                format!("{action} · {source}:{key}")
            }
            CustomMissingPreviewFields => format!(
                "Unavailable fields · {}",
                self.custom.missing_preview_fields().join(", ")
            ),
            CustomPreviewFreshness => if self.custom.preview_stale {
                "Preview is out of date. Preview again to check the current draft."
            } else if self.custom.preview.is_some() {
                "Preview reported an error."
            } else {
                "No preview yet."
            }
            .into(),
            CustomManage => if self.custom.manage_report {
                "Hide manage actions"
            } else {
                "Manage"
            }
            .into(),
            CustomBack => "Back".into(),
            CustomKeepEditing => "Keep editing".into(),
            CustomDiscardDraft => "Discard draft".into(),
            _ => format!(
                "{}   {}",
                control.field_label()?,
                self.custom_value(control)?
            ),
        })
    }

    pub(super) fn custom_enabled(&self, control: Control) -> bool {
        if let Some(enabled) = self.element_enabled(control) {
            return enabled;
        }
        match control {
            CustomNew => self.custom.state.is_some(),
            CustomRefresh => self
                .widget_workspace
                .is_some_and(|workspace| !self.pending_widget_refreshes.contains_key(&workspace)),
            CustomSave if self.template_edit.is_some() => {
                self.template_library_current()
                    && !self.template_save_pending()
                    && !self.template_edit_conflicted()
            }
            CustomReloadDefinition if self.template_edit.is_some() => {
                self.template_library_current()
                    && self.template_edit_conflicted()
                    && !self.template_save_pending()
            }
            CustomBack if self.widget_editor_page().is_some() => {
                !self.template_save_pending() && !self.custom.is_saving_widget()
            }
            CustomDefinition | CustomDiscardDefinition | CustomApplyDefinition => {
                self.custom.advanced
            }
            CustomAdvancedField(super::AdvancedField::Id) => {
                !self.custom.advanced
                    && !self.template_save_pending()
                    && self.custom.draft.as_ref().is_some_and(|draft| {
                        draft.advanced_fields.is_some() && draft.widget_id_editable()
                    })
            }
            CustomAdvancedField(_) | CustomOpenDefinition => {
                !self.custom.advanced
                    && self
                        .custom
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft.advanced_fields.is_some())
            }
            CustomSave => !self.custom.is_saving_widget() && !self.custom.widget_draft_conflicted(),
            CustomReloadDefinition => self.custom.widget_draft_conflicted(),
            SelectWidget(index) => self
                .custom
                .state
                .as_ref()
                .is_some_and(|state| index < state.document.widgets.len()),
            CustomTemplate => self.widget_template_picker_available(),
            ChooseWidgetTemplate(index) => {
                self.picker_trigger() == Some(CustomTemplate)
                    && index.is_none_or(|index| {
                        self.custom.widget_template_options().nth(index).is_some()
                    })
            }
            LoadWidgetTemplate => {
                self.widget_template_picker_available() && self.custom.can_load_widget_template()
            }
            CustomImportTemplate | CustomSaveTemplate => self.custom.can_update_template_library(),
            CustomEdit | CustomInspect | CustomDuplicate | CustomRemove | CustomExportTemplate => {
                self.custom.selected().is_some()
            }
            CustomOutput | CustomPrimaryAction => {
                self.widget_editor_page() == Some(CustomEditorDefinition)
            }
            ChooseWidgetOutput(_) | ChooseWidgetAction(None) => {
                self.picker_trigger() == control.picker()
            }
            ChooseWidgetAction(Some(index)) => {
                self.picker_trigger() == Some(CustomPrimaryAction)
                    && self
                        .custom
                        .draft
                        .as_ref()
                        .is_some_and(|draft| index < draft.available_actions().len())
            }
            CustomPin => self.custom.draft.is_some() || self.custom.selected().is_some(),
            CustomMove => self.custom.selected_index().is_some_and(|index| index > 0),
            CustomMoveLater => self.custom.state.as_ref().is_some_and(|state| {
                self.custom
                    .selected_index()
                    .is_some_and(|index| index + 1 < state.document.widgets.len())
            }),
            CustomApplyImport => self.can_apply_import(),
            CustomResolve | CustomResolveIncoming => {
                !self.custom.is_reviewing_import() && self.next_import_conflict().is_some()
            }
            CustomObservedKey(index) | CustomObservedDetailKey(index) => {
                self.custom.observed_keys().nth(index).is_some()
            }
            CustomMissingPreviewFields => false,
            CustomPreviewHeading
            | CustomObservedHeading
            | CustomSourceHeading
            | CustomSourceInAdvanced
            | CustomPreviewFreshness
            | CustomDetail(_) => false,
            _ => true,
        }
    }

    pub fn widget_save_feedback(&self) -> Option<&'static str> {
        self.widget_editor_page()
            .filter(|_| {
                self.custom
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.newer_edits_retained)
            })
            .map(|_| {
                if self.template_edit.is_some() {
                    "Template saved. Your newer edits are still in this draft."
                } else {
                    "Widget saved. Your newer edits are still in this draft."
                }
            })
    }

    pub fn widget_recovery_hint(&self) -> Option<&'static str> {
        if self.template_edit.is_some() {
            return self.template_edit_conflicted().then_some(
                "The template library changed. Review the current definition before saving.",
            );
        }
        if !self.is_custom_page() || !self.custom.widget_draft_conflicted() {
            return None;
        }
        Some(
            if self
                .custom
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.existing)
            {
                "Workspace changed. You can keep this as a new draft."
            } else if self.custom.saved_widget_for_draft().is_some() {
                "Widget changed. Loading replaces this draft."
            } else {
                "Widget deleted. You can keep this as a new draft."
            },
        )
    }

    pub(super) fn custom_value(&self, control: Control) -> Option<&str> {
        if control == CustomPath {
            return Some(&self.custom.sharing.path);
        }
        if control == CustomRoot {
            return Some(&self.custom.sharing.new_root);
        }
        if control == CustomDefinition {
            return Some(&self.custom.definition_json);
        }
        let draft = self.custom.draft.as_ref()?;
        Some(match control {
            CustomAdvancedField(field) => draft.advanced_fields.as_ref()?.value(field),
            CustomName => &draft.widget.name,
            CustomExecutable => &draft.executable,
            CustomArguments => &draft.arguments,
            CustomInterval => &draft.interval,
            CustomPublish => &draft.publish_key,
            CustomSummary => &draft.summary,
            CustomDetails => &draft.details,
            CustomUrl => &draft.url,
            CustomAccent => &draft.accent,
            CustomWidth => &draft.width,
            CustomIcon => &draft.icon,
            _ => return self.element_value(control),
        })
    }

    pub(super) fn custom_field(&mut self) -> Option<&mut String> {
        if self.focus == CustomPath {
            self.sharing_import_file = None;
            self.custom.clear_import_review();
            return Some(&mut self.custom.sharing.path);
        }
        if self.focus == CustomRoot {
            self.custom.clear_import_review();
            return Some(&mut self.custom.sharing.new_root);
        }
        if self.focus == CustomDefinition {
            return Some(&mut self.custom.definition_json);
        }
        if elements::is_text_field(self.focus) {
            return self.element_field();
        }
        let draft = self.custom.draft.as_mut()?;
        if let CustomAdvancedField(field) = self.focus {
            return Some(draft.advanced_fields.as_mut()?.value_mut(field));
        }
        if matches!(
            self.focus,
            CustomExecutable | CustomArguments | CustomInterval | CustomPublish
        ) {
            draft.change_source = true;
            draft.published_source = self.focus == CustomPublish;
        }
        Some(match self.focus {
            CustomName => &mut draft.widget.name,
            CustomExecutable => &mut draft.executable,
            CustomArguments => &mut draft.arguments,
            CustomInterval => &mut draft.interval,
            CustomPublish => &mut draft.publish_key,
            CustomSummary => &mut draft.summary,
            CustomDetails => &mut draft.details,
            CustomUrl => &mut draft.url,
            CustomAccent => &mut draft.accent,
            CustomWidth => &mut draft.width,
            CustomIcon => &mut draft.icon,
            _ => return None,
        })
    }

    pub(super) fn apply_custom_control(&mut self, control: Control) -> SettingsAction {
        if control == CustomInspect {
            return self
                .custom
                .selected_index()
                .map_or(SettingsAction::None, SettingsAction::InspectWidget);
        }
        match self.custom_command(control) {
            Ok(Some((request, intent))) => {
                let operation = match &request {
                    ClientMessage::PreviewWidget {
                        name, definition, ..
                    } => {
                        let Some(token) = self.custom.start_widget_test(name, definition) else {
                            return SettingsAction::None;
                        };
                        WorkbenchOperation::WidgetPreview(token)
                    }
                    ClientMessage::GetWidgetResults {
                        workspace_id,
                        refresh: Some(widget),
                    } => {
                        let Some(revision) = self.custom.state.as_ref().map(|state| state.revision)
                        else {
                            return SettingsAction::None;
                        };
                        let token = Uuid::new_v4();
                        if !self.custom.attach_report_refresh(token) {
                            return SettingsAction::None;
                        }
                        self.pending_widget_refreshes.insert(
                            *workspace_id,
                            PendingWidgetRefresh {
                                widget: widget.clone(),
                                revision,
                                token,
                            },
                        );
                        WorkbenchOperation::WidgetRefresh { revision, token }
                    }
                    ClientMessage::InvokeWidgetAction { widget, .. } => {
                        let Some(revision) = self.custom.state.as_ref().map(|state| state.revision)
                        else {
                            return SettingsAction::None;
                        };
                        let Some(detail_session) = self.custom.detail_session() else {
                            return SettingsAction::None;
                        };
                        WorkbenchOperation::WidgetAction {
                            widget: widget.clone(),
                            detail_session,
                            revision,
                            navigation: 0,
                        }
                    }
                    ClientMessage::PreviewWorkspaceImport { .. }
                    | ClientMessage::PreviewWorkspaceCreation { .. }
                    | ClientMessage::ResolveWorkspaceImport { .. } => {
                        WorkbenchOperation::ImportPreview(self.custom.start_import_review())
                    }
                    ClientMessage::DecodeWidgetTemplate { .. } => {
                        let Some(token) = self.custom.start_template_import() else {
                            return SettingsAction::None;
                        };
                        WorkbenchOperation::DecodeTemplateImport(token)
                    }
                    ClientMessage::UpdateWidgetTemplates { .. }
                        if control == CustomSave && self.template_edit.is_some() =>
                    {
                        let Some(operation) = self.pending_template_save(&request) else {
                            return SettingsAction::None;
                        };
                        operation
                    }
                    _ if matches!(
                        control,
                        CustomSave
                            | CustomDuplicate
                            | CustomMove
                            | CustomMoveLater
                            | CustomRemove
                            | CustomPin
                    ) =>
                    {
                        let save_draft = if control == CustomSave {
                            let Some(token) = self.custom.start_widget_save(&request) else {
                                return SettingsAction::None;
                            };
                            Some(token)
                        } else {
                            None
                        };
                        intent
                            .and_then(|intent| self.widget_mutation(intent, &request))
                            .map_or_else(
                                || {
                                    save_draft.map_or(
                                        WorkbenchOperation::Read,
                                        WorkbenchOperation::WidgetEdit,
                                    )
                                },
                                |action| WorkbenchOperation::WidgetMutation {
                                    action: Box::new(action),
                                    save_draft,
                                },
                            )
                    }
                    ClientMessage::ApplyWorkspaceCreation { .. } => {
                        WorkbenchOperation::ImportCreation {
                            token: self.custom.start_import_review(),
                            navigation: 0,
                        }
                    }
                    _ if control == CustomApplyImport => WorkbenchOperation::Import,
                    _ if matches!(control, CustomExport | CustomExportTemplate) => {
                        WorkbenchOperation::Export(std::path::PathBuf::from(
                            self.custom.sharing.path.trim(),
                        ))
                    }
                    _ => WorkbenchOperation::Read,
                };
                SettingsAction::Workbench {
                    operation,
                    request: Box::new(request),
                }
            }
            Ok(None) => SettingsAction::None,
            Err(message) => {
                self.error = Some(message);
                SettingsAction::None
            }
        }
    }

    fn widget_mutation(
        &self,
        intent: WidgetIntent,
        request: &ClientMessage,
    ) -> Option<daedalus_proto::actions_v2::ActionRequest> {
        use daedalus_proto::actions_v2::ActionRequest;
        let ClientMessage::UpdateWorkbench {
            workspace_id,
            revision,
            document,
            ..
        } = request
        else {
            return None;
        };
        let (workspace_id, revision) = (*workspace_id, *revision);
        let before = self.custom.state.as_ref()?;
        let selected = || self.custom.selected();
        let action = match intent {
            WidgetIntent::Save { create } => {
                let draft = self.custom.draft.as_ref()?;
                let widget = document
                    .widgets
                    .iter()
                    .find(|widget| widget.id == draft.widget.id)?
                    .clone();
                if create {
                    ActionRequest::WidgetCreate {
                        workspace_id,
                        revision,
                        widget,
                    }
                } else {
                    // The legacy transaction may embed a newly chosen library template.
                    if document.templates != before.document.templates {
                        return None;
                    }
                    ActionRequest::WidgetUpdate {
                        workspace_id,
                        revision,
                        widget,
                    }
                }
            }
            WidgetIntent::Duplicate { new_id } => ActionRequest::WidgetDuplicate {
                workspace_id,
                revision,
                widget_id: selected()?.id.clone(),
                new_id,
            },
            WidgetIntent::Remove => ActionRequest::WidgetRemove {
                workspace_id,
                revision,
                widget_id: selected()?.id.clone(),
            },
            WidgetIntent::Move { position } => ActionRequest::WidgetMove {
                workspace_id,
                revision,
                widget_id: selected()?.id.clone(),
                position,
            },
            WidgetIntent::Pin => {
                let selected = selected()?;
                ActionRequest::WidgetPin {
                    workspace_id,
                    revision,
                    widget_id: selected.id.clone(),
                    pinned: !selected.pinned,
                }
            }
        };
        Some(action)
    }

    fn custom_command(
        &mut self,
        control: Control,
    ) -> Result<Option<(ClientMessage, Option<WidgetIntent>)>, String> {
        if control == CustomBack {
            if self.template_edit.is_some() {
                self.close_template_editor();
            } else {
                self.custom.sharing.active = false;
                self.custom.close_details();
                self.custom.advanced = false;
                self.custom.draft = None;
                self.custom.clear_preview();
                self.custom.clear_import_review();
                self.focus = CustomNew;
            }
            return Ok(None);
        }
        let workspace = self.widget_workspace;
        let id = || workspace.ok_or("No workspace is open");
        if self.apply_element_control(control) {
            return Ok(None);
        }
        let editor = &mut self.custom;
        match control {
            CustomCommandSource | CustomPublishedSource => {
                if let Some(draft) = editor.draft.as_mut() {
                    let published = control == CustomPublishedSource;
                    if draft.published_source != published {
                        draft.published_source = published;
                        draft.change_source = true;
                        editor.clear_preview();
                    }
                }
            }
            CustomToggleFieldSelectors | CustomToggleElementPreview => {
                if let Some(draft) = editor.draft.as_mut() {
                    if control == CustomToggleFieldSelectors {
                        draft.show_field_selectors = !draft.show_field_selectors;
                    } else {
                        draft.preview_only = !draft.preview_only;
                    }
                }
            }
            CustomObservedKey(index) | CustomObservedDetailKey(index) => {
                let key = editor.observed_keys().nth(index);
                if let Some((source, field)) = key
                    && let Some(draft) = editor.draft.as_mut()
                {
                    let selector = format!("{source}:{field}");
                    let details = matches!(control, CustomObservedDetailKey(_));
                    draft.show_field_selectors = true;
                    let list = if details {
                        &mut draft.details
                    } else {
                        &mut draft.summary
                    };
                    if !list.split(',').any(|entry| entry.trim() == selector) {
                        if !list.trim().is_empty() {
                            list.push_str(", ");
                        }
                        list.push_str(&selector);
                        editor.clear_preview();
                    }
                    self.focus = if details {
                        CustomDetails
                    } else {
                        CustomSummary
                    };
                }
            }
            CustomManage => {
                editor.manage_report = !editor.manage_report;
            }
            CustomNew => {
                editor.create();
                self.focus = CustomName;
            }
            CustomEdit => {
                editor.close_details();
                editor.edit();
                self.focus = CustomName;
                self.select_all = true;
            }
            SelectWidget(index) => editor.select(index),
            CustomSharing => {
                editor.close_details();
                editor.sharing.active = true;
                editor.clear_import_review();
            }
            CustomName
            | CustomExecutable
            | CustomArguments
            | CustomInterval
            | CustomPublish
            | CustomSummary
            | CustomDetails
            | CustomUrl
            | CustomAccent
            | CustomWidth
            | CustomIcon
            | CustomPath
            | CustomRoot
            | CustomDefinition
            | CustomAdvancedField(_) => self.select_all = true,
            CustomPin => {
                if let Some(draft) = &mut editor.draft {
                    draft.widget.pinned = !draft.widget.pinned;
                } else {
                    let request = editor.update_selected(id()?, |widgets, index| {
                        widgets[index].pinned = !widgets[index].pinned;
                    });
                    return Ok(request.map(|request| (request, Some(WidgetIntent::Pin))));
                }
            }
            CustomDuplicate => {
                let new_id = uuid::Uuid::new_v4().to_string();
                let request = editor.update_selected(id()?, |widgets, index| {
                    let mut copy = widgets[index].clone();
                    copy.id = new_id.clone();
                    copy.name.push_str(" copy");
                    widgets.insert(index + 1, copy);
                });
                let intent = WidgetIntent::Duplicate { new_id };
                return Ok(request.map(|request| (request, Some(intent))));
            }
            CustomRemove => {
                let request = editor.update_selected(id()?, |widgets, index| {
                    widgets.remove(index);
                });
                return Ok(request.map(|request| (request, Some(WidgetIntent::Remove))));
            }
            CustomMove | CustomMoveLater => {
                let mut position = 0;
                let request = editor.update_selected(id()?, |widgets, index| {
                    let target = if control == CustomMove {
                        index - 1
                    } else {
                        index + 1
                    };
                    widgets.swap(index, target);
                    position = target + 1;
                });
                let intent = WidgetIntent::Move { position };
                return Ok(request.map(|request| (request, Some(intent))));
            }
            CustomSave if self.template_edit.is_none() => {
                let request = self.definition_command(id()?, control)?;
                let editor = &self.custom;
                let create = editor
                    .draft
                    .as_ref()
                    .zip(editor.state.as_ref())
                    .is_some_and(|(draft, state)| {
                        !state
                            .document
                            .widgets
                            .iter()
                            .any(|widget| widget.id == draft.widget.id)
                    });
                let intent = WidgetIntent::Save { create };
                return Ok(request.map(|request| (request, Some(intent))));
            }
            CustomTemplate
            | ChooseWidgetTemplate(_)
            | LoadWidgetTemplate
            | CustomAdvanced
            | CustomOpenDefinition
            | CustomDiscardDefinition
            | CustomApplyDefinition
            | CustomReloadDefinition
            | CustomOutput
            | ChooseWidgetOutput(_)
            | CustomPrimaryAction
            | ChooseWidgetAction(_)
            | CustomStyle
            | StyleChoice(_)
            | DensityChoice(_)
            | SurfaceChoice(_)
            | StatusChoice(_)
            | CustomDensity
            | CustomSurface
            | CustomStatusPresentation
            | CustomPreview
            | CustomSave
            | CustomSaveTemplate => {
                return self.definition_command(id()?, control).map(untyped);
            }
            CustomRefresh | CustomViewAction(_) => {
                return self.detail_command(id()?, control).map(untyped);
            }
            CustomImport
            | CustomRepo
            | CustomExport
            | CustomImportTemplate
            | CustomExportTemplate
            | CustomResolve
            | CustomResolveIncoming
            | CustomApplyImport => {
                return self.sharing_command(id()?, control).map(untyped);
            }
            _ => {}
        }
        Ok(None)
    }
}
