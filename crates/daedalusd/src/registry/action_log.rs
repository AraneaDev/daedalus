use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::{ActionEvent, ActionEventPage, ActionOrigin};
use std::collections::VecDeque;

const RETAINED_EVENTS: usize = 256;

#[derive(Default)]
pub(super) struct ActionLog {
    cursor: u64,
    entries: VecDeque<ActionEvent>,
}

impl ActionLog {
    pub(super) fn record(
        &mut self,
        workspace_id: WorkspaceId,
        action: &'static str,
        origin: ActionOrigin,
    ) {
        self.cursor += 1;
        if self.entries.len() == RETAINED_EVENTS {
            self.entries.pop_front();
        }
        self.entries.push_back(ActionEvent {
            cursor: self.cursor,
            workspace_id,
            action: action.into(),
            origin,
        });
    }

    pub(super) fn page(&self, after: u64) -> ActionEventPage {
        let oldest = self.entries.front().map_or(0, |entry| entry.cursor);
        let gap = after > self.cursor || after < oldest.saturating_sub(1);
        ActionEventPage {
            cursor: self.cursor,
            gap,
            events: self
                .entries
                .iter()
                .filter(|event| gap || event.cursor > after)
                .cloned()
                .collect(),
        }
    }
}

#[cfg(test)]
#[test]
fn action_log_reports_a_gap_and_recovers_from_a_future_cursor() {
    let mut log = ActionLog::default();
    for _ in 0..=RETAINED_EVENTS {
        log.record(
            WorkspaceId::new(),
            "terminal.close",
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
