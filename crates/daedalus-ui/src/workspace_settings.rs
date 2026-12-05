mod assignments;

use super::DaedalusApp;
use daedalus_proto::{ClientMessage, PaneRole, ProjectSetupBaseline, WorkspaceId};
use daedalus_ui::{
    assignments::Assignment,
    bridge::{
        AssignmentLaunch, PresetLaunchResult, SettingsPresetLaunch, UiCommand, WorkbenchOperation,
    },
    project_setups::SetupMigration,
    settings::{Control, SettingsAction},
    state::{ActiveOverlay, AgentPreset, ConnectionState, WorkspaceView},
};
use uuid::Uuid;
use winit::keyboard::{Key, NamedKey};

pub(super) fn initial_assignments(
    ws: &WorkspaceView,
    default_agent: AgentPreset,
) -> Vec<Assignment> {
    let targets = daedalus_proto::project::manifest_launch_targets(
        ws.manifest.as_ref(),
        Some(default_agent.short_name()),
    );
    targets
        .roles
        .into_iter()
        .filter_map(|(role, target)| {
            // Without a manifest, Launch supplies its existing ephemeral shell action.
            if ws.manifest.is_none()
                && target == daedalus_proto::project::ManifestTarget::DefaultShell
            {
                return None;
            }
            let name = match role {
                PaneRole::Agent => targets
                    .selected_preset
                    .unwrap_or(default_agent.short_name()),
                PaneRole::Service => "Service",
                PaneRole::Runner => "Runner",
            };
            target.into_assignment(role, format!("default-{role}"), name)
        })
        .collect()
}

impl DaedalusApp {
    pub(super) fn workspace_form_key(&mut self, key: &Key) {
        if self.form_paste_key(key) {
            if let Some(text) = self.form_clipboard() {
                self.state.workspace_form.insert_text(&text);
            }
            self.request_redraw();
            return;
        }
        let action = self.state.workspace_form.key(key, self.modifiers);
        self.handle_workspace_form(action);
    }

    pub(super) fn handle_workspace_form(
        &mut self,
        action: daedalus_ui::workspace_form::WorkspaceFormAction,
    ) {
        use daedalus_ui::workspace_form::WorkspaceFormAction as Action;
        match action {
            Action::None => {}
            Action::Cancel => self.state.workspace_form.open = false,
            Action::Save { name, folder } => self.inspect_setup_folder(name, folder),
            Action::CreateOnly { name, folder } => {
                let session = self.state.workspace_form.session();
                if self.state.connection == daedalus_ui::state::ConnectionState::Connected
                    && self.send_command(UiCommand::CreateWorkspaceOnly {
                        session,
                        name,
                        root_dir: folder,
                    })
                {
                    self.state.workspace_form.start_submission();
                } else {
                    self.state.workspace_form.error =
                        Some("Reconnect to create a workspace.".into());
                }
            }

            Action::Reopen(project) => self.reopen_project(project),
            Action::RefreshRecent => self.refresh_recent_projects(),
        }
        self.request_redraw();
    }
    pub(super) fn open_workspace_settings(&mut self) {
        if self.state.settings.is_saving() {
            return;
        }
        let Some(ws) = self.state.active_workspace() else {
            self.state.close_search();
            self.state.action_palette.close();
            self.state.picker.close();
            self.state.settings.begin_local_preferences();
            self.initialize_preferences_dialog();
            self.request_redraw();
            return;
        };
        let id = ws.id;
        let sharing_destination = format!("{} · {}", ws.name, ws.root_dir.display());
        let defaults = initial_assignments(ws, self.config.default_agent);
        if let Some(migration) = self
            .project_setups
            .retry_migration(&ws.root_dir, &self.state.workspaces)
        {
            self.send_setup_migration(migration);
        }
        match self.project_setups.settings_draft(id, defaults) {
            Ok((entries, baseline)) => {
                self.state.advance_terminal_navigation();
                self.state.close_search();
                self.state.action_palette.close();
                self.state.picker.close();
                self.diagnostic_ticket = None;
                self.state
                    .settings
                    .begin_with_setup_baseline(entries, baseline);
                self.state.settings.widget_workspace = Some(id);
                self.state
                    .settings
                    .set_sharing_workspace_label(sharing_destination);
                self.state.settings.diagnostics.theme = self.ui_config.theme;
                self.initialize_preferences_dialog();
                self.state.settings.cargo_shortcuts_available =
                    self.state.workbench_capable || self.state.cargo_shortcuts_available();
                self.prepare_workbench_settings(id);
                self.state.settings.set_automatic_widgets(
                    self.state.has_widget_source(PaneRole::Service),
                    self.state.has_widget_source(PaneRole::Runner),
                );
                let widgets =
                    if self.state.workbench_capable || self.state.settings.custom_supported {
                        self.state
                            .workspace_widgets
                            .get(&id)
                            .cloned()
                            .unwrap_or_default()
                    } else {
                        match daedalus_ui::workspace_widgets::load(&self.widget_directory, id) {
                            Ok(widgets) => widgets.unwrap_or_default(),
                            Err(error) => {
                                self.state.settings.error = Some(error);
                                Default::default()
                            }
                        }
                    };
                self.state.settings.reset_pane_widget_draft(widgets);
            }
            Err(err) => self.show_toast(err, true),
        }
        self.request_redraw();
    }

    pub(super) fn open_workspace_sharing(&mut self, workspace: WorkspaceId) {
        if self.state.active_workspace_id != Some(workspace)
            || self.state.connection != ConnectionState::Connected
            || !self.state.workbench_capable
            || self.state.settings.is_saving()
        {
            return;
        }
        self.open_workspace_settings();
        let settings = &mut self.state.settings;
        if settings.open && settings.widget_workspace == Some(workspace) {
            settings.activate(Control::SharingPage);
            settings.set_focus(Control::CustomPath);
            self.request_redraw();
        }
    }

    pub(super) fn send_setup_migration(&mut self, migration: SetupMigration) {
        let SetupMigration {
            workspace_id,
            assignments,
            request_id,
        } = migration;
        if !self.send_command(UiCommand::SaveProjectSetup {
            workspace_id,
            assignments,
            request_id,
        }) {
            self.project_setups
                .finish_migration(workspace_id, request_id, false);
        }
    }

    pub(super) fn handle_settings_action(&mut self, action: SettingsAction) {
        if self.state.settings.is_saving() {
            return;
        }
        let (entries, launch_ids) = match action {
            SettingsAction::None => {
                self.request_redraw();
                return;
            }
            SettingsAction::Cancel => {
                let local_preferences = self.state.settings.is_local_preferences();
                self.state.focused_output_opener = self.state.settings.output_opener.take();
                if self.state.focused_output_opener.is_some() {
                    self.state.focused_divider = None;
                    self.state.recap.keyboard_row = None;
                    self.state.agent_board.focused = None;
                }
                self.state.settings.open = false;
                if local_preferences && self.state.workspace_list_loaded {
                    self.offer_first_workspace();
                }
                self.request_redraw();
                return;
            }
            SettingsAction::OpenAgents => {
                self.state.settings.open = false;
                self.open_agent_board();
                return;
            }
            SettingsAction::RefreshDiagnostics => {
                self.refresh_diagnostics();
                return;
            }
            SettingsAction::CopyDiagnostics => {
                self.copy_diagnostics();
                return;
            }
            action @ (SettingsAction::PickSharingImport(workspace)
            | SettingsAction::PickSharingExport(workspace)) => {
                if !self.state.settings.sharing_active()
                    || self.state.settings.widget_workspace != Some(workspace)
                    || self.state.active_workspace_id != Some(workspace)
                {
                    return;
                }
                if matches!(action, SettingsAction::PickSharingExport(_)) {
                    if let Some(path) = self
                        .toml_dialog("Export workspace TOML")
                        .set_file_name("daedalus-workspace.toml")
                        .save_file()
                    {
                        self.request_workbench_as(
                            workspace,
                            WorkbenchOperation::Export(path),
                            ClientMessage::ExportWorkspace {
                                workspace_id: workspace,
                            },
                        );
                    }
                } else if let Some(path) = self.toml_dialog("Import workspace TOML").pick_file() {
                    self.state.settings.set_sharing_import_file(path);
                }
                self.request_redraw();
                return;
            }
            SettingsAction::ChooseRunnerRecipient(workspace, runner) => {
                if !self.state.settings.open
                    || self.state.settings.runner_output_source() != Some((workspace, runner))
                {
                    return;
                }
                match self.state.failure_recipient_choices_for(workspace, runner) {
                    Ok(mut choices) => {
                        choices.report_revision = Some(self.state.settings.revision());
                        if let Ok(Some(agent)) = self.state.runner_report_recipient()
                            && let Some(index) = choices.agents.iter().position(|&id| id == agent)
                        {
                            choices.selected = index;
                        }
                        self.state.failure_recipients = Some(choices);
                    }
                    Err(message) => self.state.settings.error = Some(message.into()),
                }
                self.request_redraw();
                return;
            }
            SettingsAction::RerunRunnerFailure(workspace, runner) => {
                if !self.state.settings.open
                    || self.state.settings.runner_output_source() != Some((workspace, runner))
                    || self.state.active_workspace_id != Some(workspace)
                    || !self.has_runner_failure(workspace, runner)
                {
                    return;
                }
                let Some(assignment) = self.state.settings.runner_assignment().cloned() else {
                    return;
                };
                match self.project_setups.load(workspace) {
                    Ok(saved) if saved.contains(&assignment) => {
                        if self.launch_assignment(
                            workspace,
                            assignment,
                            AssignmentLaunch::ReviewedRunner,
                        ) {
                            self.state.settings.open = false;
                        } else {
                            self.state.settings.error =
                                Some("Reconnect to rerun this check.".into());
                        }
                    }
                    Ok(_) => {
                        self.state.settings.error = Some(
                            "The saved runner changed. Review it in Launch before rerunning."
                                .into(),
                        )
                    }
                    Err(error) => self.state.settings.error = Some(error),
                }
                self.request_redraw();
                return;
            }
            SettingsAction::ForwardRunnerFailure(workspace, runner) => {
                if !self.state.settings.open
                    || self.state.settings.runner_output_source() != Some((workspace, runner))
                {
                    return;
                }
                match self.state.runner_report_recipient() {
                    Ok(Some(agent)) => match self
                        .state
                        .failure_recipient_choices_for(workspace, runner)
                    {
                        Ok(mut choices) => {
                            if let Some(index) = choices.agents.iter().position(|&id| id == agent) {
                                choices.selected = index;
                                match self.send_failure_to_recipient(choices) {
                                    Ok(()) => self.state.settings.open = false,
                                    Err(message) => {
                                        self.state.settings.error = Some(message.into())
                                    }
                                }
                            }
                        }
                        Err(message) => self.state.settings.error = Some(message.into()),
                    },
                    Ok(None) => self.handle_settings_action(SettingsAction::ChooseRunnerRecipient(
                        workspace, runner,
                    )),
                    Err(message) => self.state.settings.error = Some(message.into()),
                }
                self.request_redraw();
                return;
            }

            SettingsAction::SetPreferenceTheme(preference) => {
                self.set_theme_preference(preference);
                return;
            }
            SettingsAction::SetPreferenceAgent(preset) => {
                self.set_default_agent_preference(preset);
                self.request_redraw();
                return;
            }
            SettingsAction::SetPreferenceFont(size) => {
                self.set_terminal_font_preference(size);
                self.request_redraw();
                return;
            }
            SettingsAction::SetSidebarPanelDefault(panel, open) => {
                self.set_sidebar_panel_default(panel, open);
                self.request_redraw();
                return;
            }
            SettingsAction::Save(entries) => (entries, Vec::new()),
            SettingsAction::Launch(entries, ids) => (entries, ids),
            SettingsAction::LaunchTerminal {
                workspace,
                mode,
                navigation,
                options,
                assignment,
            } => {
                let replace = mode.replaced_pane();
                let role = mode.role();
                let allowed = self.state.settings.open
                    && self.state.connection == ConnectionState::Connected
                    && self.state.active_workspace_id == Some(workspace)
                    && replace.is_none_or(|pane| {
                        self.agent_replacement_target_is_current(workspace, pane, navigation)
                            && self.state.pane_id_for_role(PaneRole::Agent) == Some(pane)
                    });
                let validation = if !allowed {
                    Err("The workspace or terminal changed. Reopen the launch form.".into())
                } else if let Some(assignment) = &assignment {
                    match self.project_setups.load(workspace) {
                        Ok(current) if current.contains(assignment) => Ok(()),
                        Ok(_) => {
                            Err("This saved assignment changed. Reopen the launch form.".into())
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    Ok(())
                };
                if let Err(error) = validation {
                    self.state.settings.error = Some(error);
                } else {
                    let ticket = Uuid::new_v4();
                    let (cols, rows) = self.terminal_pane_size(role);
                    let navigation = self.state.advance_terminal_navigation();
                    let command = if let Some(assignment) =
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
                            old_pane_id: replace,
                            role,
                            options,
                            ticket,
                            cols,
                            rows,
                            navigation,
                        }
                    };
                    if self.send_command(command) {
                        self.state
                            .settings
                            .start_terminal_launch(ticket, navigation);
                    } else {
                        self.state.settings.error =
                            Some("Reconnect to launch the terminal.".into());
                    }
                }
                self.request_redraw();
                return;
            }
            SettingsAction::RetryPresetLaunch => {
                self.retry_workspace_presets();
                self.request_redraw();
                return;
            }
            SettingsAction::SaveWidgets(widgets) => {
                self.save_pane_widgets(widgets);
                self.request_redraw();
                return;
            }
            SettingsAction::SaveWorkspace => {
                self.save_workspace_details();
                self.request_redraw();
                return;
            }
            SettingsAction::ReloadWorkspace => {
                if let Some((id, snapshot)) = &self.state.workbench
                    && Some(*id) == self.state.settings.widget_workspace
                    && Some(*id) == self.state.active_workspace_id
                {
                    self.state
                        .settings
                        .reset_workspace_settings(&snapshot.document);
                }
                self.request_redraw();
                return;
            }
            SettingsAction::InspectWidget(index) => {
                self.show_widget_details(index);
                self.request_redraw();
                return;
            }
            SettingsAction::ClearPublishedStatus(workspace, source) => {
                let current = self.state.settings.open
                    && self.state.settings.is_status_page()
                    && self.state.settings.widget_workspace == Some(workspace)
                    && self.state.active_workspace().is_some_and(|view| {
                        view.id == workspace
                            && source.as_ref().map_or_else(
                                || !view.external_statuses.is_empty(),
                                |source| {
                                    view.external_statuses
                                        .iter()
                                        .any(|status| &status.source == source)
                                },
                            )
                    });
                if !current {
                    self.sync_status_targets();
                    self.state.settings.error =
                        Some("The published sources changed. Review the current list.".into());
                } else {
                    self.request_status_update(
                        workspace,
                        Uuid::new_v4(),
                        source.map(|source| ClientMessage::ClearExternalStatus {
                            workspace_id: Some(workspace),
                            root_dir: None,
                            source,
                        }),
                    );
                }
                self.request_redraw();
                return;
            }
            SettingsAction::ReloadTemplateLibrary => {
                if let Some(id) = self.state.settings.widget_workspace {
                    self.request_workbench(id, ClientMessage::ListWidgetTemplates);
                }
                self.request_redraw();
                return;
            }
            SettingsAction::PickLibraryTemplate => {
                if let Some(path) = self.toml_dialog("Widget-template TOML").pick_file() {
                    use daedalus_ui::local_document::{SHARING_TEXT_LIMIT, read_text};
                    match read_text(&path, Some(SHARING_TEXT_LIMIT)) {
                        Ok(text) => {
                            let action = self.state.settings.request_template_review(text);
                            self.handle_settings_action(action);
                        }
                        Err(error) => self.state.settings.error = Some(error.to_string()),
                    }
                }
                self.request_redraw();
                return;
            }
            SettingsAction::SaveLibraryTemplateFile(template) => {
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
                return;
            }
            SettingsAction::Workbench { operation, request } => {
                if let ClientMessage::SetAgentState {
                    pane_id,
                    workspace_id,
                    ..
                } = request.as_ref()
                    && !pane_id.is_some_and(|id| {
                        self.state.settings.open
                            && self.state.settings.is_status_page()
                            && self.state.settings.widget_workspace == *workspace_id
                            && self.state.active_workspace_id == *workspace_id
                            && self.state.settings.status_agent_selected(id)
                            && self.state.panes.get(&id).is_some_and(|pane| {
                                Some(pane.summary.workspace_id) == *workspace_id
                                    && pane.summary.role == daedalus_proto::PaneRole::Agent
                                    && !matches!(
                                        pane.summary.status,
                                        daedalus_proto::PaneStatus::Exited { .. }
                                    )
                            })
                    })
                {
                    self.sync_status_targets();
                    self.state.settings.error =
                        Some("The selected Agent changed. Choose its status again.".into());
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
                return;
            }
        };
        let Some(workspace) = self
            .state
            .settings
            .widget_workspace
            .or(self.state.active_workspace_id)
        else {
            self.state.settings.open = false;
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
            Err(error) => self.state.settings.error = Some(error),
        }
        self.request_redraw();
    }

    fn save_workspace_details(&mut self) {
        let Some(id) = self
            .state
            .active_workspace_id
            .filter(|id| self.state.settings.widget_workspace == Some(*id))
        else {
            self.state.settings.error = Some("This workspace is no longer open.".into());
            return;
        };
        if self.state.connection != ConnectionState::Connected {
            self.state.settings.error = Some("Reconnect to save workspace settings.".into());
            return;
        }
        let Some((_, snapshot)) = self
            .state
            .workbench
            .as_ref()
            .filter(|(owner, _)| *owner == id)
        else {
            self.state.settings.error = Some("Workspace settings are still loading.".into());
            return;
        };
        let Some(document) = self
            .state
            .settings
            .workspace_settings_update(&snapshot.document)
        else {
            return;
        };
        if document == snapshot.document {
            self.state
                .settings
                .confirm_workspace_settings_save(&document);
            return;
        }
        let changes_layout = document.layout != snapshot.document.layout;
        let revision = snapshot.revision;
        let initial = (revision == 0).then(|| snapshot.document.clone());
        if changes_layout && self.workbench_layout_save_pending(id) {
            self.state.settings.error =
                Some("Wait for the terminal layout to finish saving.".into());
            return;
        }
        if let Some(initial) = initial
            && !self.legacy_workbench_ready(id, &initial)
        {
            self.state.settings.error =
                Some("Wait for workspace settings to finish loading, then try again.".into());
            return;
        }
        let token = self.state.settings.start_workspace_settings_save(id);
        if !self.request_workbench_as(
            id,
            WorkbenchOperation::WorkspaceSettings(token),
            ClientMessage::UpdateWorkbench {
                workspace_id: id,
                revision,
                document,
                layout_only: false,
                edit: None,
            },
        ) {
            self.state
                .settings
                .finish_workspace_settings_save(id, token);
            self.state.settings.error = Some("Reconnect to save workspace settings.".into());
        }
    }

    fn save_pane_widgets(&mut self, widgets: daedalus_ui::workspace_widgets::WorkspaceWidgets) {
        let Some(id) = self
            .state
            .settings
            .widget_workspace
            .filter(|id| self.state.workspaces.iter().any(|ws| ws.id == *id))
        else {
            self.state.settings.error = Some("This workspace is no longer open.".into());
            return;
        };

        if self.state.workbench_capable || self.state.settings.custom_supported {
            if self.state.connection != daedalus_ui::state::ConnectionState::Connected {
                self.state.settings.error = Some("Reconnect to save the widget settings.".into());
                return;
            }
            let Some((_, snapshot)) = self
                .state
                .workbench
                .as_ref()
                .filter(|(owner, _)| *owner == id)
            else {
                self.state.settings.error = Some("Workspace settings are still loading.".into());
                return;
            };
            let saved_widgets = snapshot
                .document
                .pane_widgets
                .clone()
                .map(Into::into)
                .unwrap_or_default();
            let widgets = match self
                .state
                .settings
                .reconcile_pane_widget_draft(widgets, saved_widgets)
            {
                Ok(widgets) => widgets,
                Err(message) => {
                    self.state.settings.error = Some(message.into());
                    return;
                }
            };
            let mut document = snapshot.document.clone();
            document.pane_widgets = Some(widgets.into());
            let revision = snapshot.revision;
            let token = self.state.settings.start_pane_widget_save(id);
            if !self.request_workbench_as(
                id,
                WorkbenchOperation::PaneWidgets(token),
                daedalus_proto::ClientMessage::UpdateWorkbench {
                    workspace_id: id,
                    revision,
                    document,
                    layout_only: false,
                    edit: Some(daedalus_proto::workbench::WorkbenchEdit::PaneWidgets),
                },
            ) {
                self.state.settings.finish_pane_widget_save(id, token);
            }
            return;
        }
        match daedalus_ui::workspace_widgets::update(&self.widget_directory, id, |saved| {
            self.state
                .settings
                .reconcile_pane_widget_draft(widgets, saved)
                .map_err(str::to_owned)
        }) {
            Ok(widgets) => {
                self.state.workspace_widgets.insert(id, widgets.clone());
                self.state.settings.reset_pane_widget_draft(widgets);
                self.state.settings.widgets_saved = true;
                self.schedule_resize_flush();
            }
            Err(error) => self.state.settings.error = Some(error),
        }
    }

    pub(super) fn pane_widget_save_disconnected(&mut self) {
        self.state.settings.fail_pane_widget_save();
    }

    pub(super) fn workspace_settings_saved(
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
            Err(message) => self.state.settings.error = Some(message),
        }
        self.request_redraw();
    }

    pub(super) fn workspace_presets_launched(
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

    pub(super) fn workspace_settings_disconnected(&mut self) {
        self.state.settings.fail_uncertain_preset_launch();
        self.state.settings.fail_pending_save(
            "Connection lost before the daemon confirmed the save. Reconnect and check the saved settings before retrying.".into(),
        );
    }

    fn request_status_update(
        &mut self,
        workspace: WorkspaceId,
        token: Uuid,
        request: Option<ClientMessage>,
    ) {
        let settings = &self.state.settings;
        if !settings.open
            || !settings.is_status_page()
            || settings.widget_workspace != Some(workspace)
            || self.state.active_workspace_id != Some(workspace)
            || settings.status_update_pending()
        {
            return;
        }

        let (success, focus) = match &request {
            Some(ClientMessage::PublishExternalStatus { .. }) => {
                ("Status published.", Control::StatusSource)
            }
            Some(ClientMessage::SetAgentState { .. }) => {
                let focus = if settings.enabled(Control::StatusAgentPane) {
                    Control::StatusAgentPane
                } else {
                    Control::AgentStateChoice
                };
                ("Agent state updated.", focus)
            }
            _ => ("Status cleared.", Control::StatusSource),
        };
        let command = match request {
            Some(request) => UiCommand::Workbench {
                workspace_id: workspace,
                operation: WorkbenchOperation::StatusEdit(token),
                request: Box::new(request),
            },
            None => UiCommand::ClearAllPublishedStatuses {
                workspace_id: workspace,
                token,
            },
        };
        if self.state.connection == ConnectionState::Connected && self.send_command(command) {
            self.state
                .settings
                .start_status_update(workspace, token, success, focus);
        } else {
            self.state.settings.error = Some("Reconnect before updating workspace status.".into());
        }
    }

    fn complete_workspace_settings_save(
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

    fn retry_workspace_presets(&mut self) {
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
                    self.state.settings.error = Some(message);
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

    pub(super) fn settings_key(&mut self, key: &Key) {
        if *key == Key::Named(NamedKey::Enter)
            && self
                .state
                .settings_widget_action_pending(self.state.settings.focus)
        {
            return;
        }
        if self.form_paste_key(key) {
            if let Some(text) = self.form_clipboard() {
                self.state.settings.insert_text(&text);
            }
            self.request_redraw();
            return;
        }
        let action = self.state.settings.key(key, self.modifiers);
        self.handle_settings_action(action);
    }

    pub(super) fn form_paste_key(&self, key: &Key) -> bool {
        (self.modifiers.control_key() || self.modifiers.super_key())
            && matches!(key,Key::Character(c) if c.eq_ignore_ascii_case("v"))
    }

    pub(super) fn form_clipboard(&mut self) -> Option<String> {
        match self.read_clipboard_text() {
            Ok(text) => Some(text),
            Err(err) => {
                match self.state.active_overlay() {
                    Some(ActiveOverlay::Settings) => self.state.settings.error = Some(err),
                    Some(ActiveOverlay::WorkspaceForm) => {
                        self.state.workspace_form.error = Some(err)
                    }
                    Some(ActiveOverlay::SetupReview) => self.state.setup_review.feedback = err,
                    _ => self.show_toast(err, true),
                }
                None
            }
        }
    }
}
