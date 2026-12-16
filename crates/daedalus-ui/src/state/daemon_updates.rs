use daedalus_proto::{ExternalStatus, GridSnapshot, PaneId, PaneStatus, ServerEvent};

use super::AppState;

impl AppState {
    fn invalidate_history_search(&mut self, pane_id: PaneId) {
        if self.panes[&pane_id].copy_loss().is_some() && self.focused_pane_id() == Some(pane_id) {
            self.show_toast(
                "The copy range was lost when the terminal buffer changed.",
                true,
            );
        }
        if let Some(search) = &mut self.search
            && search.pane_id == pane_id
        {
            search.invalidate_results();
            search.total_scrollback = self.panes[&pane_id].scrollback_len;
        }
    }

    /// Returns the pane to resync if newer updates arrived before the snapshot.
    pub fn apply_grid_snapshot(&mut self, snapshot: GridSnapshot) -> Option<PaneId> {
        let pane_id = snapshot.pane_id;
        let pane = self.panes.get_mut(&pane_id)?;
        if snapshot.seq < pane.last_seq || snapshot.history_generation < pane.history_generation {
            return Some(pane_id);
        }
        if pane.apply_snapshot(snapshot) {
            self.invalidate_history_search(pane_id);
        }
        self.wake_tabs();
        None
    }

    /// Applies a `ServerEvent` from `daedalusd`.
    /// Returns `Some(pane_id)` when `ServerEvent::ResyncRequired` requires a fresh `GetSnapshot`.
    pub fn apply_server_event(&mut self, event: ServerEvent) -> Option<PaneId> {
        match event {
            ServerEvent::GridDelta(delta) => {
                let pane_id = delta.pane_id;
                if let Some(pane) = self.panes.get_mut(&pane_id)
                    && pane.apply_delta(delta)
                {
                    self.invalidate_history_search(pane_id);
                }
                self.wake_tabs();
                None
            }
            ServerEvent::PaneStatusChanged {
                pane_id,
                status,
                cwd,
            } => {
                let focused = self.panel_focus();
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.summary.status = status;
                    if cwd.is_some() {
                        pane.summary.cwd = cwd;
                    }
                }
                self.restore_panel_focus(focused);

                None
            }
            ServerEvent::CommandFinished {
                pane_id,
                command: _,
                exit_code,
                has_failure_trace,
            } => {
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.summary.last_exit_code = Some(exit_code);
                    pane.summary.has_failure_trace = has_failure_trace;
                    if !has_failure_trace {
                        pane.last_failure_trace = None;
                    }
                }

                None
            }
            ServerEvent::PaneExited { pane_id, exit_code } => {
                let status = PaneStatus::Exited { code: exit_code };
                let focused = self.panel_focus();
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.summary.status = status;
                    if exit_code.is_some() {
                        pane.summary.last_exit_code = exit_code;
                    }
                }
                self.restore_panel_focus(focused);

                None
            }
            ServerEvent::ResyncRequired { pane_id } => Some(pane_id),
            ServerEvent::WorkspaceRuntimeUpdated {
                workspace_id,
                bound_ports,
                containers,
                git_status,
                git_branch,
            } => {
                self.apply_workspace_runtime(
                    workspace_id,
                    bound_ports,
                    containers,
                    git_status,
                    git_branch,
                );
                None
            }
            ServerEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            } => {
                self.apply_agent_state(workspace_id, pane_id, state);
                None
            }
            ServerEvent::ExternalStatusUpdated {
                workspace_id,
                status,
            } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    upsert_external_status(&mut ws.external_statuses, status);
                }
                None
            }
            ServerEvent::ProjectSetupChanged { .. }
            | ServerEvent::WorkbenchChanged { .. }
            | ServerEvent::WorkspaceMembershipChanged => None,
        }
    }
}

pub(super) const MAX_EXTERNAL_STATUSES: usize = 16;

fn upsert_external_status(statuses: &mut Vec<ExternalStatus>, status: ExternalStatus) {
    let scoped = status.sequence.is_some();
    let clearing = status.label.trim().is_empty();
    if let Some(pos) = statuses.iter().position(|existing| {
        existing.source == status.source
            && existing.pane_id == status.pane_id
            && existing.sequence.is_some() == scoped
    }) {
        let previous = statuses[pos].sequence;
        // Expiry removes the current sequence. A fresh publish must advance it.
        if scoped && (previous > status.sequence || (!clearing && previous == status.sequence)) {
            return;
        }
        statuses.remove(pos);
    }
    if clearing {
        return;
    }
    let mut peers = statuses
        .iter()
        .enumerate()
        .filter(|(_, s)| s.sequence.is_some() == scoped);
    if let Some((oldest, _)) = peers.next()
        && peers.count() >= MAX_EXTERNAL_STATUSES - 1
    {
        statuses.remove(oldest);
    }
    statuses.push(status);
}
