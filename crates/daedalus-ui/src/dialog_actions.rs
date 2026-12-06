use super::{DaedalusApp, FALLBACK_PANE_COLS, FALLBACK_PANE_ROWS};
use daedalus_proto::{Assignment, FailureTrace, PaneId, PaneRole, PaneStatus, WorkspaceId};
use daedalus_ui::bridge::{AssignmentLaunch, UiCommand};
use daedalus_ui::input::UiAction;
use daedalus_ui::settings::TerminalLaunchMode;
use daedalus_ui::state::{
    AgentPickerChoice, AgentPreset, AgentReplacement, ConnectionState, SessionAction,
    WorkspaceLaunchAction, WorktreeControl,
};

pub(super) struct RunnerFailureReview {
    workspace: WorkspaceId,
    pane: PaneId,
    ticket: uuid::Uuid,
    navigation: u64,
    origin: FailureReviewOrigin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureReviewOrigin {
    Sessions,
    WorkspaceRail,
}

impl DaedalusApp {
    pub(super) fn open_agent_picker(&mut self) {
        let current = self
            .state
            .pane_for_role(PaneRole::Agent)
            .and_then(|p| p.agent_preset)
            .unwrap_or(self.config.default_agent);
        self.state.open_picker_with(current);
        if let Some(workspace) = self.state.active_workspace_id {
            match self.saved_agent_assignments(workspace) {
                Ok(assignments) => self.state.picker.set_saved_agents(assignments),
                Err(error) => self.show_toast(error, true),
            }
        }
        if let Some(pane) = self.state.focused_pane_id()
            && self
                .state
                .panes
                .get(&pane)
                .is_some_and(|terminal| terminal.summary.role == PaneRole::Agent)
            && let Some(name) = self.state.terminal_label(pane)
        {
            self.state.picker.offer_focused_replacement(
                pane,
                self.state.terminal_navigation(),
                name,
            );
        }
        self.request_redraw();
    }

    pub(super) fn open_agent_replacement(&mut self, pane: PaneId, navigation: u64) {
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let current = self
            .state
            .panes
            .get(&pane)
            .and_then(|terminal| terminal.agent_preset)
            .unwrap_or(self.config.default_agent);
        let choice = |replacement| SessionAction::ReplaceAgent {
            workspace,
            pane,
            navigation,
            replacement,
        };
        let mut choices: Vec<_> = AgentPreset::ALL
            .into_iter()
            .map(|preset| choice(AgentReplacement::Preset(preset)))
            .collect();
        match self.saved_agent_assignments(workspace) {
            Ok(assignments) => choices.extend(
                assignments
                    .into_iter()
                    .map(|assignment| choice(AgentReplacement::Saved(assignment))),
            ),
            Err(error) => self.show_toast(error, true),
        }
        choices.push(SessionAction::ReplaceWithCustomAgent {
            workspace,
            pane,
            navigation,
        });
        self.open_session_choices(choices);
        if let Some(index) = AgentPreset::ALL
            .iter()
            .position(|preset| *preset == current)
        {
            self.state.action_palette.selected_index = index;
        }
    }

    fn saved_agent_assignments(&self, workspace: WorkspaceId) -> Result<Vec<Assignment>, String> {
        let mut assignments = self.project_setups.load(workspace)?;
        assignments.retain(|assignment| {
            assignment.role == PaneRole::Agent
                && (!self.project_setups.daemon_backed()
                    || self
                        .project_setups
                        .is_daemon_assignment(workspace, assignment))
        });
        Ok(assignments)
    }

    pub(super) fn agent_replacement_target_is_current(
        &self,
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
    ) -> bool {
        self.state
            .launch_selection_is_current(workspace, navigation)
            && self.state.panes.get(&pane).is_some_and(|target| {
                target.summary.workspace_id == workspace && target.summary.role == PaneRole::Agent
            })
    }

    fn confirm_agent_replacement(
        &mut self,
        workspace: WorkspaceId,
        pane: PaneId,
        navigation: u64,
        replacement: AgentReplacement,
    ) {
        if !self.agent_replacement_target_is_current(workspace, pane, navigation)
            || self.state.focused_pane_id() != Some(pane)
        {
            self.show_toast("The agent terminal changed. Reopen Terminal actions.", true);
            return;
        }
        if let AgentReplacement::Saved(assignment) = &replacement
            && !self.review_saved_agent(
                workspace,
                assignment,
                "The saved agent changed. Reopen Terminal actions.",
            )
        {
            return;
        }
        self.replace_agent(workspace, Some(pane), replacement);
    }

    fn review_saved_agent(
        &mut self,
        workspace: WorkspaceId,
        assignment: &Assignment,
        stale: &str,
    ) -> bool {
        let message = match self.saved_agent_assignments(workspace) {
            Ok(assignments) if assignments.contains(assignment) => return true,
            Ok(_) => stale.into(),
            Err(error) => error,
        };
        self.show_toast(message, true);
        false
    }

    pub(super) fn open_worktree_modal(&mut self) {
        let workspace = self.state.active_workspace();
        let repository = workspace
            .map(|workspace| workspace.root_dir.clone())
            .unwrap_or_else(|| self.folder_suggestion());
        let source_branch = workspace.and_then(|workspace| workspace.git_branch.clone());
        self.state.open_worktree_modal();
        self.state.worktree_modal.repository = Some(repository);
        self.state.worktree_modal.source_branch = source_branch;
        self.discover_worktrees();
        self.request_redraw();
    }

    pub(super) fn worktree_list_layout(
        &self,
        metrics: super::ViewportMetrics,
    ) -> daedalus_ui::layout::overlays::WorktreeListLayout {
        let worktree = &self.state.worktree_modal;
        daedalus_ui::layout::overlays::WorktreeListLayout::for_view(
            metrics.size.width as f32,
            metrics.size.height as f32,
            metrics.scale_factor,
            worktree.worktrees.len(),
            worktree.checkout_scroll,
        )
        .1
    }

    fn discover_worktrees(&mut self) {
        if !self.state.daemon_features.worktree_discovery
            || self.state.connection != ConnectionState::Connected
            || self.state.worktree_modal.discovery_pending
        {
            return;
        }
        let Some(repo_dir) = self.state.worktree_modal.repository.clone() else {
            return;
        };
        let session = self.state.worktree_modal.session();
        if self.send_command(UiCommand::DiscoverWorktrees { session, repo_dir }) {
            let modal = &mut self.state.worktree_modal;
            modal.discovery_pending = true;
            modal.discovery_error = None;
            modal.worktrees.clear();
            modal.reset_checkouts();
        }
    }

    fn open_existing_worktree(&mut self, path: Option<std::path::PathBuf>) {
        let modal = &self.state.worktree_modal;
        if self.state.connection != ConnectionState::Connected || !modal.open || modal.submitting {
            return;
        }
        let worktree = match path {
            Some(path) => modal.worktrees.iter().find(|tree| tree.path == path),
            None => modal.selected_worktree(),
        };
        let Some(worktree) = worktree else {
            return;
        };
        if let Some(id) = self
            .state
            .workspaces
            .iter()
            .find(|workspace| workspace.root_dir == worktree.path)
            .map(|workspace| workspace.id)
        {
            self.state.worktree_modal.close();
            self.activate_workspace(id);
        } else {
            let root_dir = worktree.path.clone();
            let name = root_dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Git worktree")
                .to_owned();
            if self.send_command(UiCommand::CreateWorkspace {
                root_dir,
                name,
                agent_preset: self.config.default_agent,
            }) {
                self.state.worktree_modal.close();
            }
        }
        self.request_redraw();
    }

    pub(super) fn open_close_modal_for_workspace(&mut self, workspace_id: WorkspaceId) {
        if self.state.open_close_modal_for_workspace(workspace_id) {
            self.request_redraw();
        }
    }

    pub(super) fn confirm_close_workspace(&mut self) {
        let Some(id) = self.state.close_modal.workspace_id else {
            self.state.close_modal.close();
            self.request_redraw();
            return;
        };
        if self.state.close_modal.submitting {
            return;
        }
        if self.state.connection != ConnectionState::Connected {
            self.request_redraw();
            return;
        }
        let Some(workspace) = self.state.workspaces.iter().find(|ws| ws.id == id) else {
            self.state.close_modal.close();
            self.request_redraw();
            return;
        };
        if self.state.close_modal.remove_worktree
            && self.state.close_modal.is_dirty
            && !self.state.close_modal.force_remove_worktree
        {
            self.state
                .close_modal
                .focus_control(daedalus_ui::state::CloseWorkspaceControl::Force, true);
            self.request_redraw();
            return;
        }
        let compose_down = self.state.close_modal.compose_down
            && daedalus_ui::state::CloseWorkspaceModalState::can_stop_compose(workspace);
        let remove_worktree = self.state.close_modal.remove_worktree;
        let force_remove_worktree = self.state.close_modal.force_remove_worktree;
        self.state.close_modal.submitting = self.send_command(UiCommand::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        });
        self.request_redraw();
    }

    fn activate_worktree_focus(&mut self) {
        match self.state.worktree_modal.focus {
            WorktreeControl::Branch | WorktreeControl::Intent | WorktreeControl::Create => {
                self.submit_worktree_modal()
            }
            WorktreeControl::Checkouts if self.state.worktree_modal.discovery_error.is_some() => {
                self.discover_worktrees()
            }
            WorktreeControl::Checkouts => self.open_existing_worktree(None),
            WorktreeControl::Cancel => self.state.worktree_modal.close(),
        }
        self.request_redraw();
    }

    pub(super) fn submit_worktree_modal(&mut self) {
        let modal = &self.state.worktree_modal;
        if self.state.connection != ConnectionState::Connected || !modal.open || modal.submitting {
            return;
        }
        let Some(repo_dir) = self.state.worktree_modal.repository.clone() else {
            return;
        };
        let Some(branch) = self.state.worktree_modal.branch_for_submit() else {
            self.state.worktree_modal.focus = WorktreeControl::Branch;
            self.request_redraw();
            return;
        };
        if self.send_command(UiCommand::CreateWorktreeWorkspace {
            session: self.state.worktree_modal.session(),
            repo_dir,
            branch,
            intent: self.state.worktree_modal.intent,
            default_agent: self.config.default_agent,
        }) {
            self.state.worktree_modal.start_submission();
        }
        self.request_redraw();
    }

    fn confirm_agent_picker(&mut self, add: bool) {
        let picker = &mut self.state.picker;
        if !picker.open {
            return;
        }
        let choice = picker.choices().get(picker.selected_index).cloned();
        let target = picker.target;
        picker.close();
        let Some((workspace_id, old_pane_id)) =
            target.filter(|(id, _)| self.state.active_workspace_id == Some(*id))
        else {
            self.show_toast("Open a workspace to launch an agent.", true);
            return;
        };
        if !add && self.state.pane_id_for_role(PaneRole::Agent) != old_pane_id {
            self.show_toast("The agent terminal changed. Open the picker again.", true);
            return;
        }
        match choice {
            Some(AgentPickerChoice::ReplaceFocused {
                pane, navigation, ..
            }) => {
                if !self.agent_replacement_target_is_current(workspace_id, pane, navigation)
                    || self.state.focused_pane_id() != Some(pane)
                {
                    self.show_toast("The agent terminal changed. Reopen Add agent.", true);
                    return;
                }
                self.open_agent_replacement(pane, navigation);
            }
            Some(AgentPickerChoice::Preset(preset)) if add => {
                let (cols, rows) = self.terminal_pane_size(PaneRole::Agent);
                let navigation = self.state.advance_terminal_navigation();
                self.send_command(UiCommand::AddAgent {
                    workspace_id,
                    preset,
                    cols,
                    rows,
                    navigation,
                });
                self.state.focused_role = PaneRole::Agent;
            }
            Some(AgentPickerChoice::Preset(preset)) => {
                self.replace_agent(workspace_id, old_pane_id, AgentReplacement::Preset(preset));
            }
            Some(AgentPickerChoice::Custom) => {
                let replace = if add { None } else { old_pane_id };
                self.open_custom_agent(workspace_id, replace, self.state.terminal_navigation());
            }
            Some(AgentPickerChoice::Saved(assignment)) => {
                if !self.review_saved_agent(
                    workspace_id,
                    &assignment,
                    "The saved agent changed. Reopen Add agent.",
                ) {
                    return;
                }
                if add {
                    let launch = if self
                        .project_setups
                        .is_daemon_assignment(workspace_id, &assignment)
                    {
                        AssignmentLaunch::ReviewedAssignment
                    } else {
                        AssignmentLaunch::Direct
                    };
                    if !self.launch_assignment(workspace_id, assignment, launch) {
                        self.show_toast("Reconnect to launch the saved agent.", true);
                    }
                } else {
                    self.replace_agent(
                        workspace_id,
                        old_pane_id,
                        AgentReplacement::Saved(assignment),
                    );
                }
            }
            None => {}
        }
        self.request_redraw();
    }

    fn open_custom_agent(
        &mut self,
        workspace: WorkspaceId,
        replace: Option<PaneId>,
        navigation: u64,
    ) {
        let mode = replace.map_or(
            TerminalLaunchMode::AddAgent,
            TerminalLaunchMode::ReplaceAgent,
        );
        self.state
            .settings
            .open_terminal_launch(workspace, mode, navigation, Vec::new());
        self.request_redraw();
    }

    pub(super) fn open_terminal_form(&mut self) {
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        if self.state.connection != ConnectionState::Connected {
            self.show_toast("Reconnect to add a terminal.", true);
            return;
        }
        let mode = TerminalLaunchMode::AddTerminal(self.state.focused_role);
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

    fn replace_agent(
        &mut self,
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        replacement: AgentReplacement,
    ) {
        let (cols, rows) = self.terminal_pane_size(PaneRole::Agent);
        let navigation = self.state.advance_terminal_navigation();
        self.send_command(match replacement {
            AgentReplacement::Preset(preset) => UiCommand::ReplaceAgentPreset {
                workspace_id,
                old_pane_id,
                preset,
                cols,
                rows,
                navigation,
            },
            AgentReplacement::Saved(assignment) => UiCommand::ReplaceSavedAgent {
                workspace_id,
                old_pane_id,
                assignment,
                cols,
                rows,
                navigation,
            },
        });
        self.state.focused_role = PaneRole::Agent;
        self.request_redraw();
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
            (Sessions, true),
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
            WorkspaceLaunchAction::Sessions => self.open_sessions(),
            WorkspaceLaunchAction::AddTerminal => self.open_terminal_form(),
            WorkspaceLaunchAction::RunTests => self.run_saved_tests(),
            WorkspaceLaunchAction::ProjectActions => {
                self.handle_dialog_action(UiAction::ToggleActionPalette);
            }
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
                self.ensure_active_workspace_panes();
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
                let (assignments, currently_saved) = match self.session_launches(workspace) {
                    Ok(current) => current,
                    Err(error) => {
                        self.show_toast(error, true);
                        return;
                    }
                };
                if saved != currently_saved || !assignments.contains(&assignment) {
                    self.show_toast("Saved sessions changed. Open Launch again.", false);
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
                if workspace != expected_workspace {
                    self.show_toast(
                        "The active workspace changed. Open Saved runners again.",
                        true,
                    );
                    return;
                }
                match self.project_setups.load(workspace) {
                    Ok(entries) if entries.contains(&assignment) => {}
                    Ok(_) => {
                        self.show_toast(
                            "The saved runner changed. Open Saved runners again.",
                            true,
                        );
                        return;
                    }
                    Err(error) => {
                        self.show_toast(error, true);
                        return;
                    }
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
            SessionAction::Terminal { .. } | SessionAction::WorkspaceActivity { .. } => {
                unreachable!()
            }
        };
        if !sent {
            self.show_toast("Reconnect to manage sessions.", true);
        }
    }

    pub(super) fn has_runner_failure(&self, workspace: WorkspaceId, pane: PaneId) -> bool {
        self.state.panes.get(&pane).is_some_and(|pane| {
            let summary = &pane.summary;
            summary.workspace_id == workspace
                && summary.role == PaneRole::Runner
                && summary.has_failure_trace
        })
    }

    pub(super) fn request_runner_failure_review(
        &mut self,
        workspace: WorkspaceId,
        pane: PaneId,
        origin: FailureReviewOrigin,
    ) -> bool {
        let ticket = uuid::Uuid::new_v4();
        if !self.send_command(UiCommand::InspectFailureTrace {
            pane_id: pane,
            ticket,
        }) {
            return false;
        }
        self.runner_failure_ticket = Some(RunnerFailureReview {
            workspace,
            pane,
            ticket,
            navigation: self.state.terminal_navigation(),
            origin,
        });
        true
    }

    pub(super) fn receive_runner_failure(
        &mut self,
        pane: PaneId,
        ticket: uuid::Uuid,
        result: Result<Option<FailureTrace>, String>,
    ) {
        let Some(review) = self
            .runner_failure_ticket
            .take_if(|review| (review.pane, review.ticket) == (pane, ticket))
        else {
            return;
        };
        if !self
            .state
            .launch_selection_is_current(review.workspace, review.navigation)
            || !self.has_runner_failure(review.workspace, pane)
            || self.state.has_input_overlay()
            || daedalus_ui::agent_board::is_visible(&self.state)
            || (review.origin == FailureReviewOrigin::WorkspaceRail
                && self
                    .state
                    .active_workspace()
                    .and_then(|workspace| self.state.sidebar_failed_runner(workspace))
                    != Some(pane))
        {
            return;
        }
        match result {
            Ok(Some(trace)) if trace.pane_id == pane => {
                self.state.open_runner_report(review.workspace, trace);
                if review.origin == FailureReviewOrigin::WorkspaceRail {
                    self.state.settings.output_opener =
                        Some(daedalus_ui::state::OutputOpener::FailedRun {
                            workspace: review.workspace,
                            pane,
                            navigation: review.navigation,
                        });
                }
                self.request_redraw();
            }
            Ok(_) => self.show_toast("This Runner failure is no longer available.", false),
            Err(error) => self.show_toast(error, true),
        }
    }

    pub(super) fn confirm_workspace_action(&mut self) {
        let selected = self.state.action_palette.selected_index;
        if self.state.action_palette.global {
            let action = self.state.action_palette.commands.get(selected).copied();
            if let Some(action) = action {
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

    pub(super) fn handle_dialog_action(&mut self, action: UiAction) {
        match action {
            UiAction::ToggleActionPalette => {
                if self.state.action_palette.open {
                    self.state.action_palette.close();
                } else {
                    self.pointer.end_drag();
                    self.state.open_action_palette();
                }
                self.request_redraw();
            }
            UiAction::ToggleCommandPalette => {
                if self.state.action_palette.open && self.state.action_palette.global {
                    self.state.action_palette.close();
                } else {
                    self.pointer.end_drag();
                    self.state.open_action_palette();
                    self.state.action_palette.global = true;
                    self.state.action_palette.commands = self.state.global_palette_commands();
                    self.state.action_palette.context =
                        (self.state.active_workspace_id, self.state.focused_pane_id());
                }
                self.request_redraw();
            }
            UiAction::CommandPaletteText(ref text) if self.state.action_palette.global => {
                self.state.action_palette.edit_query(Some(text));
                self.state.action_palette.commands = self.state.global_palette_commands();
                self.request_redraw();
            }
            UiAction::CommandPaletteBackspace if self.state.action_palette.global => {
                self.state.action_palette.edit_query(None);
                self.state.action_palette.commands = self.state.global_palette_commands();
                self.request_redraw();
            }
            UiAction::CommandPaletteSetQuery(query) if self.state.action_palette.global => {
                self.state.action_palette.set_query(query);
                self.state.action_palette.commands = self.state.global_palette_commands();
                self.request_redraw();
            }
            UiAction::CommandPaletteFocusQuery if self.state.action_palette.global => {
                self.state.action_palette.query_focused = true;
                self.request_redraw();
            }
            UiAction::CommandPaletteCycleFocus if self.state.action_palette.global => {
                let palette = &mut self.state.action_palette;
                if !palette.commands.is_empty() {
                    palette.query_focused = !palette.query_focused;
                    self.request_redraw();
                }
            }
            UiAction::CommandPaletteText(_)
            | UiAction::CommandPaletteBackspace
            | UiAction::CommandPaletteSetQuery(_)
            | UiAction::CommandPaletteFocusQuery
            | UiAction::CommandPaletteCycleFocus => {}
            UiAction::ActionPaletteUp | UiAction::ActionPaletteDown => {
                let count = self.state.palette_len();
                if count > 0 {
                    self.state.action_palette.query_focused = false;
                }
                if action == UiAction::ActionPaletteUp {
                    self.state.action_palette.move_up(count);
                } else {
                    self.state.action_palette.move_down(count);
                }
                self.request_redraw();
            }
            UiAction::ActionPaletteBoundary { end } if !self.state.action_palette.global => {
                let count = self.state.palette_len();
                self.state.action_palette.selected_index =
                    if end { count.saturating_sub(1) } else { 0 };
                self.request_redraw();
            }
            UiAction::ActionPaletteConfirm => self.confirm_workspace_action(),
            UiAction::ActionPaletteCancel => {
                let origin = self.state.action_palette.workspace_launch_origin;
                self.state.action_palette.close();
                if let Some((workspace, action)) = origin
                    && self.state.active_workspace_id == Some(workspace)
                    && self.state.connection == ConnectionState::Connected
                {
                    self.open_workspace_actions();
                    if let Some(actions) = &self.state.action_palette.session_actions
                        && let Some(index) = actions.iter().position(|choice| {
                            *choice == SessionAction::Workspace { workspace, action }
                        })
                    {
                        self.state.action_palette.selected_index = index;
                    }
                }
                self.request_redraw();
            }
            UiAction::ToggleAgentPicker => {
                if self.state.picker.open {
                    self.state.picker.close();
                    self.request_redraw();
                } else {
                    self.open_agent_picker();
                }
            }
            UiAction::ToggleWorktreeModal => {
                if self.state.worktree_modal.open {
                    self.state.worktree_modal.close();
                    self.request_redraw();
                } else {
                    self.open_worktree_modal();
                }
            }
            UiAction::OpenCloseWorkspaceModal => {
                if let Some(ws_id) = self.state.active_workspace_id {
                    self.open_close_modal_for_workspace(ws_id);
                } else {
                    self.show_toast("No active workspace to close", true);
                }
            }
            UiAction::PickerUp => {
                self.state.picker.move_up();
                self.request_redraw();
            }
            UiAction::PickerDown => {
                self.state.picker.move_down();
                self.request_redraw();
            }
            UiAction::PickerConfirm | UiAction::PickerAdd => {
                self.confirm_agent_picker(action == UiAction::PickerAdd);
            }
            UiAction::PickerCancel => {
                self.state.picker.close();
                self.request_redraw();
            }
            UiAction::WorktreeCycle(direction) => {
                let capacity = self
                    .viewport_metrics()
                    .map_or(1, |metrics| self.worktree_list_layout(metrics).capacity);
                let modal = &mut self.state.worktree_modal;
                modal.advance_worktree(direction);
                modal.reveal_selected_checkout(capacity);
                self.request_redraw();
            }
            UiAction::WorktreeOpenExisting => self.open_existing_worktree(None),
            UiAction::WorktreeOpenCheckout(path) => self.open_existing_worktree(Some(path)),
            UiAction::WorktreeRefresh => {
                self.discover_worktrees();
                self.request_redraw();
            }
            UiAction::WorktreeModalText(text) => {
                if self.state.worktree_modal.focus == WorktreeControl::Branch {
                    self.state.worktree_modal.push_text(&text);
                }
                self.request_redraw();
            }
            UiAction::WorktreeModalSetText(text) => {
                self.state.worktree_modal.set_text(text);
                self.request_redraw();
            }
            UiAction::WorktreeModalBackspace => {
                if self.state.worktree_modal.focus == WorktreeControl::Branch {
                    self.state.worktree_modal.pop_char();
                }
                self.request_redraw();
            }
            UiAction::WorktreeSelectBranch(intent) => {
                self.state.worktree_modal.intent = Some(intent);
                self.state.worktree_modal.focus = WorktreeControl::Intent;
                self.request_redraw();
            }
            UiAction::WorktreeCycleFocus(backwards) => {
                let modal = &self.state.worktree_modal;
                let checkouts_enabled = self.state.daemon_features.worktree_discovery
                    && self.state.connection == ConnectionState::Connected
                    && !modal.submitting
                    && (!modal.worktrees.is_empty() || modal.discovery_error.is_some());
                let create_enabled = self.state.can_create_worktree();
                let capacity = self
                    .viewport_metrics()
                    .map_or(1, |metrics| self.worktree_list_layout(metrics).capacity);
                let modal = &mut self.state.worktree_modal;
                modal.cycle_focus(backwards, checkouts_enabled, create_enabled);
                if modal.focus == WorktreeControl::Checkouts {
                    modal.reveal_selected_checkout(capacity);
                }
                self.request_redraw();
            }
            UiAction::WorktreeFocus(control) => {
                self.state.worktree_modal.focus = control;
                self.request_redraw();
            }
            UiAction::WorktreeFocusCheckout(path) => {
                let modal = &mut self.state.worktree_modal;
                if let Some(index) = modal
                    .worktrees
                    .iter()
                    .position(|checkout| checkout.path == path)
                {
                    modal.worktree_index = index;
                    modal.focus = WorktreeControl::Checkouts;
                    self.request_redraw();
                }
            }
            UiAction::WorktreeActivateFocus => self.activate_worktree_focus(),
            UiAction::WorktreeMoveBranch(direction) => {
                let modal = &mut self.state.worktree_modal;
                if modal.focus == WorktreeControl::Intent {
                    modal.intent = Some(
                        daedalus_ui::state::WorktreeModalState::BRANCH_INTENTS
                            [usize::from(direction > 0)],
                    );
                    self.request_redraw();
                }
            }
            UiAction::WorktreeModalConfirm => self.submit_worktree_modal(),
            UiAction::WorktreeModalCancel => {
                self.state.worktree_modal.close();
                self.request_redraw();
            }
            UiAction::CloseModalToggleCompose => {
                self.state.close_modal.toggle_compose();
                self.request_redraw();
            }
            UiAction::CloseModalToggleWorktree => {
                self.state.close_modal.toggle_worktree();
                self.request_redraw();
            }
            UiAction::CloseModalToggleForce => {
                self.state.close_modal.toggle_force();
                self.request_redraw();
            }
            UiAction::CloseModalConfirm => self.confirm_close_workspace(),
            UiAction::CloseModalActivate => {
                let connected = self.state.connection == ConnectionState::Connected;
                if let Some(control) = self.state.close_modal.focused_control(connected) {
                    self.handle_dialog_action(control.action());
                }
            }
            UiAction::CloseModalCycleFocus(backwards) => {
                let connected = self.state.connection == ConnectionState::Connected;
                self.state.close_modal.cycle_focus(backwards, connected);
                self.request_redraw();
            }
            UiAction::CloseModalFocus(control) => {
                let connected = self.state.connection == ConnectionState::Connected;
                self.state.close_modal.focus_control(control, connected);
                self.request_redraw();
            }
            UiAction::CloseModalCancel => {
                if self.state.close_modal.submitting {
                    return;
                }
                self.state.close_modal.close();
                self.request_redraw();
            }
            _ => unreachable!("action routed to the wrong handler"),
        }
    }
}
