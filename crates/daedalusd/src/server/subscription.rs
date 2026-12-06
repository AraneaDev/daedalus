use super::outbound::{AdmissionError, Outbound};
use daedalus_proto::{PaneId, ServerEvent, ServerMessage, WorkspaceId, encode_frame};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};
use tracing::warn;

#[derive(Default)]
pub(super) struct Subscription {
    filter: RwLock<SubscriptionFilter>,
}

impl Subscription {
    pub(super) async fn subscribe(
        &self,
        pane_ids: Option<Vec<PaneId>>,
        project_setup_events: bool,
    ) {
        let mut filter = self.filter.write().await;
        let pane_ids = pane_ids.map(|ids| ids.into_iter().collect::<HashSet<_>>());
        if let Some(allowed) = &pane_ids {
            filter
                .pending_resync
                .retain(|pane_id| allowed.contains(pane_id));
        }
        filter.active = true;
        filter.pane_ids = pane_ids;
        filter.project_setup_events = project_setup_events;
    }

    pub(super) async fn unsubscribe(&self) {
        *self.filter.write().await = SubscriptionFilter::default();
    }

    pub(super) async fn watch_membership(&self) {
        self.filter.write().await.workspace_membership_events = true;
    }

    pub(super) async fn watch_workbench(&self, workspace_id: WorkspaceId) {
        self.filter.write().await.workbench = Some(workspace_id);
    }
}

#[derive(Clone, Default)]
struct SubscriptionFilter {
    active: bool,
    pane_ids: Option<HashSet<PaneId>>,
    // Keep dropped-delta markers under the same lock as subscription changes.
    pending_resync: HashSet<PaneId>,
    /// Older UIs drop the connection on an event variant they do not know, so
    /// `ProjectSetupChanged` is sent only to connections that asked for it.
    project_setup_events: bool,
    workspace_membership_events: bool,
    workbench: Option<daedalus_proto::WorkspaceId>,
}

impl SubscriptionFilter {
    fn matches(&self, event: &ServerEvent) -> bool {
        if let ServerEvent::WorkbenchChanged { workspace_id, .. } = event {
            return self.workbench == Some(*workspace_id);
        }
        if matches!(event, ServerEvent::WorkspaceMembershipChanged) {
            return self.workspace_membership_events;
        }
        if !self.active {
            return false;
        }
        if matches!(event, ServerEvent::ProjectSetupChanged { .. }) {
            return self.project_setup_events;
        }
        let Some(allowed) = &self.pane_ids else {
            return true;
        };
        match event {
            ServerEvent::GridDelta(d) => allowed.contains(&d.pane_id),
            ServerEvent::PaneStatusChanged { pane_id, .. }
            | ServerEvent::AgentStateChanged { pane_id, .. }
            | ServerEvent::CommandFinished { pane_id, .. }
            | ServerEvent::PaneExited { pane_id, .. }
            | ServerEvent::ResyncRequired { pane_id } => allowed.contains(pane_id),
            ServerEvent::WorkspaceRuntimeUpdated { .. }
            | ServerEvent::ExternalStatusUpdated { .. }
            | ServerEvent::ProjectSetupChanged { .. }
            | ServerEvent::WorkspaceMembershipChanged
            | ServerEvent::WorkbenchChanged { .. } => false,
        }
    }
}

enum DrainResult {
    Drained,
    StillFull,
    Closed,
}

fn drain_pending_resync(pending_resync: &mut HashSet<PaneId>, out_tx: &Outbound) -> DrainResult {
    while let Some(&pane_id) = pending_resync.iter().next() {
        match out_tx.try_send(resync_frame(pane_id)) {
            Ok(()) => {
                pending_resync.remove(&pane_id);
            }
            Err(AdmissionError::Full) => return DrainResult::StillFull,
            Err(AdmissionError::Closed) => return DrainResult::Closed,
        }
    }
    DrainResult::Drained
}

fn resync_frame(pane_id: PaneId) -> Box<[u8]> {
    encode_frame(&ServerMessage::Event(ServerEvent::ResyncRequired {
        pane_id,
    }))
    .expect("resync marker fits the RPC frame")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SubscriberExit {
    Closed,
    Lagged,
}

/// Whether the forwarding loop keeps going after a step.
enum Flow {
    Continue,
    Stop(SubscriberExit),
}

/// Flushes parked resync markers, stopping only when the connection closed.
fn drain_or_break(pending_resync: &mut HashSet<PaneId>, out_tx: &Outbound) -> Flow {
    match drain_pending_resync(pending_resync, out_tx) {
        DrainResult::Closed => Flow::Stop(SubscriberExit::Closed),
        DrainResult::Drained | DrainResult::StillFull => Flow::Continue,
    }
}

/// Sends one broadcast event to the subscriber, parking a resync marker for
/// its pane instead when a recoverable frame cannot be queued.
async fn deliver_event(evt: ServerEvent, sub_filter: &Subscription, sub_out_tx: &Outbound) -> Flow {
    let mut filter = sub_filter.filter.write().await;
    if !filter.matches(&evt) {
        return Flow::Continue;
    }
    let recoverable_pane = match &evt {
        ServerEvent::GridDelta(delta) => Some(delta.pane_id),
        ServerEvent::ResyncRequired { pane_id } => Some(*pane_id),
        _ => None,
    };
    match drain_pending_resync(&mut filter.pending_resync, sub_out_tx) {
        DrainResult::Drained => {}
        DrainResult::StillFull => {
            if let Some(pane_id) = recoverable_pane {
                filter.pending_resync.insert(pane_id);
                return Flow::Continue;
            }
        }
        DrainResult::Closed => return Flow::Stop(SubscriberExit::Closed),
    }
    let frame = match encode_frame(&ServerMessage::Event(evt)) {
        Ok(frame) => frame,
        Err(error) => {
            if let Some(pane_id) = recoverable_pane {
                filter.pending_resync.insert(pane_id);
                return Flow::Continue;
            }
            warn!(kind = ?std::mem::discriminant(&error), "event cannot be delivered; disconnecting stale client");
            return Flow::Stop(SubscriberExit::Lagged);
        }
    };
    if let Some(pane_id) = recoverable_pane {
        match sub_out_tx.try_send(frame) {
            Ok(()) => {}
            Err(AdmissionError::Full) => {
                filter.pending_resync.insert(pane_id);
            }
            Err(AdmissionError::Closed) => return Flow::Stop(SubscriberExit::Closed),
        }
        Flow::Continue
    } else {
        drop(filter);
        if !sub_out_tx.send(frame).await {
            return Flow::Stop(SubscriberExit::Closed);
        }
        let mut filter = sub_filter.filter.write().await;
        drain_or_break(&mut filter.pending_resync, sub_out_tx)
    }
}

pub(super) async fn forward_subscriber_events(
    mut event_rx: broadcast::Receiver<ServerEvent>,
    sub_out_tx: Outbound,
    sub_filter: Arc<Subscription>,
) -> SubscriberExit {
    loop {
        let pending_pane = sub_filter
            .filter
            .read()
            .await
            .pending_resync
            .iter()
            .next()
            .copied();
        let recv_res = if let Some(pane_id) = pending_pane {
            tokio::select! {
                reservation = sub_out_tx.reserve(resync_frame(pane_id)) => {
                    let Some(reservation) = reservation else { break };
                    let mut filter = sub_filter.filter.write().await;
                    if filter.pending_resync.remove(&pane_id) {
                        reservation.send();
                    }
                    if let Flow::Stop(exit) = drain_or_break(&mut filter.pending_resync, &sub_out_tx) {
                        return exit;
                    }
                    continue;
                }
                res = event_rx.recv() => res,
            }
        } else {
            event_rx.recv().await
        };

        match recv_res {
            Ok(evt) => {
                if let Flow::Stop(exit) = deliver_event(evt, &sub_filter, &sub_out_tx).await {
                    return exit;
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                let has_subscription = {
                    let filter = sub_filter.filter.read().await;
                    filter.active
                        || filter.workspace_membership_events
                        || filter.workbench.is_some()
                };
                if has_subscription {
                    // Missing updates may affect any pane or workspace.
                    warn!(
                        skipped,
                        "event subscriber lagged; disconnecting stale client"
                    );
                    return SubscriberExit::Lagged;
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
    SubscriberExit::Closed
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use daedalus_proto::{CursorState, GridDelta};
    use std::path::PathBuf;
    use std::time::Duration;
    use tokio::sync::mpsc;

    use super::super::outbound::OutboundFrame;

    async fn recv_message(rx: &mut mpsc::Receiver<OutboundFrame>) -> Option<ServerMessage> {
        let frame = rx.recv().await?;
        daedalus_proto::read_frame(&mut frame.bytes.as_ref())
            .await
            .unwrap()
    }

    pub(in crate::server) fn dummy_delta(pane_id: PaneId, seq: u64) -> ServerEvent {
        ServerEvent::GridDelta(GridDelta {
            activity: None,
            insight: None,
            terminal_modes: Default::default(),
            pane_id,
            seq,
            cols: 80,
            rows: 24,
            cursor: CursorState::default(),
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: Vec::new(),
        })
    }

    #[test]
    fn project_setup_events_require_opt_in_for_global_and_scoped_filters() {
        let event = ServerEvent::ProjectSetupChanged {
            root_dir: PathBuf::from("/p"),
            assignments: Vec::new(),
        };
        for pane_ids in [None, Some(HashSet::new())] {
            let mut filter = SubscriptionFilter {
                active: true,
                pane_ids,
                project_setup_events: false,
                ..Default::default()
            };
            assert!(!filter.matches(&event));
            filter.project_setup_events = true;
            assert!(filter.matches(&event));
        }
    }

    #[tokio::test]
    async fn resync_required_is_delivered_after_backpressure_drains() {
        let (event_tx, _) = broadcast::channel(16);
        let event_rx = event_tx.subscribe();
        let (out_tx, mut out_rx) = Outbound::channel(2, 4096);
        let filter = Arc::new(Subscription::default());
        filter.subscribe(None, false).await;

        let handle = tokio::spawn(forward_subscriber_events(event_rx, out_tx, filter));

        let pane_id = PaneId::new();
        for seq in 1..=4 {
            event_tx.send(dummy_delta(pane_id, seq)).unwrap();
        }

        // Yield so forwarder fills the 2-slot mpsc and queues pending_resync
        tokio::time::sleep(Duration::from_millis(20)).await;

        let m1 = recv_message(&mut out_rx).await.unwrap();
        let m2 = recv_message(&mut out_rx).await.unwrap();
        assert!(matches!(
            m1,
            ServerMessage::Event(ServerEvent::GridDelta(_))
        ));
        assert!(matches!(
            m2,
            ServerMessage::Event(ServerEvent::GridDelta(_))
        ));

        // Even with no further events on event_tx, ResyncRequired must arrive
        let m3 = tokio::time::timeout(Duration::from_secs(1), recv_message(&mut out_rx))
            .await
            .expect("timed out waiting for ResyncRequired")
            .unwrap();
        assert_eq!(
            m3,
            ServerMessage::Event(ServerEvent::ResyncRequired { pane_id })
        );

        drop(event_tx);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("forwarder did not exit on broadcast close")
            .unwrap();
    }

    #[tokio::test]
    async fn terminal_events_coalesce_when_in_flight_bytes_fill_the_queue_budget() {
        let (event_tx, event_rx) = broadcast::channel(16);
        let pane_id = PaneId::new();
        let second_pane = PaneId::new();
        let first = dummy_delta(pane_id, 1);
        let first_wire = encode_frame(&ServerMessage::Event(first.clone())).unwrap();
        let (out_tx, mut out_rx) = Outbound::channel(8, first_wire.len());
        let filter = Arc::new(Subscription::default());
        filter.subscribe(None, false).await;
        let handle = tokio::spawn(forward_subscriber_events(
            event_rx,
            out_tx,
            Arc::clone(&filter),
        ));

        event_tx.send(first).unwrap();
        let writing = tokio::time::timeout(Duration::from_secs(1), out_rx.recv())
            .await
            .expect("first frame should reach writer")
            .unwrap();
        assert_eq!(writing.bytes, first_wire);
        event_tx.send(dummy_delta(pane_id, 2)).unwrap();
        event_tx
            .send(ServerEvent::ResyncRequired { pane_id })
            .unwrap();
        event_tx
            .send(ServerEvent::ResyncRequired {
                pane_id: second_pane,
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while filter.filter.read().await.pending_resync.len() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both affected panes should have one pending marker");
        assert!(out_rx.is_empty());

        drop(writing);
        let mut recovered = HashSet::new();
        for _ in 0..2 {
            let message = tokio::time::timeout(Duration::from_secs(1), recv_message(&mut out_rx))
                .await
                .expect("marker should reach writer without another event")
                .unwrap();
            let ServerMessage::Event(ServerEvent::ResyncRequired { pane_id }) = message else {
                panic!("expected resync marker, got {message:?}");
            };
            recovered.insert(pane_id);
        }
        assert_eq!(recovered, HashSet::from([pane_id, second_pane]));
        drop(event_tx);
        assert_eq!(handle.await.unwrap(), SubscriberExit::Closed);
        assert!(out_rx.is_empty());
    }

    #[tokio::test]
    async fn pending_resync_survives_only_for_continuously_subscribed_panes() {
        for unsubscribe in [false, true] {
            let (event_tx, event_rx) = broadcast::channel(16);
            let (out_tx, mut out_rx) = Outbound::channel(1, 4096);
            let filter = Arc::new(Subscription::default());
            let retired = PaneId::new();
            let retained = PaneId::new();
            filter.subscribe(Some(vec![retired, retained]), false).await;
            let handle = tokio::spawn(forward_subscriber_events(
                event_rx,
                out_tx,
                Arc::clone(&filter),
            ));
            event_tx.send(dummy_delta(retired, 1)).unwrap();
            event_tx.send(dummy_delta(retired, 2)).unwrap();
            if !unsubscribe {
                event_tx.send(dummy_delta(retained, 1)).unwrap();
            }
            // Hold the only output slot until the relay has marked the dropped deltas.
            tokio::time::timeout(Duration::from_secs(1), async {
                let expected = if unsubscribe { 1 } else { 2 };
                while filter.filter.read().await.pending_resync.len() != expected {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("dropped deltas marked pending");
            if unsubscribe {
                filter.unsubscribe().await;
                filter.subscribe(Some(vec![retired, retained]), false).await;
            } else {
                filter.subscribe(Some(vec![retained]), false).await;
            }
            assert_eq!(
                recv_message(&mut out_rx).await.unwrap(),
                ServerMessage::Event(dummy_delta(retired, 1))
            );
            let expected = if unsubscribe {
                let fresh = dummy_delta(retained, 2);
                event_tx.send(fresh.clone()).unwrap();
                fresh
            } else {
                ServerEvent::ResyncRequired { pane_id: retained }
            };
            let received = tokio::time::timeout(Duration::from_secs(1), recv_message(&mut out_rx))
                .await
                .expect("retained event")
                .unwrap();
            assert_eq!(received, ServerMessage::Event(expected));
            drop(event_tx);
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(1), handle)
                    .await
                    .unwrap()
                    .unwrap(),
                SubscriberExit::Closed
            );
            assert!(
                recv_message(&mut out_rx).await.is_none(),
                "retired recovery must never be queued"
            );
        }
    }

    #[tokio::test]
    async fn broadcast_lag_ends_subscription_instead_of_forwarding_incomplete_state() {
        let (events, receiver) = broadcast::channel(2);
        let (out_tx, mut out_rx) = Outbound::channel(4, 4096);
        let filter = Arc::new(Subscription {
            filter: RwLock::new(SubscriptionFilter {
                active: true,
                ..Default::default()
            }),
        });
        let skipped_pane = PaneId::new();
        let retained_pane = PaneId::new();
        events.send(dummy_delta(skipped_pane, 1)).unwrap();
        events
            .send(ServerEvent::ProjectSetupChanged {
                root_dir: PathBuf::from("/workspace"),
                assignments: Vec::new(),
            })
            .unwrap();
        events.send(dummy_delta(retained_pane, 1)).unwrap();
        events.send(dummy_delta(retained_pane, 2)).unwrap();

        let exit = tokio::time::timeout(
            Duration::from_secs(1),
            forward_subscriber_events(receiver, out_tx, filter),
        )
        .await
        .expect("a lagged stream cannot continue with a partial view");
        assert_eq!(exit, SubscriberExit::Lagged);
        assert!(recv_message(&mut out_rx).await.is_none());
    }

    #[tokio::test]
    async fn event_forwarder_exits_when_outbound_receiver_closes() {
        let (event_tx, _) = broadcast::channel(16);
        let event_rx = event_tx.subscribe();
        let (out_tx, out_rx) = Outbound::channel(1, 4096);
        let filter = Arc::new(Subscription::default());
        filter.subscribe(None, false).await;

        let handle = tokio::spawn(forward_subscriber_events(event_rx, out_tx, filter));
        drop(out_rx);

        event_tx.send(dummy_delta(PaneId::new(), 1)).unwrap();

        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("forwarder did not exit when outbound channel closed")
            .unwrap();
    }
}
