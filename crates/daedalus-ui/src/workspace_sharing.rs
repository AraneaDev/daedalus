use super::DaedalusApp;
use daedalus_proto::workbench::WidgetSnapshot;
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use daedalus_ui::bridge::{UiCommand, WorkbenchOperation};
use daedalus_ui::layout::footer::widget_footer_action;
use daedalus_ui::state::ConnectionState;
use daedalus_ui::widget_editor::WidgetSaveOutcome;
use std::time::{Duration, Instant};

mod import_review;
mod layout_saves;
pub(super) use layout_saves::LayoutSave;
mod replies;
mod snapshot;

fn widget_readings_match_revision(results: &[WidgetSnapshot], revision: u64) -> bool {
    results.iter().all(|reading| {
        reading
            .workbench_revision
            .is_none_or(|origin| origin == revision)
    })
}

impl DaedalusApp {
    pub(super) fn request_workbench(&mut self, id: WorkspaceId, request: ClientMessage) {
        if matches!(request, ClientMessage::ListWidgetTemplates) {
            let token = self.state.settings.start_template_read();
            if !self.request_workbench_as(id, WorkbenchOperation::TemplateRead(token), request) {
                self.state.settings.finish_template_read(
                    token,
                    Err("Reconnect to the daemon to load templates.".into()),
                );
            }
        } else {
            self.request_workbench_as(id, WorkbenchOperation::Read, request);
        }
    }

    pub(super) fn request_workbench_as(
        &mut self,
        id: WorkspaceId,
        mut operation: WorkbenchOperation,
        request: ClientMessage,
    ) -> bool {
        let widget_action = matches!(
            operation,
            WorkbenchOperation::WidgetAction { .. } | WorkbenchOperation::WidgetButton { .. }
        );
        if widget_action && self.state.pending_widget_actions.contains_key(&id) {
            return false;
        }
        if let WorkbenchOperation::WidgetAction { navigation, .. }
        | WorkbenchOperation::WidgetButton { navigation, .. }
        | WorkbenchOperation::ImportCreation { navigation, .. } = &mut operation
        {
            *navigation = self.state.advance_terminal_navigation();
        }
        let widget_test = match operation {
            WorkbenchOperation::WidgetPreview(token) => Some(token),
            _ => None,
        };
        let creation = match operation {
            WorkbenchOperation::ImportCreation { token, .. } => Some(token),
            _ => None,
        };
        let report_refresh = match operation {
            WorkbenchOperation::WidgetRefresh { token, .. } => Some(token),
            _ => None,
        };
        let template_import = operation.template_import_token();
        let widget_save = operation.widget_save_token();
        let template_write = matches!(operation, WorkbenchOperation::TemplateWrite(_));
        let pending = widget_action.then(|| operation.clone());
        let queued = self.send_command(UiCommand::Workbench {
            workspace_id: id,
            operation,
            request: Box::new(request),
        });
        if queued && let Some(pending) = pending {
            self.state.pending_widget_actions.insert(id, pending);
            self.request_redraw();
        }
        if !queued && self.state.settings.widget_workspace == Some(id) {
            if let Some(token) = report_refresh {
                self.state.settings.retire_widget_refresh(id, token);
                self.state.settings.custom.finish_report_refresh(
                    token,
                    Err("Reconnect to refresh the widget result.".into()),
                );
                return false;
            }
            if let Some(token) = widget_test {
                self.state.settings.custom.finish_widget_test(token);
            }
            if let Some(token) = creation {
                self.state.settings.custom.finish_import_review(token);
            }
            if let Some(token) = widget_save {
                self.state.settings.custom.cancel_widget_save(Some(token));
            }
            if let Some(token) = template_import {
                self.state.settings.custom.finish_template_import(token);
            }
            if template_write {
                self.state.settings.interrupt_template_write();
            }
            self.state
                .settings
                .show_error("Reconnect to the daemon to configure widgets.");
        }
        queued
    }

    pub(super) fn prepare_workbench_settings(&mut self, id: WorkspaceId) {
        self.state.settings.custom_supported = self.state.daemon_features.workbench;
        if !self.state.daemon_features.workbench {
            return;
        }
        if let Some((_, state)) = self
            .state
            .workbench
            .as_ref()
            .filter(|(workspace, _)| *workspace == id)
        {
            self.state.settings.custom.accept_snapshot(state.clone());
            self.state
                .settings
                .receive_workspace_settings(&state.document);
        }
        self.request_workbench(id, ClientMessage::GetWorkbench { workspace_id: id });
        self.request_workbench(id, ClientMessage::ListWidgetTemplates);
    }

    pub(super) fn poll_workbench(&mut self) {
        if !self.state.daemon_features.workbench
            || self.state.connection != ConnectionState::Connected
        {
            self.widget_refresh_at = None;
            return;
        }
        let Some(id) = self.state.active_workspace_id else {
            self.widget_refresh_at = None;
            return;
        };
        let now = Instant::now();
        self.prepare_active_workbench_layout();
        if self.watched_workbench != Some(id) {
            self.watched_workbench = Some(id);
            self.state.workbench = None;
            self.state.widget_results.clear();
            self.state.workbench_repo_update = false;
            self.request_workbench(id, ClientMessage::WatchWorkbench { workspace_id: id });
        }
        if self.widget_refresh_at.is_none_or(|at| now >= at) {
            self.widget_refresh_at = Some(now + Duration::from_secs(3));
            self.request_workbench(id, ClientMessage::CheckWorkspaceRepo { workspace_id: id });
            self.request_widget_readings(id);
        }
    }

    fn request_widget_readings(&mut self, id: WorkspaceId) {
        let Some((_, state)) = self.state.workbench.as_ref().filter(|(workspace, state)| {
            *workspace == id && state.revision > 0 && !state.document.widgets.is_empty()
        }) else {
            return;
        };
        self.request_workbench_as(
            id,
            WorkbenchOperation::WidgetRead {
                revision: state.revision,
                navigation: self.state.terminal_navigation(),
            },
            ClientMessage::GetWidgetResults {
                workspace_id: id,
                refresh: None,
            },
        );
    }

    pub(super) fn workbench_response(
        &mut self,
        id: WorkspaceId,
        operation: WorkbenchOperation,
        response: Result<ResponsePayload, String>,
    ) {
        if self.state.pending_widget_actions.get(&id) == Some(&operation) {
            self.state.pending_widget_actions.remove(&id);
            self.request_redraw();
        }
        if let WorkbenchOperation::StatusEdit(token) = operation {
            self.state.settings.finish_status_update(
                id,
                token,
                self.state.active_workspace_id,
                response,
            );
            self.request_redraw();
            return;
        }
        let settings = self.state.settings.open && self.state.settings.widget_workspace == Some(id);
        if let WorkbenchOperation::WidgetRefresh { revision, token } = operation {
            self.widget_report_refresh_response(id, revision, token, settings, response);
            return;
        }
        if let Some(token) = operation.template_import_token()
            && (!settings || !self.state.settings.custom.matches_template_import(token))
        {
            return;
        }
        let applies = match operation {
            WorkbenchOperation::WidgetButton { navigation, .. } => {
                self.state.launch_selection_is_current(id, navigation)
                    && !self.state.has_input_overlay()
                    && !daedalus_ui::agent_board::is_visible(&self.state)
            }
            WorkbenchOperation::WidgetAction {
                ref widget,
                detail_session,
                navigation,
                ..
            } => {
                self.state.launch_selection_is_current(id, navigation)
                    && settings
                    && self.state.active_overlay()
                        == Some(daedalus_ui::state::ActiveOverlay::Settings)
                    && self.state.settings.is_custom_page()
                    && self
                        .state
                        .settings
                        .custom
                        .matches_detail_session(widget, detail_session)
            }
            WorkbenchOperation::WidgetPreview(token) => {
                settings && self.state.settings.custom.finish_widget_test(token)
            }
            WorkbenchOperation::ImportPreview(token) => {
                settings && self.state.settings.custom.finish_import_review(token)
            }
            WorkbenchOperation::ImportCreation { token, navigation } => {
                let review_matched =
                    settings && self.state.settings.custom.finish_import_review(token);
                review_matched
                    && self.state.active_overlay()
                        == Some(daedalus_ui::state::ActiveOverlay::Settings)
                    && self.state.settings.is_custom_page()
                    && self.state.launch_selection_is_current(id, navigation)
            }
            _ => true,
        };
        if !applies {
            match (operation, response) {
                (
                    WorkbenchOperation::WidgetAction { .. }
                    | WorkbenchOperation::WidgetButton { .. },
                    Ok(ResponsePayload::WidgetAction(
                        daedalus_proto::workbench::WidgetActionResult::RunnerStarted(pane),
                    )),
                ) => self.register_widget_runner(pane),
                (
                    WorkbenchOperation::ImportCreation { .. },
                    Ok(ResponsePayload::WorkbenchCreated(workspace)),
                ) => self.register_imported_workspace(workspace, false),
                _ => {}
            }
            return;
        }
        if matches!(operation, WorkbenchOperation::Migration) {
            self.seeding_workbench.remove(&id);
        }
        let previous: Vec<_> = if settings {
            self.state.settings.control_order().collect()
        } else {
            Vec::new()
        };
        if let Some(token) = operation.widget_save_token() {
            self.widget_save_response(id, settings, token, response);
        } else if let WorkbenchOperation::TemplateRead(token) = operation {
            if settings {
                let result = response.and_then(|payload| match payload {
                    ResponsePayload::WidgetLibrary(library) => Ok(library),
                    _ => Err("Unexpected reply while loading templates.".into()),
                });
                self.state.settings.finish_template_read(token, result);
            }
        } else if let WorkbenchOperation::TemplateWrite(token) = operation {
            if settings {
                self.state.settings.finish_template_write(token, response);
            }
        } else if let Some(token) = operation.template_import_token() {
            self.widget_template_import_response(id, operation, token, response);
        } else if let WorkbenchOperation::Layout(token) = operation {
            self.layout_save_response(id, token, response);
        } else if let WorkbenchOperation::WorkspaceSettings(token) = operation {
            self.workspace_details_response(id, token, response);
        } else if let WorkbenchOperation::PaneWidgets(token) = operation {
            self.pane_widgets_response(id, token, response);
        } else {
            match response {
                Ok(ResponsePayload::Workbench(state)) => {
                    self.load_workbench(id, state);
                    if settings {
                        self.finish_workbench_operation(operation);
                    }
                }
                Ok(ResponsePayload::WorkbenchConflict(state)) => {
                    self.load_workbench(id, state);
                    let message =
                        "The workspace changed. Review the latest settings and try again.";
                    if settings {
                        self.state.settings.show_error(message);
                    } else if !matches!(operation, WorkbenchOperation::Migration) {
                        self.show_toast(message, true);
                    }
                }
                Ok(response) => {
                    self.workbench_auxiliary_response(id, settings, operation, response)
                }
                Err(error) if settings => self.state.settings.show_error(error),
                Err(error) => self.show_toast(error, true),
            }
        }
        if settings && self.state.settings.open {
            self.state.settings.reconcile_controls(&previous);
        }
        self.request_redraw();
    }

    fn widget_report_refresh_response(
        &mut self,
        id: WorkspaceId,
        revision: u64,
        token: uuid::Uuid,
        settings: bool,
        response: Result<ResponsePayload, String>,
    ) {
        if !self.state.settings.retire_widget_refresh(id, token) {
            return;
        }
        let current = settings
            && self.state.active_workspace_id == Some(id)
            && self.state.settings.is_custom_page()
            && self.state.settings.custom.matches_report_refresh(token);
        let fresh = self.state.active_workspace_id == Some(id)
            && !self.workbench_snapshot_is_stale(id, revision, false)
            && (!settings || !self.workbench_snapshot_is_stale(id, revision, true));
        let outcome = match response {
            Ok(ResponsePayload::WidgetResults(results))
                if fresh && widget_readings_match_revision(&results, revision) =>
            {
                let selected = current
                    .then(|| self.state.settings.custom.selected())
                    .flatten()
                    .and_then(|widget| results.iter().find(|snapshot| snapshot.id == widget.id))
                    .map(|snapshot| snapshot.result.clone());
                self.state.widget_results = results;
                if let Some(result) = selected {
                    let settings = &mut self.state.settings;
                    let previous = settings.control_order().collect::<Vec<_>>();
                    settings.accept_widget_report_refresh(result);
                    settings.reconcile_controls(&previous);
                    Ok(())
                } else {
                    Err("The widget returned no result. Refresh again to retry.".into())
                }
            }
            Ok(ResponsePayload::WidgetResults(_)) => {
                Err("Widget settings changed. Refresh again.".into())
            }
            _ if !fresh => Err("Widget settings changed. Refresh again.".into()),
            Err(error) => Err(error),
            Ok(_) => Err("Unexpected widget refresh response.".into()),
        };
        if current {
            self.state
                .settings
                .custom
                .finish_report_refresh(token, outcome);
        }
        if current || fresh {
            self.request_redraw();
        }
    }

    fn finish_workbench_operation(&mut self, operation: WorkbenchOperation) {
        let editor = &mut self.state.settings.custom;
        match operation {
            WorkbenchOperation::Import if editor.sharing.active => {
                editor.clear_import_review();
            }
            _ => {}
        }
    }

    fn widget_save_response(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        token: uuid::Uuid,
        response: Result<ResponsePayload, String>,
    ) {
        let changed = "The workspace changed. Review the current widget before saving again.";
        let error = match response {
            Ok(ResponsePayload::Workbench(accepted)) => {
                self.load_workbench(id, accepted.clone());
                if !settings {
                    return;
                }
                let editor = &mut self.state.settings.custom;
                match editor.finish_widget_save(token, &accepted) {
                    Some(WidgetSaveOutcome::Closed(Some(index))) => {
                        self.state
                            .settings
                            .set_focus(daedalus_ui::settings::Control::SelectWidget(index));
                    }
                    Some(WidgetSaveOutcome::Changed) => self.show_widget_save_error(changed),
                    Some(WidgetSaveOutcome::Retained | WidgetSaveOutcome::Closed(None)) | None => {}
                }
                return;
            }
            Ok(ResponsePayload::WorkbenchConflict(state)) => {
                self.load_workbench(id, state);
                changed.into()
            }
            Ok(_) => "The daemon returned an unexpected widget save reply.".into(),
            Err(error) => error,
        };
        if settings && self.state.settings.custom.cancel_widget_save(Some(token)) {
            self.show_widget_save_error(&error);
        }
    }

    fn show_widget_save_error(&mut self, message: &str) {
        use daedalus_ui::settings::Control;
        let settings = &mut self.state.settings;
        if let Some(hint) = settings.widget_recovery_hint() {
            settings.show_error(hint);
            if settings.focus == Control::CustomSave {
                settings.set_focus(Control::CustomReloadDefinition);
            }
        } else {
            settings.show_error(message);
        }
    }

    fn workspace_details_response(
        &mut self,
        id: WorkspaceId,
        token: u64,
        response: Result<ResponsePayload, String>,
    ) {
        if !self
            .state
            .settings
            .finish_workspace_settings_save(id, token)
        {
            return;
        }
        let current = self.state.settings.open
            && self.state.settings.widget_workspace == Some(id)
            && self.state.active_workspace_id == Some(id);
        match response {
            Ok(ResponsePayload::Workbench(state)) => {
                self.load_workbench(id, state);
                if current
                    && let Some((_, state)) = self
                        .state
                        .workbench
                        .as_ref()
                        .filter(|(owner, _)| *owner == id)
                {
                    self.state
                        .settings
                        .confirm_workspace_settings_save(&state.document);
                }
            }
            Ok(ResponsePayload::WorkbenchConflict(state)) => {
                if current {
                    self.state.settings.workspace_settings_conflict();
                }
                self.load_workbench(id, state);
            }
            Err(error) if current => self.state.settings.show_error(error),
            Ok(_) if current => {
                self.state
                    .settings
                    .show_error("Unexpected workspace settings reply.");
            }
            _ => {}
        }
    }

    fn pane_widgets_response(
        &mut self,
        id: WorkspaceId,
        token: u64,
        response: Result<ResponsePayload, String>,
    ) {
        if !self.state.settings.finish_pane_widget_save(id, token) {
            return;
        }
        match response {
            Ok(ResponsePayload::Workbench(state)) => {
                self.load_workbench(id, state);
                let widgets = self
                    .state
                    .workspace_widgets
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                self.state.settings.reset_pane_widget_draft(widgets);
                self.state.settings.widgets_saved = true;
            }
            Ok(ResponsePayload::WorkbenchConflict(state)) => {
                self.load_workbench(id, state);
                self.state.settings.show_error(
                    "Workspace settings changed during the save. Try again to check your draft against the saved values.",
                );
            }
            Err(error) => self.state.settings.show_error(error),
            Ok(_) => self
                .state
                .settings
                .show_error("Unexpected widget settings reply."),
        }
    }

    pub(super) fn activate_widget(&mut self, index: Option<usize>) {
        self.activate_widget_at(index, None);
    }

    pub(super) fn activate_widget_element(&mut self, widget: usize, element: usize) {
        self.activate_widget_at(Some(widget), Some(element));
    }

    fn activate_widget_at(&mut self, index: Option<usize>, element: Option<usize>) {
        let button = index.and_then(|index| {
            let (id, state) = self.state.workbench.as_ref()?;
            if self.state.active_workspace_id != Some(*id) || state.revision == 0 {
                return None;
            }
            let widget = state
                .document
                .widgets
                .get(index)
                .filter(|widget| widget.pinned)?;
            let definition = state.document.widget_definition(widget)?;
            let (_, action_id) = widget_footer_action(definition, element)?;
            let action = action_id.map(str::to_owned);
            Some((*id, state.revision, widget.id.clone(), action))
        });
        let Some((id, revision, widget, action)) = button else {
            self.open_widget_details(index);
            return;
        };
        if self.state.widget_actions_pending() {
            return;
        }
        let (cols, rows) = self.launch_pane_size();
        if self.state.connection != ConnectionState::Connected
            || !self.request_workbench_as(
                id,
                WorkbenchOperation::WidgetButton {
                    widget: widget.clone(),
                    revision,
                    navigation: 0,
                    element,
                },
                ClientMessage::ActivateWidget {
                    workspace_id: id,
                    widget,
                    revision,
                    action,
                    cols,
                    rows,
                },
            )
        {
            self.show_toast("Reconnect to run widget actions.", true);
        }
    }

    pub(super) fn open_widget_details(&mut self, index: Option<usize>) {
        self.open_workspace_settings();
        if !self.state.settings.open {
            return;
        }
        self.state.settings.open_custom_page();
        self.state.settings.focus = daedalus_ui::settings::Control::CustomNew;
        if let Some((workspace, state)) = &self.state.workbench
            && self.state.active_workspace_id == Some(*workspace)
            && (index.is_none()
                || index.is_some_and(|index| {
                    state
                        .document
                        .widgets
                        .get(index)
                        .is_some_and(|widget| widget.pinned)
                }))
        {
            self.state.settings.output_opener =
                Some(daedalus_ui::state::OutputOpener::WidgetDetails {
                    workspace: *workspace,
                    widget: index.map(|index| state.document.widgets[index].id.clone()),
                });
        }
        if let Some(index) = index {
            self.show_widget_details(index);
        }
        self.request_redraw();
    }

    pub(super) fn show_widget_details(&mut self, index: usize) {
        if self.state.settings.open_widget_report(index) {
            self.state.settings.custom.preview =
                self.state.settings.custom.selected().and_then(|widget| {
                    self.state
                        .widget_results
                        .iter()
                        .find(|snapshot| snapshot.id == widget.id)
                        .map(|snapshot| snapshot.result.clone())
                });
        }
    }
}
