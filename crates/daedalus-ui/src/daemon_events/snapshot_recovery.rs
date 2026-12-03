use crate::DaedalusApp;
use daedalus_proto::{GridSnapshot, PaneId, WorkspaceId};
use daedalus_ui::{bridge::UiCommand, state::ConnectionState};
use std::time::{Duration, Instant};

const FIRST_RETRY_DELAY: Duration = Duration::from_millis(50);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(1);

pub(crate) struct LiveSnapshotRetry {
    deadline: Option<Instant>,
    delay: Duration,
    retried_transport_failure: bool,
}

impl Default for LiveSnapshotRetry {
    fn default() -> Self {
        Self {
            deadline: None,
            delay: FIRST_RETRY_DELAY,
            retried_transport_failure: false,
        }
    }
}

impl DaedalusApp {
    pub(super) fn request_recovery_snapshot(&mut self, pane_id: PaneId) {
        if !self.state.panes.contains_key(&pane_id) {
            return;
        }
        if self.state.connection != ConnectionState::Connected {
            self.send_command(UiCommand::RequestSnapshot { pane_id });
            return;
        }
        if self.send_command(UiCommand::RecoverSnapshot { pane_id })
            && self.pane_in_active_recovery_workspace(pane_id)
        {
            self.live_snapshot_retries
                .entry(pane_id)
                .or_default()
                .deadline = None;
        }
    }

    pub(super) fn apply_recovered_snapshot(
        &mut self,
        pane_id: PaneId,
        snapshot: Option<GridSnapshot>,
    ) {
        let stale_reply = snapshot.is_some();
        if self.apply_background_snapshot(pane_id, snapshot) != Some(false)
            || !self.pane_in_active_recovery_workspace(pane_id)
        {
            self.live_snapshot_retries.remove(&pane_id);
            return;
        }
        let retry = self.live_snapshot_retries.entry(pane_id).or_default();
        if !stale_reply && retry.retried_transport_failure {
            self.live_snapshot_retries.remove(&pane_id);
            self.workspace_activity_snapshot_finished(pane_id, false);
            return;
        }
        retry.retried_transport_failure |= !stale_reply;
        retry.deadline = Some(Instant::now() + retry.delay);
        retry.delay = (retry.delay * 2).min(MAX_RETRY_DELAY);
    }

    pub(crate) fn snapshot_retry_deadline(&self) -> Option<Instant> {
        self.live_snapshot_retries
            .values()
            .filter_map(|retry| retry.deadline)
            .min()
    }

    pub(crate) fn retry_due_snapshots(&mut self, now: Instant) {
        self.retire_inactive_snapshot_retries();
        let due = self
            .live_snapshot_retries
            .iter()
            .filter_map(|(&pane_id, retry)| {
                retry
                    .deadline
                    .is_some_and(|deadline| deadline <= now)
                    .then_some(pane_id)
            })
            .collect::<Vec<_>>();
        for pane_id in due {
            if self.send_command(UiCommand::RecoverSnapshot { pane_id }) {
                self.live_snapshot_retries
                    .get_mut(&pane_id)
                    .expect("scheduled pane recovery")
                    .deadline = None;
            } else {
                self.live_snapshot_retries.remove(&pane_id);
            }
        }
    }

    pub(crate) fn retire_inactive_snapshot_retries(&mut self) {
        let active = self.state.active_workspace_id;
        let panes = &self.state.panes;
        self.live_snapshot_retries.retain(|id, _| {
            panes
                .get(id)
                .is_some_and(|pane| Some(pane.summary.workspace_id) == active)
        });
    }

    fn pane_in_active_recovery_workspace(&self, pane_id: PaneId) -> bool {
        self.state
            .panes
            .get(&pane_id)
            .is_some_and(|pane| self.state.active_workspace_id == Some(pane.summary.workspace_id))
    }

    pub(super) fn apply_deferred_snapshot(
        &mut self,
        pane_id: PaneId,
        snapshot: Option<GridSnapshot>,
        retry_on_visible: bool,
    ) {
        if self.apply_background_snapshot(pane_id, snapshot) == Some(false)
            && retry_on_visible
            && self.pane_in_active_recovery_workspace(pane_id)
        {
            self.retry_deferred_snapshot(pane_id);
        }
    }

    fn apply_background_snapshot(
        &mut self,
        pane_id: PaneId,
        snapshot: Option<GridSnapshot>,
    ) -> Option<bool> {
        if self.state.connection != ConnectionState::Connected
            || !self.state.panes.contains_key(&pane_id)
        {
            return None;
        }
        let accepted =
            snapshot.is_some_and(|snapshot| self.state.apply_grid_snapshot(snapshot).is_none());
        if accepted {
            self.deferred_snapshot_needed.remove(&pane_id);
            self.workspace_activity_snapshot_finished(pane_id, true);
            self.request_scrollback_if_needed(pane_id);
        } else {
            self.deferred_snapshot_needed.insert(pane_id);
        }
        Some(accepted)
    }

    pub(crate) fn retry_deferred_snapshots(&mut self, workspace_id: WorkspaceId) {
        let panes = self
            .deferred_snapshot_needed
            .iter()
            .copied()
            .filter(|pane_id| {
                self.state
                    .panes
                    .get(pane_id)
                    .is_some_and(|pane| pane.summary.workspace_id == workspace_id)
            })
            .collect::<Vec<_>>();
        for pane_id in panes {
            self.retry_deferred_snapshot(pane_id);
        }
    }

    fn retry_deferred_snapshot(&mut self, pane_id: PaneId) {
        if self.state.connection == ConnectionState::Connected
            && self.send_command(UiCommand::RetryDeferredSnapshot { pane_id })
        {
            self.deferred_snapshot_needed.remove(&pane_id);
        }
    }
}
