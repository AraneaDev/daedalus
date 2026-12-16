use super::{AppState, ConnectionState, WorkspaceView};
use daedalus_proto::{
    AgentState, ContainerHealth, GitWorkspaceStatus, PaneId, PaneRole, PaneStatus, PaneSummary,
    PortMapping, WorkspaceId,
};

impl AppState {
    /// Returns an active workspace whose default panes need starting or resuming.
    pub fn active_dormant_workspace(&self) -> Option<&WorkspaceView> {
        self.active_workspace()
            .filter(|ws| ws.needs_default_panes() && !self.spawning_workspaces.contains(&ws.id))
    }

    /// Marks `workspace_id` as having an in-flight `EnsureWorkspacePanes` request.
    /// Returns `true` if it was not already marked.
    pub fn mark_workspace_spawning(&mut self, workspace_id: WorkspaceId) -> bool {
        self.spawning_workspaces.insert(workspace_id)
    }

    pub fn finish_workspace_spawning(&mut self, workspace_id: WorkspaceId, complete: bool) {
        if complete && let Some(ws) = self.workspaces.iter_mut().find(|ws| ws.id == workspace_id) {
            ws.default_panes_pending = Some(false);
        }
        self.spawning_workspaces.remove(&workspace_id);
    }

    pub(super) fn retire_workspace_navigation(&mut self) {
        self.clear_substitution();
        self.main_override = None;
        self.terminal_tab_scroll = None;
        self.image_preview.current = None;
        self.picker.close();
        self.worktree_modal.close();
        self.terminal_close_modal.close();
        self.stop_workspace_modal.close();
        self.advance_terminal_navigation();
    }

    pub(crate) fn sidebar_groups(&self) -> Vec<(Option<&std::path::Path>, Vec<usize>)> {
        let mut groups = crate::workspace_labels::repository_groups(&self.workspaces);
        if !self.sidebar.workspace_ranks.is_empty() {
            for (_, indices) in &mut groups {
                indices.sort_by_key(|i| {
                    self.sidebar
                        .workspace_ranks
                        .get(&self.workspaces[*i].id)
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            }
        }
        groups
    }

    pub fn workspace_group_order(&self, item: WorkspaceId) -> Vec<uuid::Uuid> {
        let Some(ws) = self
            .workspaces
            .iter()
            .find(|ws| ws.id == item && ws.project.repository.is_some())
        else {
            return vec![];
        };
        self.workspaces_in_sidebar_order()
            .into_iter()
            .filter(|other| other.project.repository == ws.project.repository)
            .map(|other| other.id.0)
            .collect()
    }

    pub fn move_workspace_before(&mut self, item: WorkspaceId, before: Option<WorkspaceId>) {
        let order = self.workspace_group_order(item);
        let moved = super::tasks::move_before(&order, item.0, before.map(|id| id.0));
        if order != moved {
            for (rank, id) in moved.into_iter().enumerate() {
                self.sidebar.workspace_ranks.insert(WorkspaceId(id), rank);
            }
        }
    }

    pub fn workspaces_in_sidebar_order(&self) -> Vec<&WorkspaceView> {
        self.sidebar_groups()
            .into_iter()
            .flat_map(|(_, indices)| indices)
            .map(|index| &self.workspaces[index])
            .collect()
    }

    /// Select the current workspace's failure first, then advance through failures in sidebar order.
    pub fn next_failed_workspace(&self) -> Option<WorkspaceId> {
        let order = self.workspaces_in_sidebar_order();
        let start = order
            .iter()
            .position(|ws| Some(ws.id) == self.active_workspace_id)
            .map_or(0, |current| {
                let failure = self.failed_runner(order[current]);
                current + usize::from(failure.is_some() && failure == self.focused_pane_id())
            });
        order[start..]
            .iter()
            .chain(&order[..start])
            .find(|ws| self.failed_runner(ws).is_some())
            .map(|ws| ws.id)
    }

    /// Cycles the active workspace forward (`delta > 0`) or backward (`delta < 0`), wrapping cleanly.
    #[cfg(test)]
    pub fn cycle_workspace(&mut self, delta: isize) -> Option<WorkspaceId> {
        let next = self.adjacent_workspace(delta)?;
        self.select_workspace(next);
        Some(next)
    }

    pub fn adjacent_workspace(&self, delta: isize) -> Option<WorkspaceId> {
        let order = self.workspaces_in_sidebar_order();
        let len = order.len();
        if len == 0 {
            return None;
        }
        let next_idx = match self
            .active_workspace_id
            .and_then(|id| order.iter().position(|ws| ws.id == id))
        {
            Some(idx) => (idx + delta.rem_euclid(len as isize) as usize) % len,
            None if delta < 0 => len - 1,
            None => 0,
        };
        Some(order[next_idx].id)
    }

    pub fn select_workspace(&mut self, id: WorkspaceId) {
        if self.active_workspace_id == Some(id) {
            return;
        }
        self.clear_substitution();
        self.remember_task_focus();
        if let Some(previous) = self.active_workspace_id {
            // The next visit may render before the saved layout has arrived.
            // Remember the actual terminal so a side agent cannot become a Runner.
            if let Some(id) = self.focused_pane_id()
                && let Some(pane) = self.panes.get(&id)
            {
                let role = pane.summary.role;
                self.workspace_focus.insert(previous, role);
                self.select_role_pane(previous, role, id);
            } else {
                self.workspace_focus.insert(previous, self.focused_role);
            }
        }
        self.retire_workspace_navigation();
        self.focused_role = self
            .workspace_focus
            .get(&id)
            .copied()
            .unwrap_or(PaneRole::Agent);
        self.agent_board.scope.retire();
        self.active_workspace_id = Some(id);
        self.focus_available_session();
        self.failure_recipients = None;
        self.recap.select(Some(id));
        if !self.settings.is_local_preferences() {
            self.settings.close();
        }
        self.action_palette.close();
        self.close_search();
    }

    pub fn workspace_panes<'a>(
        &'a self,
        workspace: &'a WorkspaceView,
    ) -> impl DoubleEndedIterator<Item = &'a PaneSummary> + Clone {
        workspace
            .panes
            .iter()
            .filter_map(|id| self.panes.get(id).map(|pane| &pane.summary))
    }

    /// Prioritizes any live agent awaiting input over the latest agent's state.
    pub fn workspace_agent_state(&self, ws: &WorkspaceView) -> Option<super::inbox::InboxStatus> {
        use super::inbox::InboxStatus;
        let mut agents = self
            .workspace_panes(ws)
            .rev()
            .filter(|pane| pane.role == PaneRole::Agent);
        if let Some(waiting) = agents
            .clone()
            .filter(|pane| !matches!(pane.status, PaneStatus::Exited { .. }))
            .filter_map(InboxStatus::from_summary)
            .find(|status| status.waiting())
        {
            return Some(waiting);
        }
        InboxStatus::from_summary(agents.next()?).filter(|status| !status.waiting())
    }

    pub fn apply_agent_state(
        &mut self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        state: AgentState,
    ) {
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && pane.summary.workspace_id == workspace_id
        {
            pane.summary.agent_state = Some(state);
        }
    }

    /// Updates runtime ports, containers, and git metadata for `workspace_id`.
    pub fn apply_workspace_runtime(
        &mut self,
        workspace_id: WorkspaceId,
        bound_ports: Vec<PortMapping>,
        containers: Vec<ContainerHealth>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) {
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
            ws.bound_ports = bound_ports;
            ws.containers = containers;
            ws.git_status = git_status;
            ws.git_branch = git_branch;
        }
        if self.close_modal.workspace_id == Some(workspace_id) {
            self.refresh_close_workspace();
        }
    }

    pub fn active_test_workspace(&self) -> Option<WorkspaceId> {
        self.active_workspace_id.filter(|id| {
            self.connection == ConnectionState::Connected && self.test_workspaces.contains(id)
        })
    }

    pub fn active_workspace(&self) -> Option<&WorkspaceView> {
        let id = self.active_workspace_id?;
        self.workspaces.iter().find(|ws| ws.id == id)
    }

    pub fn active_workspace_mut(&mut self) -> Option<&mut WorkspaceView> {
        let id = self.active_workspace_id?;
        self.workspaces.iter_mut().find(|ws| ws.id == id)
    }

    pub fn active_actions(&self) -> &[daedalus_proto::CustomAction] {
        self.active_workspace()
            .and_then(|ws| ws.manifest.as_ref())
            .map(|m| m.actions.as_slice())
            .unwrap_or_default()
    }

    pub fn recap_rows(&self, ws: &WorkspaceView) -> Vec<crate::recap::RecapEntry> {
        let mut rows = self.recap.entries(ws.id);
        if rows.iter().any(|row| row.pane.is_some()) {
            let tabs = self.terminal_tabs(ws);
            for row in &mut rows {
                if let Some(id) = row.pane {
                    if let Some((_, title)) = tabs.iter().find(|(pane, _)| *pane == id) {
                        row.label = format!("{title} · {}", row.label);
                    } else {
                        row.pane = None;
                    }
                }
            }
        }
        rows
    }

    pub fn recap_row_target(
        &self,
        row: &crate::recap::RecapEntry,
    ) -> Option<(WorkspaceId, PaneRole, PaneId)> {
        let ws = self.active_workspace()?;
        let id = row.pane?;
        let role = self.workspace_panes(ws).find(|pane| pane.id == id)?.role;
        self.recap_rows(ws)
            .contains(row)
            .then_some((ws.id, role, id))
    }

    pub fn focus_recap_row(&mut self, row: &crate::recap::RecapEntry) -> bool {
        let Some((workspace, role, pane)) = self.recap_row_target(row) else {
            return false;
        };
        self.select_session(workspace, role, pane);
        self.recap.keyboard_row = None;
        true
    }
}
