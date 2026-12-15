use super::DaedalusApp;
use daedalus_proto::workbench::WidgetSnapshot;
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use daedalus_ui::bridge::{UiCommand, WorkbenchOperation};
use daedalus_ui::state::ConnectionState;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

mod import_review;
mod layout_saves;
use layout_saves::LayoutSave;
mod replies;
mod settings_replies;
mod sharing;
mod snapshot;

/// Desktop-side bookkeeping for the daemon workbench of each workspace.
#[derive(Default)]
pub(super) struct WorkbenchSync {
    pub(super) watched_workbench: Option<WorkspaceId>,
    pub(super) layout_saves: HashMap<WorkspaceId, LayoutSave>,
    pub(super) layout_workspace: Option<WorkspaceId>,
    pub(super) seeding_workbench: HashSet<WorkspaceId>,
    pub(super) widget_refresh_at: Option<Instant>,
}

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
            self.workbench_sync.widget_refresh_at = None;
            return;
        }
        let Some(id) = self.state.active_workspace_id else {
            self.workbench_sync.widget_refresh_at = None;
            return;
        };
        let now = Instant::now();
        self.prepare_active_workbench_layout();
        if self.workbench_sync.watched_workbench != Some(id) {
            self.workbench_sync.watched_workbench = Some(id);
            let focused = self.state.focused_pane_id();
            self.state.workbench = None;
            self.state.restore_panel_focus(focused);
            self.state.widget_results.clear();
            self.state.workbench_repo_update = false;
            self.request_workbench(id, ClientMessage::WatchWorkbench { workspace_id: id });
        }
        if self
            .workbench_sync
            .widget_refresh_at
            .is_none_or(|at| now >= at)
        {
            self.workbench_sync.widget_refresh_at = Some(now + Duration::from_secs(3));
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
        if !self.workbench_reply_applies(id, &operation, settings) {
            self.absorb_stale_workbench_reply(operation, response);
            return;
        }
        if matches!(operation, WorkbenchOperation::Migration) {
            self.workbench_sync.seeding_workbench.remove(&id);
        }
        let previous: Vec<_> = if settings {
            self.state.settings.control_order().collect()
        } else {
            Vec::new()
        };
        self.route_workbench_reply(id, settings, operation, response);
        if settings && self.state.settings.open {
            self.state.settings.reconcile_controls(&previous);
        }
        self.request_redraw();
    }

    /// Whether a reply still belongs to the view that sent its request.
    ///
    /// Needs `&mut self` because a matching widget test or import review
    /// consumes its token, exactly as the reply handling always has.
    pub(super) fn workbench_reply_applies(
        &mut self,
        id: WorkspaceId,
        operation: &WorkbenchOperation,
        settings: bool,
    ) -> bool {
        match operation {
            WorkbenchOperation::WidgetButton { navigation, .. } => {
                self.state.launch_selection_is_current(id, *navigation)
                    && !self.state.has_input_overlay()
                    && !daedalus_ui::agent_board::is_visible(&self.state)
            }
            WorkbenchOperation::WidgetAction {
                widget,
                detail_session,
                navigation,
                ..
            } => {
                self.state.launch_selection_is_current(id, *navigation)
                    && settings
                    && self.state.active_overlay()
                        == Some(daedalus_ui::state::ActiveOverlay::Settings)
                    && self.state.settings.is_custom_page()
                    && self
                        .state
                        .settings
                        .custom
                        .matches_detail_session(widget, *detail_session)
            }
            WorkbenchOperation::WidgetPreview(token) => {
                settings && self.state.settings.custom.finish_widget_test(*token)
            }
            WorkbenchOperation::ImportPreview(token) => {
                settings && self.state.settings.custom.finish_import_review(*token)
            }
            WorkbenchOperation::ImportCreation { token, navigation } => {
                let review_matched =
                    settings && self.state.settings.custom.finish_import_review(*token);
                review_matched
                    && self.state.active_overlay()
                        == Some(daedalus_ui::state::ActiveOverlay::Settings)
                    && self.state.settings.is_custom_page()
                    && self.state.launch_selection_is_current(id, *navigation)
            }
            _ => true,
        }
    }

    /// Keeps what a late reply already created on the daemon: a started
    /// runner or a created workspace. Everything else in it is dropped.
    fn absorb_stale_workbench_reply(
        &mut self,
        operation: WorkbenchOperation,
        response: Result<ResponsePayload, String>,
    ) {
        match (operation, response) {
            (
                WorkbenchOperation::WidgetAction { .. } | WorkbenchOperation::WidgetButton { .. },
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
    }

    fn route_workbench_reply(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        operation: WorkbenchOperation,
        response: Result<ResponsePayload, String>,
    ) {
        match operation {
            WorkbenchOperation::WidgetEdit(token)
            | WorkbenchOperation::WidgetMutation {
                save_draft: Some(token),
                ..
            } => self.widget_save_response(id, settings, token, response),
            WorkbenchOperation::TemplateRead(token) => {
                if settings {
                    let result = response.and_then(|payload| match payload {
                        ResponsePayload::WidgetLibrary(library) => Ok(library),
                        _ => Err("Unexpected reply while loading templates.".into()),
                    });
                    self.state.settings.finish_template_read(token, result);
                }
            }
            WorkbenchOperation::TemplateWrite(token) => {
                if settings {
                    self.state.settings.finish_template_write(token, response);
                }
            }
            WorkbenchOperation::DecodeTemplateImport(token)
            | WorkbenchOperation::ReviewTemplateImport(token)
            | WorkbenchOperation::CommitTemplateImport(token) => {
                self.widget_template_import_response(id, operation, token, response);
            }
            WorkbenchOperation::Layout(token) => self.layout_save_response(id, token, response),
            WorkbenchOperation::WorkspaceSettings(token) => {
                self.workspace_details_response(id, token, response);
            }
            WorkbenchOperation::PaneWidgets(token) => {
                self.pane_widgets_response(id, token, response);
            }
            _ => self.workbench_state_response(id, settings, operation, response),
        }
    }

    /// Replies that carry the workbench itself, a conflict, or an auxiliary
    /// payload such as a repository check, sharing preview or widget action.
    fn workbench_state_response(
        &mut self,
        id: WorkspaceId,
        settings: bool,
        operation: WorkbenchOperation,
        response: Result<ResponsePayload, String>,
    ) {
        match response {
            Ok(ResponsePayload::Workbench(state)) => {
                self.load_workbench(id, state);
                if settings {
                    self.finish_workbench_operation(operation);
                }
            }
            Ok(ResponsePayload::WorkbenchConflict(state)) => {
                self.load_workbench(id, state);
                let message = "The workspace changed. Review the latest settings and try again.";
                if settings {
                    self.state.settings.show_error(message);
                } else if !matches!(operation, WorkbenchOperation::Migration) {
                    self.show_toast(message, true);
                }
            }
            Ok(response) => self.workbench_auxiliary_response(id, settings, operation, response),
            Err(error) if settings => self.state.settings.show_error(error),
            Err(error) => self.show_toast(error, true),
        }
    }
}
