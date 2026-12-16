mod assignments;
mod presets;
mod settings_action;
mod status;

use super::DaedalusApp;
use daedalus_proto::{ClientMessage, PaneRole, WorkspaceId};
use daedalus_ui::{
    assignments::Assignment,
    bridge::{UiCommand, WorkbenchOperation},
    project_setups::SetupMigration,
    settings::{Control, SettingsAction},
    state::{AgentPreset, ConnectionState, WorkspaceView},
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
                PaneRole::Service | PaneRole::Runner => role.label(),
            };
            target.into_assignment(role, format!("default-{role}"), name)
        })
        .collect()
}

impl DaedalusApp {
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
                self.diagnostics.ticket = None;
                self.state
                    .settings
                    .begin_with_setup_baseline(entries, baseline);
                self.state
                    .settings
                    .begin_workbench(id, self.state.daemon_features.workbench);
                self.state
                    .settings
                    .set_sharing_workspace_label(sharing_destination);
                self.initialize_preferences_dialog();
                self.state.settings.cargo_shortcuts_available =
                    self.state.daemon_features.workbench || self.state.cargo_shortcuts_available();
                self.prepare_workbench_settings(id);
                self.state.settings.set_automatic_widgets(
                    self.state.has_widget_source(PaneRole::Service),
                    self.state.has_widget_source(PaneRole::Runner),
                );
                let widgets = if self.state.daemon_features.workbench
                    || self.state.settings.custom_supported
                {
                    self.state
                        .workspace_widgets
                        .get(&id)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    match daedalus_ui::workspace_widgets::load(&self.widget_directory, id) {
                        Ok(widgets) => widgets.unwrap_or_default(),
                        Err(error) => {
                            self.state.settings.show_error(error);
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
            || !self.state.daemon_features.workbench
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
        match action {
            SettingsAction::None => {
                self.request_redraw();
            }
            SettingsAction::Cancel => self.cancel_settings(),
            SettingsAction::OpenAgents => {
                self.state.settings.close();
                self.open_agent_board();
            }
            SettingsAction::RefreshDiagnostics => {
                self.refresh_diagnostics();
            }
            SettingsAction::CopyDiagnostics => {
                self.copy_diagnostics();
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
            }
            SettingsAction::ChooseRunnerRecipient(workspace, runner) => {
                self.choose_runner_recipient(workspace, runner)
            }
            SettingsAction::RerunRunnerFailure(workspace, runner) => {
                if !self.runner_output_is_shown(workspace, runner)
                    || self.state.active_workspace_id != Some(workspace)
                    || !self.has_runner_failure(workspace, runner)
                {
                    return;
                }
                let Some(assignment) = self.state.settings.runner_assignment().cloned() else {
                    return;
                };
                if let Err(error) = self.rerun_runner_failure(workspace, assignment) {
                    self.state.settings.show_error(error);
                }
                self.request_redraw();
            }
            SettingsAction::ForwardRunnerFailure(workspace, runner) => {
                if !self.runner_output_is_shown(workspace, runner) {
                    return;
                }
                if let Err(message) = self.forward_runner_failure(workspace, runner) {
                    self.state.settings.show_error(message);
                }
                self.request_redraw();
            }

            SettingsAction::SetPreferenceTheme(preference) => {
                self.set_theme_preference(preference);
            }
            SettingsAction::SetPreferenceAgent(preset) => {
                self.set_default_agent_preference(preset);
                self.request_redraw();
            }
            SettingsAction::ChooseWorktreeParent => {
                let mut dialog =
                    rfd::FileDialog::new().set_title("Choose a parent folder for new worktrees");
                if let Some(window) = self.window.as_deref() {
                    dialog = dialog.set_parent(window);
                }
                if let Some(path) = self.preferences.worktree_parent() {
                    dialog = dialog.set_directory(path);
                }
                if let Some(path) = dialog.pick_folder() {
                    self.set_worktree_parent(Some(&path));
                }
            }
            SettingsAction::ResetControls | SettingsAction::RestoreControls => {
                match self
                    .preferences
                    .preview_controls(matches!(action, SettingsAction::RestoreControls))
                {
                    Ok(preview) => self.state.settings.review_controls(preview),
                    Err(error) => self.state.settings.show_error(error),
                }
                self.request_redraw();
            }
            SettingsAction::ApplyControls(preview) => self.change_controls(preview),
            SettingsAction::ResetWorktreeParent => self.set_worktree_parent(None),
            SettingsAction::AlertPreference(control) => {
                self.change_alert_preference(control);
                self.request_redraw();
            }
            SettingsAction::SetPreferenceFont(size) => {
                self.set_terminal_font_preference(size);
                self.request_redraw();
            }
            SettingsAction::SetSidebarPanelDefault(panel, open) => {
                self.set_sidebar_panel_default(panel, open);
                self.request_redraw();
            }
            SettingsAction::Save(entries) => self.save_and_launch(entries, Vec::new()),
            SettingsAction::Launch(entries, ids) => self.save_and_launch(entries, ids),
            SettingsAction::LaunchTerminal {
                workspace,
                mode,
                navigation,
                options,
                assignment,
            } => self.launch_terminal(workspace, mode, navigation, options, assignment),
            SettingsAction::RetryPresetLaunch => {
                self.retry_workspace_presets();
                self.request_redraw();
            }
            SettingsAction::SaveWidgets(widgets) => {
                self.save_pane_widgets(widgets);
                self.request_redraw();
            }
            SettingsAction::SaveWorkspace => {
                self.save_workspace_details();
                self.request_redraw();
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
            }
            SettingsAction::InspectWidget(index) => {
                self.show_widget_details(index);
                self.request_redraw();
            }
            SettingsAction::ClearPublishedStatus(workspace, source) => {
                if !self.published_status_current(workspace, &source) {
                    self.sync_status_targets();
                    self.state
                        .settings
                        .show_error("The published sources changed. Review the current list.");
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
            }
            SettingsAction::ReloadTemplateLibrary => {
                if let Some(id) = self.state.settings.widget_workspace {
                    self.request_workbench(id, ClientMessage::ListWidgetTemplates);
                }
                self.request_redraw();
            }
            SettingsAction::PickLibraryTemplate => {
                if let Some(path) = self.toml_dialog("Widget-template TOML").pick_file() {
                    use daedalus_ui::local_document::{SHARING_TEXT_LIMIT, read_text};
                    match read_text(&path, Some(SHARING_TEXT_LIMIT)) {
                        Ok(text) => {
                            let action = self.state.settings.request_template_review(text);
                            self.handle_settings_action(action);
                        }
                        Err(error) => self.state.settings.show_error(error.to_string()),
                    }
                }
                self.request_redraw();
            }
            SettingsAction::SaveLibraryTemplateFile(template) => {
                self.export_template_file(template)
            }
            SettingsAction::Workbench { operation, request } => {
                self.forward_workbench_request(operation, request)
            }
        }
    }

    fn cancel_settings(&mut self) {
        let local_preferences = self.state.settings.is_local_preferences();
        self.state.focused_output_opener = self.state.settings.output_opener.take();
        if self.state.focused_output_opener.is_some() {
            self.state.clear_divider_focus();
            self.state.recap.keyboard_row = None;
            self.state.agent_board.focused = None;
        }
        self.state.settings.close();
        if local_preferences && self.state.workspace_list_loaded {
            self.offer_first_workspace();
        }
        self.request_redraw();
    }

    fn save_workspace_details(&mut self) {
        let Some(id) = self
            .state
            .active_workspace_id
            .filter(|id| self.state.settings.widget_workspace == Some(*id))
        else {
            self.state
                .settings
                .show_error("This workspace is no longer open.");
            return;
        };
        if self.state.connection != ConnectionState::Connected {
            self.state
                .settings
                .show_error("Reconnect to save workspace settings.");
            return;
        }
        let Some((_, snapshot)) = self
            .state
            .workbench
            .as_ref()
            .filter(|(owner, _)| *owner == id)
        else {
            self.state
                .settings
                .show_error("Workspace settings are still loading.");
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
            self.state
                .settings
                .show_error("Wait for the terminal layout to finish saving.");
            return;
        }
        if let Some(initial) = initial
            && !self.legacy_workbench_ready(id, &initial)
        {
            self.state
                .settings
                .show_error("Wait for workspace settings to finish loading, then try again.");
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
            self.state
                .settings
                .show_error("Reconnect to save workspace settings.");
        }
    }

    fn save_pane_widgets(&mut self, widgets: daedalus_ui::workspace_widgets::WorkspaceWidgets) {
        let Some(id) = self
            .state
            .settings
            .widget_workspace
            .filter(|id| self.state.workspaces.iter().any(|ws| ws.id == *id))
        else {
            self.state
                .settings
                .show_error("This workspace is no longer open.");
            return;
        };

        if self.state.daemon_features.workbench || self.state.settings.custom_supported {
            if self.state.connection != daedalus_ui::state::ConnectionState::Connected {
                self.state
                    .settings
                    .show_error("Reconnect to save the widget settings.");
                return;
            }
            let Some((_, snapshot)) = self
                .state
                .workbench
                .as_ref()
                .filter(|(owner, _)| *owner == id)
            else {
                self.state
                    .settings
                    .show_error("Workspace settings are still loading.");
                return;
            };
            let saved_widgets = snapshot.document.pane_widgets.clone().unwrap_or_default();
            let widgets = match self
                .state
                .settings
                .reconcile_pane_widget_draft(widgets, saved_widgets)
            {
                Ok(widgets) => widgets,
                Err(message) => {
                    self.state.settings.show_error(message);
                    return;
                }
            };
            let mut document = snapshot.document.clone();
            document.pane_widgets = Some(widgets);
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
                self.state.settings.mark_pane_widgets_saved(widgets);
                self.schedule_resize_flush();
            }
            Err(error) => self.state.settings.show_error(error),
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
}
