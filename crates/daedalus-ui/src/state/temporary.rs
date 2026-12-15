//! Local terminal projections. Keep the saved pane IDs in split geometry and
//! resolve the terminal occupying a slot only at the display boundary.
use super::{AppState, PaneViewState};
use daedalus_proto::{PaneId, PaneRole, PaneStatus, WorkspaceId};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Default)]
pub(super) struct TemporaryViews {
    substitute: Option<(PaneId, PaneId)>,
    hidden: HashMap<PaneId, u64>,
    hidden_tasks: HashMap<(WorkspaceId, Uuid), HashMap<PaneId, u64>>,
}

fn sequence(pane: &PaneViewState) -> u64 {
    pane.summary
        .tab_activity
        .as_ref()
        .map_or(0, |a| a.attention_seq)
        .max(pane.activity.as_ref().map_or(0, |a| a.attention_seq))
}

impl AppState {
    fn available_here(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|p| Some(p.summary.workspace_id) == self.active_workspace_id)
            && !self.parked(id)
            && !self.hidden_terminal(id)
    }

    pub fn can_substitute(&self, id: PaneId) -> bool {
        self.task_views.local.substitute.is_none()
            && self.focused_pane_id().is_some_and(|old| old != id)
            && self.available_here(id)
    }

    pub fn substitute_terminal(&mut self, id: PaneId) {
        if self.can_substitute(id) {
            let from = self.focused_pane_id().expect("checked above");
            self.task_views.local.substitute = Some((from, id));
            self.advance_terminal_navigation();
            self.close_search();
            self.confirm_terminal_focus();
        }
    }

    pub fn return_target(&self) -> Option<PaneId> {
        self.task_views.local.substitute.map(|(from, _)| from)
    }

    pub(super) fn project_terminal(&self, id: PaneId) -> PaneId {
        if let Some((from, to)) = self.task_views.local.substitute
            && self.available_here(from)
            && self.available_here(to)
        {
            if id == from {
                return to;
            }
            if id == to {
                return from;
            }
        }
        id
    }

    pub(super) fn clear_substitution(&mut self) {
        self.task_views.local.substitute = None;
    }

    pub fn return_terminal(&mut self) -> Option<PaneId> {
        let (from, _) = self.task_views.local.substitute.take()?;
        self.available_here(from).then_some(from)
    }

    pub fn hidden_terminal(&self, id: PaneId) -> bool {
        self.task_views.local.hidden.contains_key(&id)
    }

    pub fn hidden_task(&self, task: Uuid) -> bool {
        self.active_workspace_id
            .is_some_and(|ws| self.task_views.local.hidden_tasks.contains_key(&(ws, task)))
    }

    fn watches(&self) -> HashMap<PaneId, u64> {
        let Some(ws) = self.active_workspace() else {
            return HashMap::new();
        };
        let task = self.task().map(|tab| tab.id);
        ws.panes
            .iter()
            .copied()
            .filter(|id| {
                self.available_here(*id)
                    && self.task_of(*id) == task
                    && (task.is_some() || self.focused_pane_id() == Some(*id))
            })
            .filter_map(|id| {
                let p = self.panes.get(&id)?;
                (p.summary.role == PaneRole::Agent
                    && !matches!(p.summary.status, PaneStatus::Exited { .. }))
                .then_some((id, sequence(p)))
            })
            .collect()
    }

    pub fn can_hide_tab(&self) -> bool {
        self.return_target().is_none() && !self.watches().is_empty()
    }

    pub fn hide_tab(&mut self) {
        if !self.can_hide_tab() {
            return;
        }
        let watches = self.watches();
        if let Some(tab) = self.task() {
            let key = (self.active_workspace_id.expect("selected task"), tab.id);
            self.task_views.local.hidden_tasks.insert(key, watches);
            self.switch_task(None);
        } else {
            self.task_views.local.hidden.extend(watches);
            self.advance_terminal_navigation();
            self.close_search();
            self.focus_available_session();
            if let Some(id) = self.focused_pane_id() {
                let role = self.panes[&id].summary.role;
                self.select_role_pane(self.panes[&id].summary.workspace_id, role, id);
            }
        }
    }

    pub(super) fn reveal_local(&mut self, id: PaneId) {
        self.task_views.local.hidden.remove(&id);
        if let (Some(ws), Some(task)) = (self.active_workspace_id, self.task_of(id)) {
            self.task_views.local.hidden_tasks.remove(&(ws, task));
        }
    }

    pub(super) fn reveal_tab(&mut self, ws: WorkspaceId, task: Uuid) {
        self.task_views.local.hidden_tasks.remove(&(ws, task));
    }

    // Consume a watch as soon as the counter advances. Replayed activity
    // and ordinary working frames must never trigger a second reveal.
    pub(super) fn wake_tabs(&mut self) {
        if let Some((from, to)) = self.task_views.local.substitute
            && (!self.available_here(from) || !self.available_here(to))
        {
            self.clear_substitution();
            self.advance_terminal_navigation();
        }
        let local = &mut self.task_views.local;
        if local.hidden.is_empty() && local.hidden_tasks.is_empty() {
            return;
        }
        let pending =
            |id: &PaneId, seq: &mut u64| self.panes.get(id).is_some_and(|p| sequence(p) <= *seq);
        local.hidden.retain(pending);
        local.hidden_tasks.retain(|(ws, task), watches| {
            let Some(tab) = self
                .task_views
                .shared
                .get(ws)
                .and_then(|tasks| tasks.tabs.iter().find(|t| t.id == *task))
            else {
                return false;
            };
            watches.retain(|id, _| tab.panes.contains(id) && self.panes.contains_key(id));
            !watches.is_empty() && watches.iter_mut().all(|(id, seq)| pending(id, seq))
        });
    }
}
