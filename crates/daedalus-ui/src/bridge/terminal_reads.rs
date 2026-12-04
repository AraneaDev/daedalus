use super::{
    AnchoredScrollback, UiCommand, UiEvent, UiEventSink, background_rpc,
    rpc::{ResizeClaims, RpcConnection},
};
use daedalus_proto::actions::{ActionRequest, ActionResult, ClientActionSource, VERSION};
use daedalus_proto::actions_v2::{ActionRequest as ActionRequestV2, ActionValue, TerminalUpdate};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::{Id, JoinSet};
use uuid::Uuid;

const MAX_ACTIVE: usize = 4;
const MAX_WAITING: usize = 32;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Snapshot {
        updates: bool,
        resize_claim: Option<Uuid>,
        live_recovery: bool,
    },
    Search,
    Scrollback {
        skip: usize,
        slice: Option<usize>,
    },
    ScrollbackAt,
}

#[derive(Clone, Copy)]
struct Scope {
    pane_id: PaneId,
    generation: u64,
    kind: Kind,
}

impl Scope {
    fn same_lane(self, other: Self) -> bool {
        self.pane_id == other.pane_id
            && std::mem::discriminant(&self.kind) == std::mem::discriminant(&other.kind)
    }

    fn failed(self, message: String) -> UiEvent {
        let Self {
            pane_id,
            generation,
            kind,
        } = self;
        match kind {
            Kind::Snapshot { .. } => self.snapshot_event(None),
            Kind::Search => UiEvent::SearchFailed {
                pane_id,
                generation,
                message,
            },
            Kind::ScrollbackAt => UiEvent::ScrollbackAt {
                pane_id,
                ticket: generation,
                result: Err(message),
            },
            Kind::Scrollback { .. } => UiEvent::ScrollbackFailed {
                pane_id,
                generation,
                message,
            },
        }
    }

    fn received(self, response: Result<ResponsePayload, String>) -> UiEvent {
        let Self {
            pane_id,
            generation,
            kind,
        } = self;
        let payload = match response {
            Ok(payload) => payload,
            Err(message) => return self.failed(message),
        };
        match (kind, payload) {
            (Kind::Snapshot { .. }, ResponsePayload::Snapshot(snapshot))
                if snapshot.pane_id == pane_id =>
            {
                self.snapshot_event(Some(snapshot))
            }
            (Kind::Snapshot { .. }, _) => {
                self.failed("Unexpected reply to terminal snapshot.".into())
            }
            (
                Kind::Search,
                ResponsePayload::SearchMatches {
                    pane_id: source,
                    total_scrollback,
                    matches,
                }
                | ResponsePayload::Action(ActionResult::SearchMatches {
                    pane_id: source,
                    total_scrollback,
                    matches,
                }),
            ) if source == pane_id => UiEvent::SearchResults {
                pane_id,
                generation,
                total_scrollback,
                matches,
            },
            (
                Kind::Scrollback { skip, slice },
                ResponsePayload::ScrollbackRows {
                    pane_id: source,
                    total_scrollback,
                    mut rows,
                    mut page,
                },
            ) if source == pane_id => {
                if let Some(count) = slice {
                    // The widened legacy request describes a different window.
                    page = None;
                    rows.drain(..skip.min(rows.len()));
                    rows.truncate(count);
                    for (index, row) in rows.iter_mut().enumerate() {
                        row.row_index = index as u16;
                    }
                }
                UiEvent::ScrollbackLoaded {
                    pane_id,
                    generation,
                    total_scrollback,
                    page,
                    rows,
                }
            }
            (
                Kind::ScrollbackAt,
                ResponsePayload::ScrollbackAt {
                    pane_id: source,
                    history_generation,
                    total_scrollback,
                    offset_from_bottom,
                    page,
                    rows,
                },
            ) if source == pane_id => UiEvent::ScrollbackAt {
                pane_id,
                ticket: generation,
                result: Ok(AnchoredScrollback {
                    history_generation,
                    total_scrollback,
                    offset_from_bottom,
                    page,
                    rows,
                }),
            },
            (Kind::Search, _) => self.failed("Unexpected reply to terminal search.".into()),
            (Kind::Scrollback { .. } | Kind::ScrollbackAt, _) => {
                self.failed("Unexpected reply to terminal scrollback.".into())
            }
        }
    }
    fn snapshot_event(self, snapshot: Option<daedalus_proto::GridSnapshot>) -> UiEvent {
        if matches!(
            self.kind,
            Kind::Snapshot {
                live_recovery: true,
                ..
            }
        ) {
            UiEvent::RecoveredSnapshot {
                pane_id: self.pane_id,
                snapshot,
            }
        } else {
            UiEvent::DeferredSnapshot {
                pane_id: self.pane_id,
                snapshot,
                retry_on_visible: false,
            }
        }
    }

    fn recovered(
        self,
        session_id: Uuid,
        resize_claims: &ResizeClaims,
        update: TerminalUpdate,
    ) -> UiEvent {
        let Kind::Snapshot { resize_claim, .. } = self.kind else {
            return self.failed("Unexpected terminal update.".into());
        };
        let Some(snapshot) = update
            .snapshot
            .filter(|snapshot| snapshot.pane_id == self.pane_id)
        else {
            return self.failed("Unexpected reply to terminal snapshot.".into());
        };
        if !update.deltas.is_empty() {
            return self.failed("Unexpected deltas in a terminal snapshot.".into());
        }
        if update.resize_owner != Some(session_id)
            && let Some(claim) = resize_claim
        {
            let mut claims = resize_claims.lock().expect("resize claims lock");
            // A snapshot started before a newer explicit resize claim cannot retire that claim.
            if claims.get(&self.pane_id) == Some(&claim) {
                claims.remove(&self.pane_id);
            }
        }
        self.received(Ok(ResponsePayload::Snapshot(snapshot)))
    }
}

pub(super) struct Read {
    scope: Scope,
    pub(super) request: ClientMessage,
}

impl Read {
    pub(super) fn prepare(command: &UiCommand, conn: &RpcConnection) -> Option<Self> {
        let (pane_id, generation, kind, request) = match *command {
            UiCommand::RecoverSnapshot { pane_id }
            | UiCommand::RetryDeferredSnapshot { pane_id } => {
                let updates = conn.supports("terminal.updates");
                let request = if updates {
                    conn.action_message(ActionRequestV2::TerminalUpdates {
                        pane_id,
                        after: None,
                    })
                } else {
                    conn.prepare_background(ClientMessage::GetSnapshot { pane_id })
                };
                let resize_claim = conn
                    .resize_claims
                    .lock()
                    .expect("resize claims lock")
                    .get(&pane_id)
                    .copied();
                (
                    pane_id,
                    0,
                    Kind::Snapshot {
                        updates,
                        resize_claim,
                        live_recovery: matches!(command, UiCommand::RecoverSnapshot { .. }),
                    },
                    request,
                )
            }
            UiCommand::SearchPane {
                pane_id,
                ref query,
                case_sensitive,
                generation,
            } => {
                let request = if conn.capabilities.action_api_version == Some(VERSION) {
                    ClientMessage::ExecuteActionFrom {
                        request: ActionRequest::SearchPane {
                            pane_id,
                            query: query.clone(),
                            case_sensitive,
                        },
                        source: ClientActionSource::Desktop,
                    }
                } else {
                    ClientMessage::SearchPane {
                        pane_id,
                        query: query.clone(),
                        case_sensitive,
                    }
                };
                (
                    pane_id,
                    generation,
                    Kind::Search,
                    conn.prepare_background(request),
                )
            }
            UiCommand::RequestScrollbackAt {
                pane_id,
                ticket,
                abs_row,
                history_generation,
                count,
            } => (
                pane_id,
                ticket,
                Kind::ScrollbackAt,
                conn.action_message(ActionRequestV2::TerminalScrollbackAt {
                    pane_id,
                    abs_row,
                    history_generation,
                    count,
                }),
            ),
            UiCommand::RequestScrollback {
                pane_id,
                generation,
                offset_from_bottom,
                count,
                live_rows,
            } => {
                // Old daemons clamp at the retained history length. Read their full
                // legacy window and extract the requested physical page locally.
                let extra = if conn.capabilities.bounded_scrollback_offsets_supported {
                    0
                } else {
                    live_rows.saturating_sub(count)
                };
                let request = ClientMessage::GetScrollback {
                    pane_id,
                    offset_from_bottom: offset_from_bottom.saturating_sub(extra),
                    count: count + extra,
                };
                let request = if extra == 0 {
                    conn.prepare_background(request)
                } else {
                    request
                };
                let kind = Kind::Scrollback {
                    skip: extra.saturating_sub(offset_from_bottom),
                    slice: (extra > 0).then_some(count),
                };
                (pane_id, generation, kind, request)
            }
            _ => return None,
        };
        Some(Self {
            scope: Scope {
                pane_id,
                generation,
                kind,
            },
            request,
        })
    }

    async fn fetch(
        self,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) -> Result<ResponsePayload, String> {
        if matches!(self.scope.kind, Kind::Snapshot { updates: true, .. }) {
            let mut stream =
                background_rpc::connect(endpoint, auth_token, "terminal recovery").await?;
            return background_rpc::call(&mut stream, "terminal recovery", 2, self.request).await;
        }
        background_rpc::request(endpoint, auth_token, "terminal read", self.request).await
    }

    #[cfg(test)]
    pub(super) fn reply(&self, response: ResponsePayload) -> UiEvent {
        self.scope.received(Ok(response))
    }
}

pub(super) struct Lane<'a> {
    endpoint: &'a Path,
    auth_token: Option<&'a str>,
    sink: &'a Arc<dyn UiEventSink>,
    session_id: Uuid,
    resize_claims: ResizeClaims,
    waiting: VecDeque<Read>,
    active: HashMap<Id, Scope>,
    jobs: JoinSet<Result<ResponsePayload, String>>,
}

impl<'a> Lane<'a> {
    pub(super) fn new(
        endpoint: &'a Path,
        auth_token: Option<&'a str>,
        sink: &'a Arc<dyn UiEventSink>,
        conn: &RpcConnection,
    ) -> Self {
        Self {
            endpoint,
            auth_token,
            sink,
            session_id: conn.session_id,
            resize_claims: Arc::clone(&conn.resize_claims),
            waiting: VecDeque::new(),
            active: HashMap::new(),
            jobs: JoinSet::new(),
        }
    }

    pub(super) fn enqueue(&mut self, read: Read) {
        if let Some(waiting) = self
            .waiting
            .iter_mut()
            .find(|waiting| waiting.scope.same_lane(read.scope))
        {
            *waiting = read;
        } else if self.waiting.len() < MAX_WAITING {
            self.waiting.push_back(read);
        } else {
            self.sink.emit(
                read.scope
                    .failed("Too many pending terminal reads. Try again.".into()),
            );
        }
        self.start_ready();
    }

    fn start_ready(&mut self) {
        while self.active.len() < MAX_ACTIVE {
            let Some(index) = self.waiting.iter().position(|read| {
                !self
                    .active
                    .values()
                    .any(|active| active.same_lane(read.scope))
            }) else {
                break;
            };
            let read = self.waiting.remove(index).expect("waiting terminal read");
            let scope = read.scope;
            let endpoint = self.endpoint.to_owned();
            let auth_token = self.auth_token.map(str::to_owned);
            let job = self.jobs.spawn(async move {
                tokio::time::timeout(READ_TIMEOUT, read.fetch(&endpoint, auth_token.as_deref()))
                    .await
                    .unwrap_or_else(|_| Err("Terminal read timed out.".into()))
            });
            self.active.insert(job.id(), scope);
        }
    }

    pub(super) fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub(super) async fn complete_next(&mut self) {
        let Some(result) = self.jobs.join_next_with_id().await else {
            return;
        };
        let id = result
            .as_ref()
            .map_or_else(|error| error.id(), |(id, _)| *id);
        let Some(scope) = self.active.remove(&id) else {
            return;
        };
        if !self.waiting.iter().any(|read| read.scope.same_lane(scope)) {
            let event = match result {
                Ok((_, Ok(response)))
                    if matches!(scope.kind, Kind::Snapshot { updates: true, .. }) =>
                {
                    if let ResponsePayload::ActionV2(reply) = response
                        && let ActionValue::Terminal(update) = reply.result
                    {
                        scope.recovered(self.session_id, &self.resize_claims, update)
                    } else {
                        scope.failed("Unexpected typed reply to terminal snapshot.".into())
                    }
                }
                Ok((_, response)) => scope.received(response),
                Err(_) => scope.failed("Terminal read did not complete.".into()),
            };
            self.sink.emit(event);
        }
        self.start_ready();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::GridSnapshot;

    #[tokio::test]
    async fn an_older_recovery_cannot_clear_a_newer_resize_claim() {
        let (client, _peer) = super::super::test_support::ipc_pair().await;
        let sink = Arc::new(super::super::test_support::NoopSink);
        let mut conn = RpcConnection::new(client, sink);
        conn.capabilities
            .action_v2_ids
            .push("terminal.updates".into());
        let pane_id = PaneId::new();
        let claim = |stamp| {
            conn.resize_claims.lock().unwrap().insert(pane_id, stamp);
        };
        let still_claimed = || conn.resize_claims.lock().unwrap().get(&pane_id).copied();
        let update = |id| TerminalUpdate {
            snapshot: Some(GridSnapshot {
                pane_id: id,
                seq: 1,
                cols: 80,
                rows: 24,
                scrollback_len: 0,
                history_generation: 0,
                terminal_modes: Default::default(),
                cursor: Default::default(),
                rows_data: Vec::new(),
                activity: None,
                insight: None,
            }),
            deltas: Vec::new(),
            resize_owner: None,
        };

        let original = Uuid::new_v4();
        claim(original);
        let held = Read::prepare(&UiCommand::RecoverSnapshot { pane_id }, &conn).unwrap();
        let newer = Uuid::new_v4();
        claim(newer);
        let retry = Read::prepare(&UiCommand::RetryDeferredSnapshot { pane_id }, &conn).unwrap();
        assert!(held.scope.same_lane(retry.scope));
        assert!(matches!(
            held.scope
                .recovered(conn.session_id, &conn.resize_claims, update(pane_id)),
            UiEvent::RecoveredSnapshot {
                snapshot: Some(_),
                ..
            }
        ));
        assert_eq!(still_claimed(), Some(newer));

        assert!(matches!(
            retry
                .scope
                .recovered(conn.session_id, &conn.resize_claims, update(PaneId::new())),
            UiEvent::DeferredSnapshot { snapshot: None, .. }
        ));
        assert_eq!(still_claimed(), Some(newer));
        assert!(matches!(
            retry
                .scope
                .recovered(conn.session_id, &conn.resize_claims, update(pane_id)),
            UiEvent::DeferredSnapshot {
                snapshot: Some(_),
                retry_on_visible: false,
                ..
            }
        ));
        assert_eq!(still_claimed(), None);
        conn.close().await;
    }
}
