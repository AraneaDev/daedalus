use super::PaneViewState;
use super::{
    AppState, ConnectionState, FocusDirection, TerminalTabScope, WorkspaceImageTab, WorkspaceView,
    terminal_title,
};
use crate::agent_preset::AgentPreset;
use daedalus_proto::{PaneId, PaneRole, PaneStatus, PaneSummary, WorkspaceId};
use std::collections::HashMap;

impl AppState {
    /// Status and recovery guidance shared by the visible terminal and the screen reader.
    pub fn terminal_guidance(
        &self,
        role: PaneRole,
    ) -> Option<(&'static str, Option<&'static str>)> {
        if self.connection != ConnectionState::Connected || self.pane_id_at(role).is_some() {
            return None;
        }
        if self.panel_preset(role).is_some() {
            return Some(if self.panel_assignment(role).is_some() {
                (
                    "Preset terminal is not open",
                    Some("Open Launch presets and choose Save & launch."),
                )
            } else {
                (
                    "Preset removed",
                    Some("Choose another preset in Workspace settings."),
                )
            });
        }
        if role != self.focused_role {
            return None;
        }
        let Some(workspace) = self.active_workspace() else {
            return (self.workspace_list_loaded && self.workspaces.is_empty()).then_some((
                "No workspaces open",
                Some("Choose Workspaces → + Workspace."),
            ));
        };
        if self.spawning_workspaces.contains(&workspace.id) {
            return Some(("Starting terminals…", None));
        }
        if workspace.panes.is_empty() && self.daemon_features.recovery && !workspace.stopped {
            return Some((
                "No terminals open",
                Some("Choose Launch → Recovery to review saved terminals."),
            ));
        }
        if workspace.needs_default_panes() {
            return Some((
                "Default terminals are still pending",
                Some("Choose Launch → Start default terminals."),
            ));
        }
        let saved_setup = workspace
            .setup
            .as_ref()
            .is_some_and(|setup| !setup.is_empty());
        let title = if workspace.stopped {
            "Workspace stopped"
        } else if workspace.panes.is_empty() {
            "No terminals open"
        } else {
            match role {
                PaneRole::Agent => "No agent terminal open",
                PaneRole::Service => "No service terminal open",
                PaneRole::Runner => "No runner terminal open",
            }
        };
        let hint = if (workspace.stopped || workspace.panes.is_empty()) && saved_setup {
            "Choose Start workspace to relaunch its saved terminals."
        } else if workspace.stopped {
            "Choose Start workspace to start its terminals again."
        } else {
            "Choose Launch to start a session."
        };
        Some((title, Some(hint)))
    }

    pub fn focus_clicked_pane(&mut self, role: PaneRole) {
        self.advance_terminal_navigation();
        if self.focused_role != role {
            self.terminal_tab_scroll = None;
        }
        if self
            .search
            .as_ref()
            .is_some_and(|s| Some(s.pane_id) != self.pane_id_at(role))
        {
            self.close_search();
        }
        self.focused_role = role;
    }

    pub fn focused_divider(&self) -> Option<crate::layout::types::Divider> {
        self.focused_divider
    }

    /// Moves keyboard focus to `divider`, or off every divider for `None`.
    pub fn focus_divider(&mut self, divider: Option<crate::layout::types::Divider>) {
        self.focused_divider = divider;
    }

    /// Drops divider focus, reporting whether a divider had it.
    pub fn clear_divider_focus(&mut self) -> bool {
        self.focused_divider.take().is_some()
    }

    /// True when the focused role fills the workspace instead of the split view.
    pub fn zoomed(&self) -> bool {
        self.zoomed
    }

    pub fn set_zoomed(&mut self, zoomed: bool) {
        self.zoomed = zoomed;
    }

    pub fn toggle_zoom(&mut self) {
        self.zoomed = !self.zoomed;
    }

    /// Repeating a role shortcut visits each live terminal assigned to that role.
    pub fn focus_role_shortcut(&mut self, role: PaneRole) {
        self.advance_terminal_navigation();
        self.terminal_tab_scroll = None;
        let current = self.pane_id_for_role(role);
        let target = if self.focused_process_role() == role
            && let Some(ws) = self.active_workspace()
            && let Some(current) = current
        {
            let mut candidates = self.workspace_panes(ws).filter(|pane| pane.role == role);
            let first = candidates.clone().next().map(|pane| pane.id);
            candidates.find(|pane| pane.id == current);
            candidates.next().map(|pane| pane.id).or(first)
        } else {
            current
        };
        if let Some(id) = target {
            self.select_position(role, id);
        } else if !self.custom_panels() {
            self.focused_role = role;
        }
        self.close_search();
    }

    /// Moves focus directionally across the fixed 3-pane semantic layout:
    /// `Agent` (left) <-> `Service` (right-top) / `Runner` (right-bottom).
    pub fn focus_direction(&mut self, dir: FocusDirection, stacked: bool) -> PaneRole {
        let next = match (self.focused_role, dir) {
            (PaneRole::Agent, FocusDirection::Down) if stacked => PaneRole::Service,
            (PaneRole::Service, FocusDirection::Up) if stacked => PaneRole::Agent,
            (PaneRole::Agent, FocusDirection::Right) if !stacked => PaneRole::Service,
            (PaneRole::Service, FocusDirection::Left)
            | (PaneRole::Runner, FocusDirection::Left)
                if !stacked =>
            {
                PaneRole::Agent
            }
            (PaneRole::Service, FocusDirection::Down) => PaneRole::Runner,
            (PaneRole::Runner, FocusDirection::Up) => PaneRole::Service,
            (role, _) => role,
        };
        if next != self.focused_role {
            self.advance_terminal_navigation();
        }
        self.focused_role = next;
        next
    }

    pub fn pane_id_for_role(&self, role: PaneRole) -> Option<PaneId> {
        [
            self.focused_role,
            role,
            PaneRole::Agent,
            PaneRole::Service,
            PaneRole::Runner,
        ]
        .into_iter()
        .filter_map(|position| self.pane_at(position))
        .find(|pane| pane.summary.role == role)
        .map(|pane| pane.summary.id)
        .or_else(|| self.pane_id_in_workspace(self.active_workspace()?, role))
    }

    pub(super) fn pane_id_in_workspace(
        &self,
        ws: &WorkspaceView,
        role: PaneRole,
    ) -> Option<PaneId> {
        if let Some(id) = self.selected_panes.get(&(ws.id, role))
            && self
                .workspace_panes(ws)
                .any(|pane| pane.id == *id && pane.role == role)
        {
            return Some(*id);
        }
        self.workspace_panes(ws)
            .rev()
            .find(|pane| pane.role == role)
            .map(|pane| pane.id)
    }

    pub fn pane_for_role(&self, role: PaneRole) -> Option<&PaneViewState> {
        let id = self.pane_id_for_role(role)?;
        self.panes.get(&id)
    }

    /// Count all panes with the same default name, including panes with a saved name.
    pub(crate) fn terminal_names(&self, ws: &WorkspaceView) -> Vec<(PaneId, String)> {
        let base_name = |pane: &PaneSummary| match pane.role {
            PaneRole::Agent => match self.panes.get(&pane.id).and_then(|p| p.agent_preset) {
                Some(preset) if preset != AgentPreset::Shell => preset.display_name(),
                _ => PaneRole::Agent.label(),
            },
            PaneRole::Service => PaneRole::Service.label(),
            PaneRole::Runner => self
                .panes
                .get(&pane.id)
                .and_then(|view| view.cargo_preset)
                .map_or(
                    PaneRole::Runner.label(),
                    crate::assignments::CargoPreset::label,
                ),
        };
        let mut totals = HashMap::new();
        let mut ordinals = HashMap::new();
        for pane in self.workspace_panes(ws) {
            *totals.entry(base_name(pane)).or_insert(0usize) += 1;
        }
        self.workspace_panes(ws)
            .map(|pane| {
                let base = base_name(pane);
                let ordinal = ordinals.entry(base).or_insert(0usize);
                *ordinal += 1;
                let name = self
                    .session_name(pane.id)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        if totals[base] > 1 {
                            format!("{base} {ordinal}")
                        } else {
                            base.to_owned()
                        }
                    });
                (pane.id, name)
            })
            .collect()
    }

    pub fn terminal_tabs(&self, ws: &WorkspaceView) -> Vec<(PaneId, String)> {
        self.terminal_names(ws)
            .into_iter()
            .map(|(id, name)| (id, terminal_title(name, self.panes[&id].summary.status)))
            .collect()
    }

    pub fn can_close_terminal(&self, id: PaneId) -> bool {
        self.connection == ConnectionState::Connected
            && self.panes.contains_key(&id)
            && self
                .active_workspace()
                .is_some_and(|workspace| workspace.panes.contains(&id))
    }

    pub fn closing_terminal_notice(&self) -> &'static str {
        let exited = self
            .terminal_close_modal
            .target
            .and_then(|id| self.panes.get(&id))
            .is_some_and(|pane| matches!(pane.summary.status, PaneStatus::Exited { .. }));
        if exited {
            "This terminal has already exited."
        } else {
            "The daemon will stop this terminal’s process."
        }
    }

    pub fn closing_terminal_label(&self) -> Option<String> {
        let target = self.terminal_close_modal.target?;
        self.terminal_label(target)
    }

    pub fn terminal_replacement_impact(&self, pane: PaneId) -> Option<String> {
        let name = self.terminal_label(pane)?;
        let terminal = self.panes.get(&pane)?;
        Some(
            if matches!(terminal.summary.status, PaneStatus::Exited { .. }) {
                format!("{name} has already exited.")
            } else {
                format!("Replacing stops {name}’s process.")
            },
        )
    }

    pub fn terminal_label(&self, target: PaneId) -> Option<String> {
        self.terminal_tabs(self.active_workspace()?)
            .into_iter()
            .find_map(|(id, name)| (id == target).then_some(name))
    }

    pub fn remove_session(&mut self, id: PaneId) {
        if self.terminal_close_modal.target == Some(id) {
            self.terminal_close_modal.close();
        }
        let focused = self.focused_pane_id() == Some(id);
        self.session_names.remove(&id);
        self.panes.remove(&id);
        self.selected_panes.retain(|_, pane| *pane != id);
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.pane_id == id)
        {
            self.close_search();
        }
        let mut adjacent = None;
        for ws in &mut self.workspaces {
            if let Some(index) = ws.panes.iter().position(|pane| *pane == id) {
                ws.panes.remove(index);
                if focused && self.zoomed {
                    // Keep the next tab under the same pointer; at the end, step left.
                    adjacent = ws
                        .panes
                        .get(index)
                        .or_else(|| ws.panes.last())
                        .and_then(|id| self.panes.get(id))
                        .map(|pane| (ws.id, pane.summary.role, pane.summary.id));
                }
                break;
            }
        }
        if let Some((workspace, role, pane)) = adjacent {
            self.select_session_automatically(workspace, role, pane);
        } else if focused {
            self.focus_available_session();
        }
    }

    pub(super) fn focus_available_session(&mut self) {
        if self.focused_pane_id().is_none()
            && let Some(pane) = self
                .active_workspace()
                .and_then(|ws| self.workspace_panes(ws).next())
        {
            self.select_position(pane.role, pane.id);
        }
    }

    pub fn select_role_pane(&mut self, workspace: WorkspaceId, role: PaneRole, pane: PaneId) {
        self.selected_panes.insert((workspace, role), pane);
    }

    pub fn select_session(&mut self, workspace: WorkspaceId, role: PaneRole, pane: PaneId) {
        self.advance_terminal_navigation();
        self.select_session_automatically(workspace, role, pane);
    }

    pub fn select_session_automatically(
        &mut self,
        workspace: WorkspaceId,
        role: PaneRole,
        pane: PaneId,
    ) {
        if self.active_workspace_id == Some(workspace) {
            self.terminal_tab_scroll = None;
            self.select_position(role, pane);
            self.close_search();
        } else {
            self.select_role_pane(workspace, role, pane);
            self.workspace_focus.insert(workspace, role);
        }
    }

    pub fn session_name(&self, pane: PaneId) -> Option<&str> {
        self.panes
            .get(&pane)
            .and_then(|view| view.summary.session_name.as_deref())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| self.session_names.get(&pane).map(String::as_str))
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.pane_id_at(self.focused_role)
    }

    pub fn image_preview_tab(&self) -> Option<&WorkspaceImageTab> {
        self.image_preview.current.as_ref().filter(|tab| {
            self.active_workspace_id == Some(tab.workspace) && self.focused_pane_id().is_some()
        })
    }

    pub fn image_preview_selected(&self) -> bool {
        self.image_preview_tab().is_some_and(|tab| tab.selected)
    }

    pub fn advance_terminal_navigation(&mut self) -> u64 {
        if let Some(tab) = &mut self.image_preview.current {
            tab.selected = false;
        }
        self.focused_output_opener = None;
        self.image_preview.pending = None;
        self.terminal_navigation = self.terminal_navigation.wrapping_add(1);
        self.terminal_navigation
    }

    pub fn terminal_navigation(&self) -> u64 {
        self.terminal_navigation
    }

    pub fn terminal_tab_scope(&self) -> Option<TerminalTabScope> {
        Some(TerminalTabScope {
            workspace: self.active_workspace_id?,
            pane: self.focused_pane_id()?,
            zoomed: self.zoomed,
        })
    }

    pub fn terminal_tab_offset(&self) -> Option<f32> {
        let (scope, offset) = self.terminal_tab_scroll?;
        (self.terminal_tab_scope() == Some(scope)).then_some(offset)
    }

    pub fn set_terminal_tab_offset(&mut self, offset: f32) {
        self.terminal_tab_scroll = self.terminal_tab_scope().map(|scope| (scope, offset));
    }

    pub fn launch_selection_is_current(&self, workspace: WorkspaceId, navigation: u64) -> bool {
        self.active_workspace_id == Some(workspace) && self.terminal_navigation == navigation
    }
}
