use super::super::DaedalusApp;
use daedalus_proto::{ProjectSetupBaseline, WorkspaceId};
use daedalus_ui::{
    assignments::Assignment,
    bridge::{PresetLaunchResult, SettingsPresetLaunch, UiCommand},
};

impl DaedalusApp {
    pub(crate) fn workspace_settings_saved(
        &mut self,
        workspace: WorkspaceId,
        request_id: u64,
        result: Result<(), String>,
    ) {
        let Some(launch) = self
            .state
            .settings
            .finish_save(workspace, request_id, result.is_ok())
        else {
            return;
        };
        match result {
            Ok(()) => self.complete_workspace_settings_save(workspace, launch),
            Err(message) => self.state.settings.show_error(message),
        }
        self.request_redraw();
    }

    pub(crate) fn workspace_presets_launched(
        &mut self,
        workspace: WorkspaceId,
        request: u64,
        result: PresetLaunchResult,
    ) {
        let settings = &mut self.state.settings;
        let background_error = if settings.open {
            None
        } else {
            match &result {
                Ok(failures) if !failures.is_empty() => Some(format!(
                    "Could not start {}.",
                    failures
                        .iter()
                        .map(|(entry, _)| entry.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                Err(message) => Some(message.clone()),
                _ => None,
            }
        };
        if settings.finish_preset_launch(workspace, request, result) {
            if let Some(message) = background_error {
                self.show_toast(message, true);
            }
            self.request_redraw();
        }
    }

    pub(super) fn complete_workspace_settings_save(
        &mut self,
        workspace: WorkspaceId,
        launch: Vec<Assignment>,
    ) {
        self.refresh_workspace_setup(workspace);
        if launch.is_empty() {
            self.state.settings.confirm_preset_save();
        } else {
            self.launch_workspace_presets(workspace, launch, None);
        }
    }

    pub(super) fn retry_workspace_presets(&mut self) {
        let settings = &self.state.settings;
        let Some(workspace) = settings
            .widget_workspace
            .or(self.state.active_workspace_id)
            .filter(|workspace| {
                Some(*workspace) == self.state.active_workspace_id
                    && settings.open
                    && settings.is_assignments_page()
            })
        else {
            return;
        };
        let failed = settings.failed_presets();
        if failed.is_empty() {
            return;
        }
        let expected = settings.setup_baseline.clone();
        if !self.project_setups.daemon_backed() {
            match self.project_setups.settings_draft(workspace, Vec::new()) {
                Ok((_, current)) if current == expected => {}
                Ok(_) => {
                    self.state.settings.clear_preset_retry(
                        "Launch presets changed. Reopen Settings to review the saved presets."
                            .into(),
                    );
                    return;
                }
                Err(message) => {
                    self.state.settings.show_error(message);
                    return;
                }
            }
        }
        self.launch_workspace_presets(workspace, failed, Some(expected));
    }

    fn launch_workspace_presets(
        &mut self,
        workspace_id: WorkspaceId,
        assignments: Vec<Assignment>,
        retry: Option<ProjectSetupBaseline>,
    ) {
        let request_id = self.state.settings.start_preset_launch(workspace_id);
        let request = SettingsPresetLaunch {
            workspace_id,
            request_id,
            assignments: assignments.clone(),
            retry,
            size: self.launch_pane_size(),
            navigation: self.state.advance_terminal_navigation(),
        };
        if !self.send_command(UiCommand::LaunchSettingsPresets(request)) {
            let failures = assignments
                .into_iter()
                .map(|assignment| (assignment, "Reconnect to start this terminal.".into()))
                .collect();
            self.workspace_presets_launched(workspace_id, request_id, Ok(failures));
        }
    }
}
