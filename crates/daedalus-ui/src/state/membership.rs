use std::collections::HashSet;

use daedalus_proto::{PaneRole, PaneSummary, WorkspaceInfo};

use super::{AppState, PaneViewState, WorkspaceView};

impl AppState {
    /// Replaces the workspace list while preserving cached `PaneViewState` for still-existing panes.
    pub fn set_workspaces(&mut self, workspaces: Vec<WorkspaceInfo>) {
        self.workspace_list_loaded = true;
        let previous_focus = self.focused_pane_id();
        let previously_empty = self
            .active_workspace()
            .is_some_and(|workspace| workspace.panes.is_empty());
        let workspaces: Vec<_> = workspaces
            .into_iter()
            .map(|ws| self.cache_workspace(ws))
            .collect();
        let live_panes: HashSet<_> = workspaces
            .iter()
            .flat_map(|ws| ws.panes.iter().copied())
            .collect();
        self.panes.retain(|id, _| live_panes.contains(id));
        let in_workspace = |workspace, pane| {
            self.panes
                .get(&pane)
                .is_some_and(|view| view.summary.workspace_id == workspace)
        };
        let still_here = |pane| {
            self.active_workspace_id
                .is_some_and(|workspace| in_workspace(workspace, pane))
        };
        if self
            .terminal_close_modal
            .target
            .is_some_and(|id| !still_here(id))
        {
            self.terminal_close_modal.close();
        }
        self.session_names.retain(|id, _| live_panes.contains(id));
        if self
            .search
            .as_ref()
            .is_some_and(|search| !still_here(search.pane_id))
        {
            self.search = None;
        }

        self.workspace_focus
            .retain(|id, _| workspaces.iter().any(|ws| ws.id == *id));
        self.selected_panes
            .retain(|(ws, _), id| in_workspace(*ws, *id));
        self.test_workspaces
            .retain(|id| workspaces.iter().any(|ws| ws.id == *id));
        self.workspaces = workspaces;
        self.wake_tabs();
        let present =
            |id: &daedalus_proto::WorkspaceId| self.workspaces.iter().any(|ws| ws.id == *id);
        self.sidebar.workspace_ranks.retain(|ws, _| present(ws));
        self.titles.retain(|ws, _| present(ws));
        self.task_views.trees.retain(|ws, _| present(ws));
        self.task_views.verified.retain(present);
        self.task_views.paused.retain(present);
        self.task_views
            .shared
            .retain(|id, _| self.workspaces.iter().any(|ws| ws.id == *id));
        self.inbox.retain(&self.workspaces);
        self.spawning_workspaces
            .retain(|ws_id| self.workspaces.iter().any(|ws| ws.id == *ws_id));
        self.refresh_close_workspace();
        let active = self
            .active_workspace_id
            .filter(|id| self.workspaces.iter().any(|workspace| workspace.id == *id));
        if let Some(workspace_id) = active {
            if let Some(pane_id) = previous_focus.filter(|id| {
                self.active_workspace()
                    .is_some_and(|ws| ws.panes.contains(id))
            }) {
                // Keep the existing focus even if the user never explicitly selected
                // this role's tab and the daemon appended a sibling.
                if self.return_target().is_none() && self.panel_preset(self.focused_role).is_none()
                {
                    self.select_role_pane(workspace_id, self.panes[&pane_id].summary.role, pane_id);
                }
                self.restore_panel_focus(Some(pane_id));
            } else if previous_focus.is_some() || previously_empty {
                self.focus_available_session();
            }
        } else {
            if !self.settings.is_local_preferences() {
                self.settings.close();
            }
            self.failure_recipients = None;
            self.action_palette.close();
            self.agent_board.scope.retire();
            if self.active_workspace_id.take().is_some() {
                self.retire_workspace_navigation();
            }
            self.focused_role = PaneRole::Agent;
            if let Some(ws) = self.workspaces.first() {
                self.select_workspace(ws.id);
            }
        }
        if previous_focus.is_some() {
            self.reconcile_shared_focus(previous_focus);
        }
    }

    /// Inserts or updates a single workspace and synchronizes its pane summaries.
    pub fn upsert_workspace(&mut self, ws: WorkspaceInfo) {
        let focused = self.panel_focus();
        let ws = self.cache_workspace(ws);
        self.wake_tabs();
        self.panes
            .retain(|id, pane| pane.summary.workspace_id != ws.id || ws.panes.contains(id));
        if self
            .terminal_close_modal
            .target
            .is_some_and(|id| !self.panes.contains_key(&id))
        {
            self.terminal_close_modal.close();
        }
        self.session_names
            .retain(|id, _| self.panes.contains_key(id));
        let ws_id = ws.id;
        if let Some(existing) = self.workspaces.iter_mut().find(|item| item.id == ws_id) {
            *existing = ws;
        } else {
            self.workspaces.push(ws);
        }
        if self.active_workspace_id.is_none() {
            self.retire_workspace_navigation();
            self.active_workspace_id = Some(ws_id);
        }
        self.restore_panel_focus(focused);
        self.refresh_close_workspace();
    }

    pub(super) fn refresh_close_workspace(&mut self) {
        if !self.close_modal.open {
            return;
        }
        let active = self
            .close_modal
            .workspace_id
            .and_then(|id| self.workspaces.iter().find(|ws| ws.id == id));
        if let Some(workspace) = active {
            self.close_modal.refresh_workspace(workspace);
            self.close_modal.workspace_name =
                crate::workspace_labels::workspace_display_label(workspace, &self.workspaces);
        } else {
            self.close_modal.close();
        }
    }

    fn cache_workspace(&mut self, workspace: WorkspaceInfo) -> WorkspaceView {
        workspace.map_panes(|summary| self.cache_pane(summary).summary.id)
    }

    fn cache_pane(&mut self, mut summary: PaneSummary) -> &mut PaneViewState {
        use std::collections::hash_map::Entry;
        match self.panes.entry(summary.id) {
            Entry::Vacant(entry) => entry.insert(PaneViewState::from_summary(summary)),
            Entry::Occupied(entry) => {
                let view = entry.into_mut();
                // A list response has no grid sequence. Keep dimensions paired with the
                // displayed grid until a sequenced snapshot or delta replaces them.
                if view.grid_received {
                    summary.cols = view.summary.cols;
                    summary.rows = view.summary.rows;
                }
                if summary.role == PaneRole::Runner
                    && let Some(preset) = summary
                        .launch_preset
                        .as_deref()
                        .and_then(crate::assignments::CargoPreset::from_launch_tag)
                {
                    view.cargo_preset = Some(preset);
                }
                if let Some(preset) = PaneViewState::agent_launch_preset(&summary) {
                    view.agent_preset = Some(preset);
                }
                view.summary = summary;
                view
            }
        }
    }

    /// Records the new pane in workspace order and preserves an existing terminal grid.
    pub fn register_pane(&mut self, summary: PaneSummary, select_tab: bool) {
        let focused = self.panel_focus();
        if let Some(ws) = self
            .workspaces
            .iter_mut()
            .find(|ws| ws.id == summary.workspace_id)
            && !ws.panes.contains(&summary.id)
        {
            ws.panes.push(summary.id);
        }
        if select_tab {
            self.select_role_pane(summary.workspace_id, summary.role, summary.id);
        }
        self.cache_pane(summary);
        if !select_tab {
            self.restore_panel_focus(focused);
        }
    }

    pub fn register_pane_preserving_tab(&mut self, summary: PaneSummary) {
        let workspace = summary.workspace_id;
        let role = summary.role;
        if let Some(previous) = self
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace)
            .and_then(|ws| self.pane_id_in_workspace(ws, role))
        {
            // Remember the implicit last pane before a new pane changes that fallback.
            self.select_role_pane(workspace, role, previous);
        }
        self.register_pane(summary, false);
    }
}
