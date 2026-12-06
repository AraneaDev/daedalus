use super::DaedalusApp;
use daedalus_proto::{Assignment, PaneId, PaneRole, WorkspaceId};
use daedalus_ui::bridge::{AssignmentLaunch, UiCommand};
use daedalus_ui::settings::TerminalLaunchMode;
use daedalus_ui::state::{AgentPickerChoice, AgentPreset, AgentReplacement, SessionAction};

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

    pub(super) fn confirm_agent_replacement(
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

    pub(super) fn confirm_agent_picker(&mut self, add: bool) {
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

    pub(super) fn open_custom_agent(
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
}
