use super::{DaedalusApp, import_review, widget_readings_match_revision};
use daedalus_proto::workbench::WidgetActionResult;
use daedalus_proto::{ClientMessage, PaneSummary, ResponsePayload, WorkspaceId, WorkspaceInfo};
use daedalus_ui::bridge::{UiCommand, WorkbenchOperation};

impl DaedalusApp {
    pub(super) fn workbench_auxiliary_response(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        operation: WorkbenchOperation,
        response: ResponsePayload,
    ) {
        match response {
            ResponsePayload::WorkspaceRepoStatus(status)
                if self.state.active_workspace_id == Some(id) =>
            {
                let available = status == Some(true);
                if available && !self.state.workbench_repo_update {
                    self.show_toast("Shared workspace setup available in Sharing.", false);
                }
                self.state.workbench_repo_update = available;
            }
            ResponsePayload::WorkspaceImportPreview(_)
            | ResponsePayload::WorkspaceCreationPreview(_)
            | ResponsePayload::WorkbenchCreated(_)
            | ResponsePayload::WorkbenchToml(_) => {
                self.workspace_sharing_response(settings, operation, response)
            }
            ResponsePayload::WidgetAction(action) => {
                self.show_widget_action(id, settings, operation, action)
            }
            response => self.widget_editor_response(id, settings, operation, response),
        }
    }

    fn widget_editor_response(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        operation: WorkbenchOperation,
        response: ResponsePayload,
    ) {
        match response {
            ResponsePayload::WidgetLibrary(library) if settings => {
                self.state.settings.receive_template_library(library);
            }
            ResponsePayload::WidgetLibraryConflict(library) if settings => {
                self.state.settings.receive_template_library(library);
                self.state.settings.error = Some("The template library changed. Try again.".into());
            }
            ResponsePayload::WidgetResult(result)
                if settings && matches!(operation, WorkbenchOperation::WidgetPreview(_)) =>
            {
                self.state.settings.show_widget_test_result(result);
            }
            ResponsePayload::WidgetResults(results)
                if matches!(operation, WorkbenchOperation::WidgetRead { revision, navigation }
                    if self.state.launch_selection_is_current(id, navigation)
                        && self.state.workbench.as_ref().is_some_and(|(workspace, state)| {
                            *workspace == id && state.revision == revision
                        })
                        && widget_readings_match_revision(&results, revision)) =>
            {
                if settings
                    && self.state.settings.custom.showing_details
                    && !self.state.settings.custom.action_output
                    && let Some(widget) = self.state.settings.custom.selected()
                    && let Some(snapshot) = results.iter().find(|snapshot| snapshot.id == widget.id)
                {
                    self.state
                        .settings
                        .update_widget_detail_result(snapshot.result.clone());
                }
                self.state.widget_results = results;
            }
            _ => {}
        }
    }

    pub(super) fn widget_template_import_response(
        &mut self,
        id: WorkspaceId,
        operation: WorkbenchOperation,
        token: uuid::Uuid,
        response: Result<ResponsePayload, String>,
    ) {
        if matches!(operation, WorkbenchOperation::ReviewTemplateImport(_)) {
            self.state.settings.finish_template_review(token, response);
            return;
        }
        let editor = &mut self.state.settings.custom;
        let error = match (operation, response) {
            (
                WorkbenchOperation::DecodeTemplateImport(_),
                Ok(ResponsePayload::WidgetTemplate(template)),
            ) => {
                let library = &editor.library;
                if library
                    .templates
                    .iter()
                    .any(|existing| existing.id == template.id)
                {
                    format!("Template '{}' already exists.", template.id)
                } else {
                    let revision = library.revision;
                    let mut templates = library.templates.clone();
                    templates.push(template);
                    self.request_workbench_as(
                        id,
                        WorkbenchOperation::CommitTemplateImport(token),
                        ClientMessage::UpdateWidgetTemplates {
                            revision,
                            templates,
                        },
                    );
                    return;
                }
            }
            (
                operation @ WorkbenchOperation::CommitTemplateImport(_),
                Ok(
                    payload @ (ResponsePayload::WidgetLibrary(_)
                    | ResponsePayload::WidgetLibraryConflict(_)),
                ),
            ) => {
                editor.finish_template_import(token);
                self.widget_editor_response(id, true, operation, payload);
                return;
            }
            (_, Err(error)) => error,
            _ => "Unexpected reply while importing a widget template.".into(),
        };
        editor.finish_template_import(token);
        self.state.settings.error = Some(error);
    }

    fn workspace_sharing_response(
        &mut self,
        settings: bool,
        operation: WorkbenchOperation,
        response: ResponsePayload,
    ) {
        match response {
            ResponsePayload::WorkspaceImportPreview(preview)
                if settings && matches!(operation, WorkbenchOperation::ImportPreview(_)) =>
            {
                let result = import_review::project(
                    format!(
                        "{} · Assignments {} · Widgets {} · Templates {}",
                        preview.proposed.name,
                        preview.proposed.assignments.len(),
                        preview.proposed.widgets.len(),
                        preview.proposed.templates.len()
                    ),
                    Some(&preview.current),
                    &preview.proposed,
                );
                let editor = &mut self.state.settings.custom;
                editor.show_import_review(result);
                editor.import = Some(preview);
            }
            ResponsePayload::WorkspaceCreationPreview(preview)
                if settings && matches!(operation, WorkbenchOperation::ImportPreview(_)) =>
            {
                let result = import_review::project(
                    format!(
                        "Create {} in {}",
                        preview.incoming.name,
                        preview.root_dir.display()
                    ),
                    None,
                    &preview.incoming,
                );
                let editor = &mut self.state.settings.custom;
                editor.set_import_review_destination(format!(
                    "New workspace · {}",
                    preview.root_dir.display()
                ));
                editor.show_import_review(result);
                editor.creation = Some(preview);
            }
            ResponsePayload::WorkbenchCreated(workspace)
                if matches!(operation, WorkbenchOperation::ImportCreation { .. }) =>
            {
                self.register_imported_workspace(workspace, true);
            }
            ResponsePayload::WorkbenchToml(text) => {
                if let WorkbenchOperation::Export(path) = operation {
                    match daedalus_ui::local_document::write_text(&path, &text) {
                        Ok(()) => self.show_toast(format!("Exported {}", path.display()), false),
                        Err(error) if settings => {
                            self.state.settings.error = Some(error.to_string())
                        }
                        Err(error) => self.show_toast(error.to_string(), true),
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn register_imported_workspace(&mut self, workspace: WorkspaceInfo, select: bool) {
        let id = workspace.id;
        self.project_setups.absorb(std::slice::from_ref(&workspace));
        self.state.upsert_workspace(workspace);
        if select {
            self.state.select_workspace(id);
            self.state.settings.open = false;
            self.ensure_active_workspace_panes();
        }
        self.schedule_resize_flush();
        self.request_redraw();
    }

    pub(super) fn register_widget_runner(&mut self, pane: PaneSummary) {
        let pane_id = pane.id;
        if !self.state.panes.contains_key(&pane_id) {
            self.state.register_pane_preserving_tab(pane);
            self.send_command(UiCommand::RequestSnapshot { pane_id });
        }
        self.schedule_resize_flush();
        self.request_redraw();
    }

    fn show_widget_action(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        operation: WorkbenchOperation,
        action: WidgetActionResult,
    ) {
        match action {
            WidgetActionResult::RunnerStarted(pane) => {
                let pane_id = pane.id;
                let role = pane.role;
                self.register_widget_runner(pane);
                if matches!(operation, WorkbenchOperation::WidgetAction { .. }) {
                    self.state.select_session(id, role, pane_id);
                    self.state.settings.open = false;
                } else {
                    self.state.select_role_pane(id, role, pane_id);
                }
                self.show_toast("Runner started", false);
            }
            WidgetActionResult::Pane(pane) => {
                if let Some(role) = self.state.panes.get(&pane).map(|state| state.summary.role) {
                    self.state.select_session(id, role, pane);
                    self.state.settings.open = false;
                }
            }
            WidgetActionResult::OpenUrl(url) => {
                if let Err(error) =
                    daedalus_ui::links::open_link(&daedalus_ui::links::DetectedLink::Url(url), None)
                {
                    self.show_toast(error.to_string(), true);
                }
            }
            WidgetActionResult::Output(result) => {
                if let WorkbenchOperation::WidgetButton {
                    widget,
                    revision,
                    element,
                    ..
                } = &operation
                {
                    let matching_widget = self
                        .state
                        .workbench
                        .as_ref()
                        .filter(|(workspace, state)| {
                            *workspace == id && state.revision == *revision
                        })
                        .and_then(|(_, state)| {
                            let index = state
                                .document
                                .widgets
                                .iter()
                                .position(|item| item.id == *widget)?;
                            Some((state, index))
                        });
                    if !result.details.is_empty()
                        && !self.state.settings.open
                        && let Some((state, index)) = matching_widget
                    {
                        let state = state.clone();
                        let origin = self.state.widget_action_origin(index, *element);
                        self.state.close_search();
                        self.state.action_palette.close();
                        self.state.picker.close();
                        self.state
                            .settings
                            .open_widget_output(id, state, index, result);
                        self.state.settings.output_opener =
                            origin.map(daedalus_ui::state::OutputOpener::Widget);
                        return;
                    }
                    self.state.show_widget_outcome(&result);
                    return;
                }
                if settings
                    && self.state.settings.is_custom_page()
                    && let WorkbenchOperation::WidgetAction {
                        widget,
                        detail_session,
                        ..
                    } = operation
                    && self
                        .state
                        .settings
                        .custom
                        .matches_detail_session(&widget, detail_session)
                {
                    self.state.settings.show_inline_widget_output(result);
                }
            }
        }
    }
}
