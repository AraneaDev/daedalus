use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::{ActionEvent, ActionEventPage, ActionOrigin};
use daedalus_proto::actions_v2::{self, ActionKind, EventCursor, EventPage};
use std::collections::VecDeque;
use uuid::Uuid;

const RETAINED_EVENTS: usize = 256;

pub(super) struct ActionLog {
    cursor: EventCursor,
    entries: VecDeque<actions_v2::ActionEvent>,
}

impl Default for ActionLog {
    fn default() -> Self {
        Self {
            cursor: EventCursor {
                epoch: Uuid::new_v4(),
                sequence: 0,
            },
            entries: VecDeque::with_capacity(RETAINED_EVENTS),
        }
    }
}

impl ActionLog {
    pub(super) fn record(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        action: ActionKind,
        origin: ActionOrigin,
    ) -> EventCursor {
        self.append(workspace_id, action.id(), origin)
    }

    pub(super) fn record_runtime_update(&mut self, workspace_id: WorkspaceId) {
        self.append(
            Some(workspace_id),
            "workspace.runtime_updated",
            ActionOrigin::DaemonBackground,
        );
    }

    fn append(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        action: &'static str,
        origin: ActionOrigin,
    ) -> EventCursor {
        self.cursor.sequence += 1;
        if self.entries.len() == RETAINED_EVENTS {
            self.entries.pop_front();
        }
        self.entries.push_back(actions_v2::ActionEvent {
            cursor: self.cursor,
            workspace_id,
            action: action.into(),
            origin,
        });
        self.cursor
    }

    pub(super) fn cursor(&self) -> EventCursor {
        self.cursor
    }

    fn gap(&self, after: u64) -> bool {
        let oldest = self
            .entries
            .front()
            .map_or(0, |entry| entry.cursor.sequence);
        after > self.cursor.sequence || after < oldest.saturating_sub(1)
    }

    pub(super) fn page(&self, after: u64) -> ActionEventPage {
        let gap = self.gap(after);
        ActionEventPage {
            cursor: self.cursor.sequence,
            gap,
            events: self
                .entries
                .iter()
                .filter(|event| gap || event.cursor.sequence > after)
                .filter_map(|event| {
                    Some(ActionEvent {
                        cursor: event.cursor.sequence,
                        workspace_id: event.workspace_id?,
                        action: event.action.clone(),
                        origin: match event.origin {
                            ActionOrigin::HumanAuthenticated
                            | ActionOrigin::AutomationAuthenticated
                            | ActionOrigin::DaemonBackground
                            | ActionOrigin::LocalHook => ActionOrigin::DaemonRpc,
                            origin => origin,
                        },
                    })
                })
                .collect(),
        }
    }

    pub(super) fn page_v2(&self, after: Option<EventCursor>) -> EventPage {
        let gap =
            after.is_some_and(|after| after.epoch != self.cursor.epoch || self.gap(after.sequence));
        EventPage {
            cursor: self.cursor,
            gap,
            events: match after {
                Some(after) if !gap => self
                    .entries
                    .iter()
                    .filter(|event| event.cursor.sequence > after.sequence)
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
}

#[cfg(test)]
#[test]
fn action_log_reports_a_gap_and_recovers_from_a_future_cursor() {
    let mut log = ActionLog::default();
    for _ in 0..=RETAINED_EVENTS {
        log.record(
            Some(WorkspaceId::new()),
            ActionKind::ClosePane,
            ActionOrigin::DesktopDeclared,
        );
    }
    let recovered = log.page(0);
    assert!(recovered.gap);
    assert_eq!(recovered.events.len(), RETAINED_EVENTS);
    assert_eq!(recovered.events[0].cursor, 2);
    assert_eq!(log.page(recovered.cursor - 1).events.len(), 1);
    assert!(!log.page(recovered.cursor).gap);
    assert!(log.page(recovered.cursor + 1).gap);
}

#[cfg(test)]
#[test]
fn v2_feed_uses_the_daemon_epoch_for_recovery() {
    let mut first = ActionLog::default();
    let start = first.page_v2(None);
    assert!(!start.gap);
    assert_eq!(start.cursor.sequence, 0);
    first.record(
        Some(WorkspaceId::new()),
        ActionKind::CloseWorkspace,
        ActionOrigin::DaemonRpc,
    );
    let latest = first.page_v2(Some(start.cursor));
    assert!(!latest.gap);
    assert_eq!(latest.events.len(), 1);
    assert_eq!(latest.events[0].cursor.sequence, 1);
    let second = ActionLog::default();
    let restarted = second.page_v2(Some(latest.cursor));
    assert!(restarted.gap);
    assert!(restarted.events.is_empty());
    assert_ne!(restarted.cursor.epoch, start.cursor.epoch);
}
