use super::{AppState, CommandGroup, ConnectionState, GlobalCommand};
use crate::agent_preset::AgentPreset;
use daedalus_proto::{PaneRole, WorkspaceId};

impl AppState {
    pub fn files_pane(&self) -> Option<daedalus_proto::PaneId> {
        let id = self.focused_pane_id()?;
        let pane = &self.panes.get(&id)?.summary;
        (self.daemon_features.files
            && self.connection == ConnectionState::Connected
            && self.active_workspace_id == Some(pane.workspace_id)
            && pane.status.process_label().is_some())
        .then_some(id)
    }

    pub fn global_palette_commands(&self) -> Vec<GlobalCommand> {
        use super::inbox::AgentJump;
        use crate::input::UpdateCommand;
        use GlobalCommand::*;
        if self.action_palette.inbox {
            return self.inbox.commands(&self.action_palette.query);
        }

        let workspace = self.active_workspace().is_some();
        let connected = self.connection == ConnectionState::Connected;
        let board = self.agent_board_visible();
        let terminal = !board && self.focused_pane_id().is_some();
        let image_selected = self.image_preview_selected();
        // The team commands follow the open board's workspace: a team that runs, or none.
        let team =
            (connected && workspace && self.agent_board.workspace == self.active_workspace_id)
                .then(|| {
                    self.agent_board
                        .snapshot
                        .as_ref()
                        .map(|board| board.team.is_some())
                })
                .flatten();
        let query = self.action_palette.query.trim().to_lowercase();
        let mut commands: Vec<_> = [
            (Terminals, board),
            (NewWorkspace, true),
            (WorkspaceSettings, true),
            (AgentBoard, workspace && !board),
            (AgentInbox, connected),
            (JumpAgent(AgentJump::Next), connected),
            (JumpAgent(AgentJump::Previous), connected),
            (StartTeam(team == Some(true)), team.is_some()),
            (AddAgent, team == Some(false)),
            (StopTeam, team == Some(true)),
            (NewWorktree, connected && workspace),
            (Files, !board && self.files_pane().is_some()),
            (
                Changes,
                !board && self.daemon_features.changes && self.files_pane().is_some(),
            ),
            (WorkspaceActions, connected && workspace),
            (
                WorkspaceActivity,
                connected && workspace && self.daemon_features.workspace_activity,
            ),
            (
                Recovery,
                connected && workspace && self.daemon_features.recovery,
            ),
            (WorkspaceSessions, connected && workspace),
            (RunTests, self.active_test_workspace().is_some()),
            (NextWorkspace, self.workspaces.len() > 1),
            (PreviousWorkspace, self.workspaces.len() > 1),
            (
                StopWorkspace,
                connected && self.active_stoppable_workspace().is_some(),
            ),
            (
                StartWorkspace,
                connected && self.active_startable_workspace().is_some(),
            ),
            (
                MoveProjectUp,
                connected && self.moved_project_order(true).is_some(),
            ),
            (
                MoveProjectDown,
                connected && self.moved_project_order(false).is_some(),
            ),
            (
                SidebarPanel(crate::sidebar_panel::SidebarPanel::Details),
                workspace,
            ),
            (
                SidebarPanel(crate::sidebar_panel::SidebarPanel::RecentActions),
                workspace,
            ),
            (SearchTerminal, connected && terminal),
            (AddTerminal, connected && workspace),
            (ToggleTerminalLayout, workspace && !board),
            (
                ResizeTerminalSplits,
                workspace && !board && !self.zoomed() && self.task().is_none(),
            ),
            (
                TakeTerminalResizeOwnership,
                connected && terminal && self.terminal_resize_ownership,
            ),
            (
                ShowImagePreview,
                !board && self.image_preview_tab().is_some(),
            ),
            (CloseTerminal, connected && terminal && !image_selected),
            (CloseImagePreview, terminal && image_selected),
            (ForwardControlK, connected && terminal),
            (SwitchTheme(self.theme()), true),
            (Machines, true),
            (ReloadPersonalization, true),
            (TestDesktopNotification, true),
            (ToggleWorkspaceSidebar, true),
            (ClientUpdate(UpdateCommand::Check), true),
            (ClientUpdate(UpdateCommand::Stable), true),
            (ClientUpdate(UpdateCommand::Preview), true),
            (ClientUpdate(UpdateCommand::Download), true),
            (ClientUpdate(UpdateCommand::Restart), true),
            (ClientUpdate(UpdateCommand::Daemon), true),
            (ClientUpdate(UpdateCommand::StageDaemon), true),
            (ClientUpdate(UpdateCommand::Notes), true),
            (ClientUpdate(UpdateCommand::ReplayNotes), true),
            (ClientUpdate(UpdateCommand::Status), true),
            (ClientUpdate(UpdateCommand::Manual), true),
            (ClientUpdate(UpdateCommand::Notify), true),
            (ClientUpdate(UpdateCommand::Automatic), true),
            (ClientUpdate(UpdateCommand::PackageManager), true),
        ]
        .into_iter()
        .filter_map(|(command, enabled)| (enabled && command.matches(&query)).then_some(command))
        .collect();
        if connected
            && let Some(index) = query
                .strip_prefix("agent ")
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n > 0)
        {
            commands.push(JumpAgent(AgentJump::Index(index)));
        }
        commands.sort_by_key(|command| match command.group() {
            CommandGroup::Terminal => u8::from(!terminal),
            CommandGroup::Workspace => u8::from(terminal),
            CommandGroup::App => 2,
        });
        commands
    }

    /// The active workspace when it has running terminals or containers for Stop workspace.
    pub fn active_stoppable_workspace(&self) -> Option<&super::WorkspaceView> {
        self.active_workspace().filter(|ws| {
            self.workspace_has_running_terminals(ws) || running_container_count(ws) > 0
        })
    }

    /// The active workspace when Start workspace applies: the user stopped it, or every
    /// terminal is gone or exited and no default terminals are about to start.
    pub fn active_startable_workspace(&self) -> Option<&super::WorkspaceView> {
        self.active_workspace().filter(|ws| {
            !self.spawning_workspaces.contains(&ws.id)
                && (ws.stopped
                    || (!ws.needs_default_panes() && !self.workspace_has_running_terminals(ws)))
        })
    }

    fn workspace_has_running_terminals(&self, ws: &super::WorkspaceView) -> bool {
        self.running_terminal_count(ws) > 0
    }

    fn running_terminal_count(&self, ws: &super::WorkspaceView) -> usize {
        self.workspace_panes(ws)
            .filter(|pane| !matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. }))
            .count()
    }

    /// Whether the Stop workspace confirmation for `id` still applies: connected, still
    /// the active workspace, and still running terminals or containers.
    pub fn can_stop_workspace(&self, id: WorkspaceId) -> bool {
        self.connection == ConnectionState::Connected
            && self
                .active_stoppable_workspace()
                .is_some_and(|ws| ws.id == id)
    }

    /// Closes the Stop workspace confirmation once stopping no longer applies, which is
    /// also how a successful stop closes it.
    pub fn refresh_stop_workspace_modal(&mut self) {
        if self
            .stop_workspace_modal
            .target
            .is_some_and(|id| !self.can_stop_workspace(id))
        {
            self.stop_workspace_modal.close();
        }
    }

    fn stopping_workspace(&self) -> Option<&super::WorkspaceView> {
        let target = self.stop_workspace_modal.target?;
        self.workspaces.iter().find(|ws| ws.id == target)
    }

    pub fn stopping_workspace_title(&self) -> Option<String> {
        let ws = self.stopping_workspace()?;
        Some(format!(
            "Stop {}?",
            crate::workspace_labels::workspace_display_label(ws, &self.workspaces)
        ))
    }

    pub fn stopping_workspace_notice(&self) -> Option<String> {
        let ws = self.stopping_workspace()?;
        let terminals = match self.running_terminal_count(ws) {
            0 => None,
            1 => Some("1 running terminal".to_string()),
            count => Some(format!("{count} running terminals")),
        };
        let compose = ws.compose_project_name.is_some();
        Some(match (terminals, compose) {
            (Some(terminals), true) => format!(
                "This stops {terminals} and runs docker compose stop. \
                 Containers and volumes are kept. Stop deletes recovery entries and saved history."
            ),
            (None, true) => {
                let count = running_container_count(ws);
                let containers = if count == 1 {
                    "1 running container".to_string()
                } else {
                    format!("{count} running containers")
                };
                format!(
                    "This runs docker compose stop for {containers}. \
                     Containers and volumes are kept. Stop deletes recovery entries and saved history."
                )
            }
            (Some(terminals), false) => {
                format!("This stops {terminals}. Stop deletes recovery entries and saved history.")
            }
            (None, false) => "Stop deletes recovery entries and saved history.".to_string(),
        })
    }

    /// The repository order after moving the active workspace's project one group up or
    /// down, or `None` when it is already at that edge or belongs to no repository.
    pub fn moved_project_order(&self, up: bool) -> Option<Vec<std::path::PathBuf>> {
        let groups: Vec<_> = crate::workspace_labels::repository_groups(&self.workspaces)
            .into_iter()
            .map(|(repository, _)| repository)
            .collect();
        let active = self.active_workspace()?.project.repository.as_deref();
        crate::workspace_labels::moved_project_order(&groups, active, up)
    }

    pub fn refresh_command_palette(&mut self) {
        if !self.action_palette.open || !self.action_palette.global {
            return;
        }
        if self.action_palette.inbox {
            self.rebuild_inbox();
        }
        let context = (self.active_workspace_id, self.focused_pane_id());
        let commands = self.global_palette_commands();
        let palette = &mut self.action_palette;
        let selected = palette.commands.get(palette.selected_index);
        let pane_changed = context.1 != palette.context.1;
        let selection = selected
            .filter(|command| !pane_changed || command.group() != CommandGroup::Terminal)
            .filter(|_| palette.inbox || context.0 == palette.context.0)
            .and_then(|selected| commands.iter().position(|command| command == selected));
        if palette.inbox && selected.is_some() && selection.is_none() {
            palette.inbox_selection_removed = true;
        }
        palette.context = context;
        palette.commands = commands;
        palette.selected_index = selection.unwrap_or_default();
        if selection.is_none() {
            palette.query_focused = true;
        }
    }

    pub fn terminal_tool_enabled(&self, tool: crate::layout::types::TerminalTool) -> bool {
        use crate::layout::types::TerminalTool;
        let Some(pane) = self.pane_at(self.focused_role) else {
            return false;
        };
        let connected = self.connection == ConnectionState::Connected;
        match tool {
            TerminalTool::Find => connected,
            TerminalTool::Older => {
                connected
                    && (pane.scrollback_len > 0
                        || pane.viewport_rows.len() > pane.history_page_rows())
            }
            TerminalTool::Live => !pane.follows_live() || pane.requested_scroll_offset != 0,
            TerminalTool::Actions => true,
            TerminalTool::TakeSize => connected && self.terminal_resize_ownership,
        }
    }

    pub fn palette_len(&self) -> usize {
        if self.action_palette.global {
            return self.action_palette.commands.len();
        }
        self.action_palette
            .session_actions
            .as_ref()
            .map_or(self.action_palette.manifest_actions.len(), Vec::len)
    }

    /// Replaces the global palette query and recomputes the commands that match it.
    pub fn set_palette_query(&mut self, query: String) {
        self.inbox.notice = None;
        self.inbox.opening = None;
        self.inbox.pending_agent = None;
        self.action_palette.set_query(query);
        if self.action_palette.inbox {
            self.inbox.query.clone_from(&self.action_palette.query);
        }
        if !self.action_palette.global {
            self.action_palette.filter_session_choices();
            return;
        }
        self.action_palette.commands = self.global_palette_commands();
    }

    /// Appends to (or, with `None`, backspaces) the global palette query and
    /// recomputes the commands that match it.
    pub fn edit_palette_query(&mut self, append: Option<&str>) {
        self.inbox.notice = None;
        self.inbox.opening = None;
        self.inbox.pending_agent = None;
        self.action_palette.edit_query(append);
        if self.action_palette.inbox {
            self.inbox.query.clone_from(&self.action_palette.query);
        }
        if !self.action_palette.global {
            self.action_palette.filter_session_choices();
            return;
        }
        self.action_palette.commands = self.global_palette_commands();
    }

    pub fn open_action_palette(&mut self) {
        self.picker.close();
        self.worktree_modal.close();
        self.close_modal.close();
        self.close_search();
        self.action_palette.open();
        self.action_palette.context.0 = self.active_workspace_id;
        self.action_palette.manifest_actions = self.active_actions().to_vec();
    }

    /// Opens the Agent preset picker modal while ensuring other modals are closed.
    pub fn open_picker_with(&mut self, preset: AgentPreset) {
        self.worktree_modal.close();
        self.close_modal.close();
        self.action_palette.close();
        self.picker.open_with(preset);
        self.picker.set_target(
            self.active_workspace_id
                .map(|id| (id, self.pane_id_for_role(PaneRole::Agent))),
        );
    }

    /// Opens the Git worktree creator modal while ensuring other modals are closed.
    pub fn open_worktree_modal(&mut self) {
        self.action_palette.close();
        self.picker.close();
        self.close_modal.close();
        self.worktree_modal.open();
    }

    /// Toggles the Git worktree creator modal, closing other modals if opening.
    #[cfg(test)]
    pub fn toggle_worktree_modal(&mut self) {
        if self.worktree_modal.open {
            self.worktree_modal.close();
        } else {
            self.open_worktree_modal();
        }
    }

    /// Opens the Close Workspace confirmation modal for `workspace_id`, closing other modals/search.
    pub fn open_close_modal_for_workspace(&mut self, workspace_id: WorkspaceId) -> bool {
        let Some(ws) = self
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace_id)
            .cloned()
        else {
            return false;
        };
        self.action_palette.close();
        self.picker.close();
        self.worktree_modal.close();
        self.close_search();
        self.close_modal.open_for_workspace(&ws);
        self.close_modal.workspace_name =
            crate::workspace_labels::workspace_display_label(&ws, &self.workspaces);
        true
    }
}

/// Containers of the workspace's Compose project that are running, healthy or not:
/// Stop workspace has something to stop while any of them runs.
fn running_container_count(ws: &super::WorkspaceView) -> usize {
    ws.containers
        .iter()
        .filter(|container| container.state.eq_ignore_ascii_case("running"))
        .count()
}
