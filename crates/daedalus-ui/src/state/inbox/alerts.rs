//! Per-window receipts survive reconnect. A clickable target never does.
use super::{AppState, ConnectionState, InboxPane, InboxStatus};
use crate::config::UiConfig;
use daedalus_proto::rpc::InboxReceipt;
use daedalus_proto::{AgentState, PaneId, ProgramState, WorkspaceId};
use std::collections::{HashMap, VecDeque};
use uuid::Uuid;

#[derive(Debug, Default)]
struct Receipt {
    revision: Option<u64>,
    read_done: Option<u64>,
    waiting: Option<InboxStatus>,
}

impl Receipt {
    fn observe(&mut self, status: InboxStatus, config: &UiConfig) -> bool {
        let was_waiting = self.waiting;
        self.waiting = status.waiting().then_some(status);
        // Observe muted reports too. Unmuting should only affect future transitions.
        match status {
            InboxStatus::Report(report) => {
                if self.revision.is_some_and(|seen| seen >= report.revision) {
                    return false;
                }
                self.revision = Some(report.revision);
                // A report may confirm a wait already observed via detection.
                // Two reported revisions can contain an intervening working
                // transition even if the UI received a single snapshot.
                let inferred = matches!(was_waiting, Some(InboxStatus::Agent(_)));
                match report.state {
                    ProgramState::Blocked => config.notify_blocked && !inferred,
                    ProgramState::Done => config.notify_done,
                    _ => false,
                }
            }
            InboxStatus::Agent(state) => {
                state == AgentState::WaitingForApproval
                    && was_waiting.is_none()
                    && config.notify_blocked
            }
        }
    }
}

/// Only receipts travel between connections. The pending banners and desktop
/// activation handles belong to the old connection and must be discarded.
#[derive(Default)]
pub struct AlertReceipts(HashMap<(WorkspaceId, PaneId), Receipt>);

impl AlertReceipts {
    pub fn observe(&mut self, target: &crate::machines::HostTarget, config: &UiConfig) -> bool {
        let Some(status) = target.status else {
            return false;
        };
        self.0
            .entry((target.workspace, target.pane))
            .or_default()
            .observe(status, config)
    }

    pub fn read(&self, target: &crate::machines::HostTarget) -> bool {
        let Some(InboxStatus::Report(report)) = target.status else {
            return false;
        };
        report.state == ProgramState::Done
            && self
                .0
                .get(&(target.workspace, target.pane))
                .is_some_and(|receipt| receipt.read_done == Some(report.revision))
    }
}

impl super::Inbox {
    pub(super) fn is_read(&self, target: &InboxPane) -> bool {
        let InboxStatus::Report(report) = target.status else {
            return false;
        };
        report.state == ProgramState::Done
            && self.reads.contains(
                target.workspace,
                InboxReceipt::Done {
                    pane_id: target.pane,
                    revision: report.revision,
                },
                self.alerts
                    .receipts
                    .get(&(target.workspace, target.pane))
                    .is_some_and(|receipt| receipt.read_done == Some(report.revision)),
            )
    }

    pub fn take_alert_receipts(&mut self) -> AlertReceipts {
        AlertReceipts(std::mem::take(&mut self.alerts.receipts))
    }

    pub fn restore_alert_receipts(&mut self, receipts: AlertReceipts) {
        self.alerts.receipts = receipts.0;
    }
}

#[derive(Debug, Default)]
pub(super) struct Alerts {
    receipts: HashMap<(WorkspaceId, PaneId), Receipt>,
    pending: VecDeque<InboxPane>,
    desktop: HashMap<Uuid, InboxPane>,
}

impl Alerts {
    pub(super) fn disconnected(&mut self) -> Self {
        Self {
            receipts: std::mem::take(&mut self.receipts),
            ..Self::default()
        }
    }

    fn observe(&mut self, target: InboxPane, config: &UiConfig) -> Option<(Uuid, InboxPane)> {
        let receipt = self
            .receipts
            .entry((target.workspace, target.pane))
            .or_default();
        let notify = receipt.observe(target.status, config);
        if !notify {
            return None;
        }
        self.pending.push_back(target.clone());
        if !config.external_alerts() {
            return None;
        }
        // Inferred waits have no revision. Give each transition a distinct handle,
        // even when a pane returns to the same status on the same connection.
        let event = Uuid::new_v4();
        self.desktop.insert(event, target.clone());
        Some((event, target))
    }
}

impl AppState {
    pub fn desktop_alert(&self, event: Uuid) -> Option<&InboxPane> {
        self.inbox.alerts.desktop.get(&event)
    }

    pub fn desktop_alerts(&self) -> impl Iterator<Item = (Uuid, &InboxPane)> {
        self.inbox
            .alerts
            .desktop
            .iter()
            .map(|(event, target)| (*event, target))
    }

    pub fn observe_inbox_alerts(&mut self, config: &UiConfig) -> Vec<(Uuid, InboxPane)> {
        if self.connection != ConnectionState::Connected {
            return Vec::new();
        }
        let targets: Vec<_> = self
            .workspaces
            .iter()
            .flat_map(|ws| self.agents(ws))
            .collect();
        let alerts = &mut self.inbox.alerts;
        alerts.receipts.retain(|(ws, id), _| {
            self.panes
                .get(id)
                .is_some_and(|p| p.summary.workspace_id == *ws)
        });
        // A report replacing an inferred wait updates its visible button.
        // Never revive an expired, read or muted alert for that same wait.
        let current: HashMap<_, _> = targets.iter().map(|p| ((p.workspace, p.pane), p)).collect();
        let refresh = |old: &mut InboxPane| {
            let Some(&next) = current.get(&(old.workspace, old.pane)) else {
                return false;
            };
            if old.generation == next.generation
                && old.role == next.role
                && old.status.waiting()
                && next.status.waiting()
                && matches!(old.status, InboxStatus::Agent(_))
                    != matches!(next.status, InboxStatus::Agent(_))
            {
                old.status = next.status;
            }
            old == next
        };
        alerts.pending.retain_mut(refresh);
        alerts.desktop.retain(|_, target| refresh(target));
        if let Some(target) = &mut self.toast.inbox_target {
            let previous = target.status;
            if !refresh(target) {
                self.toast = Default::default();
            } else if previous != target.status
                && let Some((text, ..)) = &mut self.toast.current
                && let Some(detail) = text.strip_prefix(previous.label())
            {
                *text = format!("{}{detail}", target.status.label());
            }
        }
        let desktop = targets
            .into_iter()
            .filter_map(|target| alerts.observe(target, config))
            .collect();
        self.show_next_inbox_alert();
        desktop
    }

    pub fn show_next_inbox_alert(&mut self) -> bool {
        if self.toast.current.is_some() || !self.workspace_banner_allowed() {
            return false;
        }
        while let Some(target) = self.inbox.alerts.pending.pop_front() {
            if !self.current_inbox_pane(&target) {
                continue;
            }
            let ws = self
                .workspaces
                .iter()
                .find(|ws| ws.id == target.workspace)
                .unwrap();
            let workspace = crate::workspace_labels::workspace_display_label(ws, &self.workspaces);
            let Some((_, name)) = self
                .terminal_tabs(ws)
                .into_iter()
                .find(|(id, _)| *id == target.pane)
            else {
                continue;
            };
            self.show_toast(
                format!("{} · Open {workspace} · {name}", target.status.label()),
                false,
            );
            self.toast.inbox_target = Some(target);
            return true;
        }
        false
    }

    pub fn read_inbox_pane(&mut self, target: &InboxPane) {
        if !self.current_inbox_pane(target) {
            return;
        }
        if let InboxStatus::Report(report) = target.status
            && report.state == ProgramState::Done
            && !self.inbox.reads.mark(
                target.workspace,
                InboxReceipt::Done {
                    pane_id: target.pane,
                    revision: report.revision,
                },
            )
        {
            self.inbox
                .alerts
                .receipts
                .entry((target.workspace, target.pane))
                .or_default()
                .read_done = Some(report.revision);
        }
        if self.toast.inbox_target.as_ref() == Some(target) {
            self.toast = Default::default();
        }
        self.inbox.alerts.pending.retain(|p| p != target);
        self.inbox.alerts.desktop.retain(|_, p| p != target);
    }
}
