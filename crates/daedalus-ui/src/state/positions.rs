use super::{AppState, PaneViewState, WorkspaceView};
use daedalus_proto::{PaneId, PaneRole, PaneStatus, WorkspaceId, workbench::WorkspaceDocument};

const POSITIONS: [PaneRole; 3] = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner];

impl AppState {
    fn document_for(&self, workspace: WorkspaceId) -> Option<&WorkspaceDocument> {
        self.workbench
            .as_ref()
            .filter(|(id, _)| *id == workspace)
            .map(|(_, state)| &state.document)
    }

    pub fn panel_preset(&self, position: PaneRole) -> Option<&str> {
        if self.task().is_some() {
            return None;
        }
        let layout = &self.document_for(self.active_workspace_id?)?.layout;
        match position {
            PaneRole::Agent => None,
            PaneRole::Service => layout.upper_preset.as_deref(),
            PaneRole::Runner => layout.lower_preset.as_deref(),
        }
    }

    pub fn panel_assignment(&self, position: PaneRole) -> Option<&daedalus_proto::Assignment> {
        let preset = self.panel_preset(position)?;
        self.document_for(self.active_workspace_id?)?
            .assignments
            .iter()
            .find(|a| a.id == preset)
    }

    // Geometry retains its original keys (Agent = main, Service = upper, Runner = lower).
    // Only the pane summary describes what process actually occupies a position.
    fn pinned_pane(&self, ws: &WorkspaceView, position: PaneRole) -> Option<PaneId> {
        let preset = self.panel_assignment(position)?;
        let matches = self.workspace_panes(ws).rev().filter(|p| {
            self.available_in_default(ws, p.id)
                && p.assignment_id.as_deref() == Some(preset.id.as_str())
        });
        matches
            .clone()
            .find(|p| !matches!(p.status, PaneStatus::Exited { .. }))
            .or_else(|| matches.into_iter().next())
            .map(|p| p.id)
    }

    pub(super) fn custom_panels(&self) -> bool {
        self.panel_preset(PaneRole::Service).is_some()
            || self.panel_preset(PaneRole::Runner).is_some()
    }

    pub(super) fn panel_focus(&self) -> Option<PaneId> {
        self.custom_panels()
            .then(|| self.focused_pane_id())
            .flatten()
    }

    pub fn pane_id_at(&self, position: PaneRole) -> Option<PaneId> {
        self.saved_pane_id_at(position)
            .map(|id| self.project_terminal(id))
    }

    fn saved_pane_id_at(&self, position: PaneRole) -> Option<PaneId> {
        let ws = self.active_workspace()?;
        if self.task().is_some() {
            return self.task_position_id(position);
        }
        if !self.custom_panels() {
            return self.pane_id_in_workspace(ws, position);
        }
        if self.panel_preset(position).is_some() {
            return self.pinned_pane(ws, position);
        }
        let pinned = [
            self.pinned_pane(ws, PaneRole::Service),
            self.pinned_pane(ws, PaneRole::Runner),
        ];
        let available = |id| self.available_in_default(ws, id) && !pinned.contains(&Some(id));
        if position == PaneRole::Agent
            && let Some(id) = self.main_override
            && let Some(pane) = self.panes.get(&id)
            && pane.summary.workspace_id == ws.id
            && available(id)
            && self.panel_preset(pane.summary.role).is_some()
        {
            return Some(id);
        }
        self.pane_id_in_workspace(ws, position)
            .filter(|id| available(*id))
            .or_else(|| {
                self.workspace_panes(ws)
                    .rev()
                    .find(|p| p.role == position && available(p.id))
                    .map(|p| p.id)
            })
    }

    pub fn pane_at(&self, position: PaneRole) -> Option<&PaneViewState> {
        self.panes.get(&self.pane_id_at(position)?)
    }

    pub fn position_of(&self, id: PaneId) -> Option<PaneRole> {
        POSITIONS
            .into_iter()
            .find(|&position| self.pane_id_at(position) == Some(id))
    }

    pub fn focused_process_role(&self) -> PaneRole {
        self.pane_at(self.focused_role).map_or_else(
            || {
                self.panel_assignment(self.focused_role)
                    .map_or(self.focused_role, |a| a.role)
            },
            |p| p.summary.role,
        )
    }

    pub(super) fn select_position(&mut self, role: PaneRole, pane: PaneId) {
        if self.parked(pane) {
            return;
        }
        if self.return_target().is_some()
            && let Some(position) = self.position_of(pane)
        {
            self.focused_role = position;
            return;
        }
        self.clear_substitution();
        self.reveal_local(pane);
        if self.task_of(pane) != self.task().map(|task| task.id) {
            self.remember_task_focus();
        }
        if self.reveal_task_pane(pane) {
            return;
        }
        if let Some(position) = self.position_of(pane) {
            self.focused_role = position;
            return;
        }
        if self.panel_preset(role).is_some() {
            self.main_override = Some(pane);
            self.focused_role = PaneRole::Agent;
        } else {
            if role == PaneRole::Agent {
                self.main_override = None;
            }
            self.focused_role = role;
        }
        if let Some(ws) = self.active_workspace_id {
            self.select_role_pane(ws, role, pane);
        }
    }

    pub fn restore_panel_focus(&mut self, previous: Option<PaneId>) {
        let Some(id) = previous else {
            return;
        };
        if let Some(pane) = self.panes.get(&id)
            && Some(pane.summary.workspace_id) == self.active_workspace_id
        {
            self.select_position(pane.summary.role, id);
        }
        if self
            .search
            .as_ref()
            .is_some_and(|s| Some(s.pane_id) != self.focused_pane_id())
        {
            self.close_search();
        }
    }
}
