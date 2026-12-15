use crate::terminal_wire::retained_delta_bytes;
use daedalus_proto::{FailureTrace, PaneId, PaneStatus, ProgramState, ServerEvent};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::{Notify, broadcast};

/// Live daemon observations only. Keep the private trace out of client events and
/// terminal frames out of the automation queue.
#[derive(Clone)]
pub(crate) enum Observation {
    Event(Box<ServerEvent>),
    Program(PaneId, ProgramState),
    Failure(PaneId, Option<Arc<FailureTrace>>),
}

const MAX_DELTA_BYTES: usize = 128 * 1024 * 1024;

/// Shares a byte budget across the terminal deltas retained by the event ring.
#[derive(Clone)]
pub(crate) struct EventPublisher {
    observations: Arc<std::sync::OnceLock<broadcast::Sender<(Instant, Observation)>>>,
    events: broadcast::Sender<ServerEvent>,
    history: Arc<Mutex<EventHistory>>,
    membership_changed: Arc<Notify>,
    byte_limit: usize,
}

#[derive(Default)]
struct EventHistory {
    next: u64,
    deltas: VecDeque<(u64, usize)>,
    bytes: usize,
}

impl EventPublisher {
    pub(crate) fn new(events: broadcast::Sender<ServerEvent>) -> Self {
        Self {
            observations: Arc::default(),
            events,
            history: Arc::default(),
            membership_changed: Arc::default(),
            byte_limit: MAX_DELTA_BYTES,
        }
    }

    pub(crate) fn listen(&self) -> Option<broadcast::Receiver<(Instant, Observation)>> {
        let (sender, receiver) = broadcast::channel(256);
        self.observations.set(sender).ok()?;
        Some(receiver)
    }

    pub(crate) fn observe(&self, observation: Observation) {
        if let Some(sender) = self.observations.get() {
            let _ = sender.send((Instant::now(), observation));
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }

    pub(crate) async fn membership_changed(&self) {
        self.membership_changed.notified().await;
    }

    pub(crate) fn send(&self, mut event: ServerEvent) -> bool {
        if matches!(event, ServerEvent::WorkspaceMembershipChanged) {
            self.membership_changed.notify_one();
        }
        if matches!(
            event,
            ServerEvent::AgentStateChanged { .. }
                | ServerEvent::PaneExited { .. }
                | ServerEvent::PaneStatusChanged {
                    status: PaneStatus::Exited { .. },
                    ..
                }
                | ServerEvent::WorkspaceMembershipChanged
        ) {
            self.observe(Observation::Event(Box::new(event.clone())));
        }
        let mut bytes = match &event {
            ServerEvent::GridDelta(delta) => retained_delta_bytes(delta),
            _ => 0,
        };
        let mut history = self.history.lock().unwrap_or_else(|err| err.into_inner());
        let position = history.next;
        if bytes != 0 {
            // The ring retains a suffix of sends. Count control messages in
            // the sequence so they can free the credit of overwritten deltas.
            let retained = self.events.len() as u64;
            while let Some(&(sequence, size)) = history.deltas.front() {
                if position.wrapping_sub(sequence) <= retained {
                    break;
                }
                history.bytes -= size;
                history.deltas.pop_front();
            }
            if bytes > self.byte_limit - history.bytes
                && let ServerEvent::GridDelta(delta) = event
            {
                event = ServerEvent::ResyncRequired {
                    pane_id: delta.pane_id,
                };
                bytes = 0;
            }
        }
        if self.events.send(event).is_err() {
            return false;
        }
        history.next = position.wrapping_add(1);
        if bytes != 0 {
            history.deltas.push_back((position, bytes));
            history.bytes += bytes;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{GridDelta, PaneId};

    #[test]
    fn terminal_deltas_resume_after_control_events_overwrite_a_charged_delta() {
        let (events, mut receiver) = broadcast::channel(4);
        let pane_id = PaneId::new();
        let delta = GridDelta {
            pane_id,
            seq: 1,
            cols: 2,
            rows: 1,
            cursor: Default::default(),
            dirty_rows: Vec::new(),
            history_generation: 0,
            scrollback_len: None,
            insight: None,
            activity: None,
            terminal_modes: Default::default(),
        };
        let publisher = EventPublisher {
            byte_limit: retained_delta_bytes(&delta),
            ..EventPublisher::new(events)
        };
        assert!(publisher.send(ServerEvent::GridDelta(delta.clone())));
        assert!(publisher.send(ServerEvent::GridDelta(delta.clone())));
        assert!(matches!(receiver.try_recv(), Ok(ServerEvent::GridDelta(_))));
        assert!(matches!(
            receiver.try_recv(),
            Ok(ServerEvent::ResyncRequired { pane_id: id }) if id == pane_id
        ));

        assert!(publisher.send(ServerEvent::GridDelta(delta.clone())));
        for _ in 0..4 {
            assert!(publisher.send(ServerEvent::WorkspaceMembershipChanged));
        }
        let mut current = publisher.subscribe();
        assert!(publisher.send(ServerEvent::GridDelta(delta)));
        assert!(matches!(current.try_recv(), Ok(ServerEvent::GridDelta(_))));
        assert!(matches!(
            receiver.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
        for _ in 0..3 {
            assert!(matches!(
                receiver.try_recv(),
                Ok(ServerEvent::WorkspaceMembershipChanged)
            ));
        }
        assert!(matches!(receiver.try_recv(), Ok(ServerEvent::GridDelta(_))));
    }
}
