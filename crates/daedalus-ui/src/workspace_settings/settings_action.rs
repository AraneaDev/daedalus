use super::super::DaedalusApp;
use daedalus_proto::{ClientMessage, PaneId, PaneRole, WorkspaceId, workbench::WidgetTemplate};
use daedalus_ui::{
    assignments::Assignment,
    bridge::{AssignmentLaunch, UiCommand, WorkbenchOperation},
    settings::{TerminalLaunchMode, TerminalLaunchOptions},
    state::ConnectionState,
};
use uuid::Uuid;

impl DaedalusApp {
    pub(super) fn launch_terminal(
        &mut self,
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        navigation: u64,
        options: TerminalLaunchOptions,
        assignment: Option<Assignment>,
    ) {
        if let Err(error) = self.validate_launch(workspace, mode, navigation, assignment.as_ref()) {
            self.state.settings.show_error(error);
        } else {
            let ticket = Uuid::new_v4();
            let size = self.terminal_pane_size(mode.role());
            let navigation = self.state.advance_terminal_navigation();
            let command = self.build_launch_command(
                workspace, mode, options, assignment, ticket, size, navigation,
            );
            if self.send_command(command) {
                self.state
                    .settings
                    .start_terminal_launch(ticket, navigation);
            } else {
                self.state
                    .settings
                    .show_error("Reconnect to launch the terminal.");
            }
        }
        self.request_redraw();
    }

    fn validate_launch(
        &self,
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        navigation: u64,
        assignment: Option<&Assignment>,
    ) -> Result<(), String> {
        let replace = mode.replaced_pane();
        let allowed = self.state.settings.open
            && self.state.connection == ConnectionState::Connected
            && self.state.active_workspace_id == Some(workspace)
            && replace.is_none_or(|pane| {
                self.agent_replacement_target_is_current(workspace, pane, navigation)
                    && self.state.pane_id_for_role(PaneRole::Agent) == Some(pane)
            });
        if !allowed {
            Err("The workspace or terminal changed. Reopen the launch form.".into())
        } else if let Some(assignment) = assignment {
            match self.project_setups.load(workspace) {
                Ok(current) if current.contains(assignment) => Ok(()),
                Ok(_) => Err("This saved assignment changed. Reopen the launch form.".into()),
                Err(error) => Err(error),
            }
        } else {
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_launch_command(
        &self,
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        options: TerminalLaunchOptions,
        assignment: Option<Assignment>,
        ticket: Uuid,
        (cols, rows): (u16, u16),
        navigation: u64,
    ) -> UiCommand {
        let role = mode.role();
        if let Some(assignment) =
            assignment.filter(|_| options.shell.is_none() && options.env.is_empty())
        {
            let launch = if role == PaneRole::Runner {
                AssignmentLaunch::ReviewedRunner
            } else if self
                .project_setups
                .is_daemon_assignment(workspace, &assignment)
            {
                AssignmentLaunch::ReviewedAssignment
            } else {
                AssignmentLaunch::Direct
            };
            UiCommand::LaunchAssignment {
                workspace_id: workspace,
                assignment,
                launch,
                cols,
                rows,
                navigation,
                ticket: Some(ticket),
            }
        } else {
            UiCommand::CustomTerminalLaunch {
                workspace_id: workspace,
                old_pane_id: mode.replaced_pane(),
                role,
                options,
                ticket,
                cols,
                rows,
                navigation,
            }
        }
    }

    pub(super) fn export_template_file(&mut self, template: Box<WidgetTemplate>) {
        if let Some(path) = self
            .toml_dialog("Widget-template TOML")
            .set_file_name("daedalus-widget-template.toml")
            .save_file()
            && let Some(id) = self.state.settings.widget_workspace
        {
            self.request_workbench_as(
                id,
                WorkbenchOperation::Export(path),
                ClientMessage::EncodeWidgetTemplate {
                    template: *template,
                },
            );
        }
        self.request_redraw();
    }

    pub(super) fn forward_workbench_request(
        &mut self,
        operation: WorkbenchOperation,
        request: Box<ClientMessage>,
    ) {
        if let ClientMessage::SetAgentState {
            pane_id,
            workspace_id,
            ..
        } = request.as_ref()
            && !self.status_agent_still_valid(*pane_id, *workspace_id)
        {
            self.sync_status_targets();
            self.state
                .settings
                .show_error("The selected Agent changed. Choose its status again.");
            self.request_redraw();
            return;
        }
        if let WorkbenchOperation::StatusEdit(token) = operation {
            if let ClientMessage::PublishExternalStatus {
                workspace_id: Some(id),
                ..
            }
            | ClientMessage::ClearExternalStatus {
                workspace_id: Some(id),
                ..
            }
            | ClientMessage::SetAgentState {
                workspace_id: Some(id),
                ..
            } = request.as_ref()
            {
                self.request_status_update(*id, token, Some(*request));
            }
        } else if let Some(id) = self.state.settings.widget_workspace {
            if matches!(
                operation,
                WorkbenchOperation::Import | WorkbenchOperation::ImportCreation { .. }
            ) && (!self.state.settings.sharing_active()
                || self.state.active_workspace_id != Some(id))
            {
                return;
            }
            let request = if matches!(operation, WorkbenchOperation::WidgetAction { .. }) {
                self.state
                    .settings
                    .widget_runner_request(&request, self.launch_pane_size())
                    .unwrap_or(*request)
            } else {
                *request
            };
            self.request_workbench_as(id, operation, request);
        }
        self.request_redraw();
    }

    /// Whether the Agent a status edit targets is still the selected, live Agent of the
    /// workspace the status page shows.
    fn status_agent_still_valid(
        &self,
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
    ) -> bool {
        pane_id.is_some_and(|id| {
            self.state.settings.open
                && self.state.settings.is_status_page()
                && self.state.settings.widget_workspace == workspace_id
                && self.state.active_workspace_id == workspace_id
                && self.state.settings.status_agent_selected(id)
                && self.state.panes.get(&id).is_some_and(|pane| {
                    Some(pane.summary.workspace_id) == workspace_id
                        && pane.summary.role == daedalus_proto::PaneRole::Agent
                        && !matches!(
                            pane.summary.status,
                            daedalus_proto::PaneStatus::Exited { .. }
                        )
                })
        })
    }

    pub(super) fn save_and_launch(&mut self, entries: Vec<Assignment>, launch_ids: Vec<String>) {
        let Some(workspace) = self
            .state
            .settings
            .widget_workspace
            .or(self.state.active_workspace_id)
        else {
            self.state.settings.close();
            return;
        };
        let launch = entries
            .iter()
            .filter(|entry| launch_ids.contains(&entry.id))
            .cloned()
            .collect();
        let local_baseline = (!self.project_setups.daemon_backed()).then(|| entries.clone());
        match self.project_setups.save_settings(
            workspace,
            entries,
            &self.state.settings.setup_baseline,
        ) {
            Ok(Some(assignments)) => {
                let request_id =
                    self.state
                        .settings
                        .start_save(workspace, launch, assignments.clone());
                if !self.send_command(UiCommand::SaveWorkspaceSettings {
                    workspace_id: workspace,
                    assignments,
                    expected: self.state.settings.setup_baseline.clone(),
                    request_id,
                }) {
                    self.state
                        .settings
                        .fail_pending_save("Reconnect to save these settings.".into());
                }
            }
            Ok(None) => {
                if let Some(assignments) = local_baseline {
                    self.state
                        .settings
                        .adopt_saved_assignments(assignments, !launch.is_empty());
                }
                self.complete_workspace_settings_save(workspace, launch);
            }
            Err(error) => self.state.settings.show_error(error),
        }
        self.request_redraw();
    }
}
