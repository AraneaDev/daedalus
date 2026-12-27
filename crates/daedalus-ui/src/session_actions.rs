use super::runner_failure::FailureReviewOrigin;
use super::{DaedalusApp, FALLBACK_PANE_COLS, FALLBACK_PANE_ROWS};
use daedalus_proto::{Assignment, PaneRole, PaneStatus, WorkspaceId};
use daedalus_ui::bridge::{AssignmentLaunch, UiCommand};
use daedalus_ui::settings::TerminalLaunchMode;
use daedalus_ui::state::{ConnectionState, SessionAction, WorkspaceLaunchAction};
use unicode_width::UnicodeWidthChar;

// Keep output inert and visibly separate from every actionable row.
pub(super) fn notice_lines(
    rows: &mut Vec<SessionAction>,
    text: &str,
    notice: impl Fn(String) -> SessionAction,
) {
    for line in text.lines() {
        let mut part = String::from("│ ");
        let mut width = 0;
        for c in line.chars() {
            let c = match c {
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' => '�',
                c if c.is_control() => ' ',
                c => c,
            };
            let n = c.width().unwrap_or(1);
            if width + n > 30 {
                rows.push(notice(part));
                part = String::from("│ ");
                width = 0;
            }
            width += n;
            part.push(c);
        }
        rows.push(notice(part));
    }
}

impl DaedalusApp {
    pub(super) fn open_terminal_form(&mut self) {
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        if self.state.connection != ConnectionState::Connected {
            self.show_toast("Reconnect to add a terminal.", true);
            return;
        }
        let mode = TerminalLaunchMode::AddTerminal(self.state.focused_process_role());
        let assignments = self.project_setups.load(workspace).unwrap_or_else(|error| {
            self.show_toast(error, true);
            Vec::new()
        });
        self.state.settings.open_terminal_launch(
            workspace,
            mode,
            self.state.terminal_navigation(),
            assignments,
        );
        self.request_redraw();
    }

    pub(super) fn terminal_pane_size(&self, role: PaneRole) -> (u16, u16) {
        self.compute_current_layout()
            .and_then(|layout| layout.pane(role).map(|pane| (pane.cols, pane.rows)))
            .unwrap_or((FALLBACK_PANE_COLS, FALLBACK_PANE_ROWS))
    }

    fn session_launches(&self, workspace: WorkspaceId) -> Result<(Vec<Assignment>, bool), String> {
        let ws = self
            .state
            .active_workspace()
            .filter(|ws| ws.id == workspace)
            .ok_or("Select a workspace to manage its sessions.")?;
        let defaults =
            super::workspace_settings::initial_assignments(ws, self.config.default_agent);
        let (mut assignments, baseline) =
            self.project_setups.settings_draft(workspace, defaults)?;
        let saved = baseline
            .assignments
            .as_ref()
            .is_some_and(|entries| !entries.is_empty());
        if assignments.is_empty() {
            assignments.push(Assignment {
                id: "default-agent-shell".into(),
                name: "Shell".into(),
                role: PaneRole::Agent,
                argv: Vec::new(),
            });
        }
        Ok((assignments, saved))
    }

    pub(super) fn open_sessions(&mut self) {
        if self.state.connection != ConnectionState::Connected {
            self.show_toast("Reconnect to manage sessions.", true);
            return;
        }
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let mut actions: Vec<_> = match self.session_launches(workspace) {
            Ok((assignments, saved)) => assignments
                .into_iter()
                .map(|assignment| SessionAction::Launch { assignment, saved })
                .collect(),
            Err(error) => {
                self.show_toast(error, true);
                Vec::new()
            }
        };
        if let Some(ws) = self.state.active_workspace() {
            for (id, title) in self.state.terminal_tabs(ws) {
                let Some(pane) = self.state.panes.get(&id).map(|pane| &pane.summary) else {
                    continue;
                };
                if !matches!(pane.status, PaneStatus::Exited { .. }) {
                    actions.push(SessionAction::Stop(id, title.clone()));
                }
                if pane.role == PaneRole::Runner && pane.has_failure_trace {
                    actions.push(SessionAction::ViewFailure(id, title));
                }
            }
        }
        self.open_session_choices(actions);
    }

    pub(super) fn open_workspace_actions(&mut self) {
        use WorkspaceLaunchAction::*;

        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        if self.state.connection != ConnectionState::Connected {
            self.show_toast("Reconnect to open workspace actions.", true);
            return;
        }
        let actions = [
            (Recovery, self.state.daemon_features.recovery),
            (Sessions, true),
            (Automation, self.state.daemon_features.automation.is_some()),
            (Tasks, self.state.tasks().is_some()),
            (RunTests, self.state.active_test_workspace().is_some()),
            (ProjectActions, !self.state.active_actions().is_empty()),
            (Settings, true),
            (Worktrees, true),
            (Status, true),
            (Diagnostics, true),
            (Activity, self.state.daemon_features.workspace_activity),
            (Sharing, self.state.daemon_features.workbench),
            (
                StartDefaultTerminals,
                self.state.active_dormant_workspace().is_some(),
            ),
            (AddTerminal, true),
            (Close, true),
        ]
        .into_iter()
        .filter_map(|(action, available)| {
            available.then_some(SessionAction::Workspace { workspace, action })
        })
        .collect();
        self.open_session_choices(actions);
    }

    fn activate_workspace_launch_action(
        &mut self,
        workspace: WorkspaceId,
        action: WorkspaceLaunchAction,
    ) {
        use daedalus_ui::settings::Control;

        match action {
            WorkspaceLaunchAction::Automation => self.open_automation(),
            WorkspaceLaunchAction::Recovery => self.open_recovery(),
            WorkspaceLaunchAction::Sessions => self.open_sessions(),
            WorkspaceLaunchAction::Tasks => self.open_tasks(),
            WorkspaceLaunchAction::AddTerminal => self.open_terminal_form(),
            WorkspaceLaunchAction::RunTests => self.run_saved_tests(),
            WorkspaceLaunchAction::ProjectActions => self.toggle_action_palette(),
            WorkspaceLaunchAction::Settings => self.open_workspace_settings(),
            WorkspaceLaunchAction::Sharing => self.open_workspace_sharing(workspace),
            WorkspaceLaunchAction::Worktrees => self.open_worktree_modal(),
            WorkspaceLaunchAction::Activity => self.open_workspace_activity(workspace),
            WorkspaceLaunchAction::Status | WorkspaceLaunchAction::Diagnostics => {
                self.open_workspace_settings();
                let settings = &mut self.state.settings;
                if settings.open && settings.widget_workspace == Some(workspace) {
                    let diagnostics = settings.activate(Control::DiagnosticsPage);
                    if action == WorkspaceLaunchAction::Status {
                        settings.activate(Control::StatusPage);
                    }
                    self.handle_settings_action(diagnostics);
                    self.request_redraw();
                }
            }
            WorkspaceLaunchAction::StartDefaultTerminals => {
                self.start_default_panes();
                self.request_redraw();
            }
            WorkspaceLaunchAction::Close => self.open_close_modal_for_workspace(workspace),
        }
        if self.state.action_palette.open
            && matches!(
                action,
                WorkspaceLaunchAction::Sessions
                    | WorkspaceLaunchAction::RunTests
                    | WorkspaceLaunchAction::ProjectActions
                    | WorkspaceLaunchAction::Activity
            )
        {
            self.state.action_palette.workspace_launch_origin = Some((workspace, action));
        }
    }

    pub(super) fn open_session_choices(&mut self, actions: Vec<SessionAction>) {
        self.pointer.end_drag();
        self.state.open_action_palette();
        self.state.action_palette.session_actions = Some(actions);
        self.request_redraw();
    }

    fn confirm_session_action(&mut self, action: SessionAction) {
        if let SessionAction::Terminal {
            pane,
            navigation,
            action,
        } = action
        {
            self.confirm_terminal_menu_action(pane, navigation, action);
            return;
        }
        if self.state.connection != ConnectionState::Connected {
            self.show_toast("Reconnect to manage sessions.", true);
            return;
        }
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let sent = match action {
            SessionAction::ReplaceAgent {
                workspace,
                pane,
                navigation,
                replacement,
            } => {
                self.confirm_agent_replacement(workspace, pane, navigation, replacement);
                return;
            }
            SessionAction::ReplaceWithCustomAgent {
                workspace,
                pane,
                navigation,
            } => {
                if self.agent_replacement_target_is_current(workspace, pane, navigation)
                    && self.state.focused_pane_id() == Some(pane)
                {
                    self.open_custom_agent(workspace, Some(pane), navigation);
                } else {
                    self.show_toast("The agent terminal changed. Reopen Terminal actions.", true);
                }
                return;
            }
            SessionAction::Workspace {
                workspace: expected_workspace,
                action,
            } => {
                if workspace == expected_workspace {
                    self.activate_workspace_launch_action(workspace, action);
                }
                return;
            }
            SessionAction::Launch { assignment, saved } => {
                if !self.confirm_launch(workspace, &assignment, saved) {
                    return;
                }
                let launch = if saved && assignment.role == PaneRole::Runner {
                    AssignmentLaunch::ReviewedRunner
                } else if saved
                    && self
                        .project_setups
                        .is_daemon_assignment(workspace, &assignment)
                {
                    AssignmentLaunch::ReviewedAssignment
                } else {
                    AssignmentLaunch::Direct
                };
                self.launch_assignment(workspace, assignment, launch)
            }
            SessionAction::RunSavedRunner {
                workspace: expected_workspace,
                assignment,
            } => {
                if !self.confirm_saved_runner(workspace, expected_workspace, &assignment) {
                    return;
                }
                self.launch_assignment(workspace, assignment, AssignmentLaunch::ReviewedRunner)
            }
            SessionAction::Stop(id, _) => {
                let active = self.state.active_workspace().is_some_and(|ws| {
                    self.state.workspace_panes(ws).any(|pane| {
                        pane.id == id && !matches!(pane.status, PaneStatus::Exited { .. })
                    })
                });
                if !active {
                    return;
                }
                self.open_terminal_close(id);
                return;
            }
            SessionAction::ViewFailure(pane_id, _) => {
                if !self.has_runner_failure(workspace, pane_id) {
                    self.show_toast("This Runner failure is no longer available.", false);
                    return;
                }
                self.request_runner_failure_review(
                    workspace,
                    pane_id,
                    FailureReviewOrigin::Sessions,
                )
            }
            SessionAction::Machine { .. }
            | SessionAction::ImageReview { .. }
            | SessionAction::Task { .. }
            | SessionAction::Plugin { .. }
            | SessionAction::Automation { .. }
            | SessionAction::Recovery { .. }
            | SessionAction::Terminal { .. }
            | SessionAction::Files { .. }
            | SessionAction::WorkspaceActivity { .. } => {
                unreachable!()
            }
        };
        if !sent {
            self.show_toast("Reconnect to manage sessions.", true);
        }
    }

    /// Whether a Launch choice still matches the saved sessions; toasts why not.
    fn confirm_launch(
        &mut self,
        workspace: WorkspaceId,
        assignment: &Assignment,
        saved: bool,
    ) -> bool {
        let (assignments, currently_saved) = match self.session_launches(workspace) {
            Ok(current) => current,
            Err(error) => {
                self.show_toast(error, true);
                return false;
            }
        };
        if saved != currently_saved || !assignments.contains(assignment) {
            self.show_toast("Saved sessions changed. Open Launch again.", false);
            return false;
        }
        true
    }

    /// Whether a saved runner choice is still in the active workspace's saved setups;
    /// toasts why not.
    fn confirm_saved_runner(
        &mut self,
        workspace: WorkspaceId,
        expected_workspace: WorkspaceId,
        assignment: &Assignment,
    ) -> bool {
        if workspace != expected_workspace {
            self.show_toast(
                "The active workspace changed. Open Saved runners again.",
                true,
            );
            return false;
        }
        match self.project_setups.load(workspace) {
            Ok(entries) if entries.contains(assignment) => true,
            Ok(_) => {
                self.show_toast("The saved runner changed. Open Saved runners again.", true);
                false
            }
            Err(error) => {
                self.show_toast(error, true);
                false
            }
        }
    }

    pub(super) fn confirm_workspace_action(&mut self) {
        let selected = self.state.action_palette.selected_index;
        if self.state.action_palette.machine_picker.is_some() {
            self.confirm_machine(selected);
            return;
        }
        if self.state.action_palette.image_upload.is_some() {
            self.confirm_terminal_image(selected);
            return;
        }
        if self.state.action_palette.task_picker.is_some() {
            self.confirm_task(selected);
            return;
        }
        if self.state.action_palette.inbox_selection_removed {
            self.state.action_palette.inbox_selection_removed = false;
            self.state.inbox.notice = Some("Agent is no longer available");
            self.request_redraw();
            return;
        }
        if self.state.action_palette.global {
            let action = self.state.action_palette.commands.get(selected).copied();
            if let Some(action) = action {
                if self.state.action_palette.inbox {
                    self.handle_ui_action(action.ui_action());
                    return;
                }
                let current = (self.state.active_workspace_id, self.state.focused_pane_id());
                let available = self.state.action_palette.context == current
                    && self.state.global_palette_commands().contains(&action);
                self.state.action_palette.close();
                if available {
                    self.handle_ui_action(action.ui_action());
                } else {
                    self.show_toast(
                        "The active workspace or terminal changed. Reopen Commands to retry.",
                        true,
                    );
                }
                self.request_redraw();
            }
            return;
        }
        if let Some(SessionAction::Plugin { choice, target, .. }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        {
            self.activate_plugin(*choice, target.clone(), selected);
            return;
        }
        if let Some(SessionAction::Automation { choice, .. }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        {
            self.activate_automation(choice.clone());
            return;
        }
        if let Some(SessionAction::Recovery { choice, .. }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        {
            self.activate_recovery(*choice);
            return;
        }
        if let Some(SessionAction::Files { choice, .. }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        {
            self.read_files(choice.clone());
            return;
        }
        if let Some(SessionAction::WorkspaceActivity { workspace, row }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        {
            self.activate_workspace_activity_row(*workspace, row.clone());
            return;
        }
        if let Some(actions) = self.state.action_palette.session_actions.take() {
            self.state.action_palette.close();
            if let Some(action) = actions.into_iter().nth(selected) {
                self.confirm_session_action(action);
            }
            self.request_redraw();
            return;
        }
        if let Some(action) = self.state.action_palette.manifest_actions.get(selected) {
            if let Some(workspace_id) = self.state.active_workspace_id
                && self.state.action_palette.context.0 == Some(workspace_id)
                && self.state.active_actions().contains(action)
            {
                self.send_command(UiCommand::RunWorkspaceAction {
                    workspace_id,
                    action_id: action.id.clone(),
                });
            } else {
                self.show_toast(
                    "The project action changed. Open Project actions again.",
                    true,
                );
            }
        }
        self.state.action_palette.close();
        self.request_redraw();
    }
}
