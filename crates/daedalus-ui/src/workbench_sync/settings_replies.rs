use super::{DaedalusApp, widget_readings_match_revision};
use daedalus_proto::{ResponsePayload, WorkspaceId};
use daedalus_ui::bridge::WorkbenchOperation;
use daedalus_ui::widget_editor::WidgetSaveOutcome;

impl DaedalusApp {
    pub(super) fn widget_report_refresh_response(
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

    pub(super) fn finish_workbench_operation(&mut self, operation: WorkbenchOperation) {
        let editor = &mut self.state.settings.custom;
        match operation {
            WorkbenchOperation::Import if editor.sharing.active => {
                editor.clear_import_review();
            }
            _ => {}
        }
    }

    pub(super) fn widget_save_response(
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

    pub(super) fn workspace_details_response(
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

    pub(super) fn pane_widgets_response(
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
                self.state.settings.mark_pane_widgets_saved(widgets);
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
}
