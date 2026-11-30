use super::{
    AnchoredScrollback, UiCommand, UiEvent, UiEventSink, background_rpc, rpc::RpcConnection,
};
use daedalus_proto::actions::{ActionRequest, ActionResult, ClientActionSource, VERSION};
use daedalus_proto::actions_v2::ActionRequest as ActionRequestV2;
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::{Id, JoinSet};

const MAX_ACTIVE: usize = 4;
const MAX_WAITING: usize = 32;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Snapshot,
    Search,
    Scrollback { skip: usize, slice: Option<usize> },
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
            Kind::Snapshot => UiEvent::DeferredSnapshot {
                pane_id,
                snapshot: None,
                retry_on_visible: false,
            },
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
            (Kind::Snapshot, ResponsePayload::Snapshot(snapshot))
                if snapshot.pane_id == pane_id =>
            {
                UiEvent::DeferredSnapshot {
                    pane_id,
                    snapshot: Some(snapshot),
                    retry_on_visible: false,
                }
            }
            (Kind::Snapshot, _) => self.failed("Unexpected reply to terminal snapshot.".into()),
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
                },
            ) if source == pane_id => {
                if let Some(count) = slice {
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
                    rows,
                },
            ) if source == pane_id => UiEvent::ScrollbackAt {
                pane_id,
                ticket: generation,
                result: Ok(AnchoredScrollback {
                    history_generation,
                    total_scrollback,
                    offset_from_bottom,
                    rows,
                }),
            },
            (Kind::Search, _) => self.failed("Unexpected reply to terminal search.".into()),
            (Kind::Scrollback { .. } | Kind::ScrollbackAt, _) => {
                self.failed("Unexpected reply to terminal scrollback.".into())
            }
        }
    }
}

pub(super) struct Read {
    scope: Scope,
    pub(super) request: ClientMessage,
}

impl Read {
    pub(super) fn prepare(command: &UiCommand, conn: &RpcConnection) -> Option<Self> {
        let (pane_id, generation, kind, request) = match *command {
            UiCommand::RetryDeferredSnapshot { pane_id } => (
                pane_id,
                0,
                Kind::Snapshot,
                conn.prepare_background(ClientMessage::GetSnapshot { pane_id }),
            ),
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

    #[cfg(test)]
    pub(super) fn reply(&self, response: ResponsePayload) -> UiEvent {
        self.scope.received(Ok(response))
    }
}

pub(super) struct Lane<'a> {
    endpoint: &'a Path,
    auth_token: Option<&'a str>,
    sink: &'a Arc<dyn UiEventSink>,
    waiting: VecDeque<Read>,
    active: HashMap<Id, Scope>,
    jobs: JoinSet<UiEvent>,
}

impl<'a> Lane<'a> {
    pub(super) fn new(
        endpoint: &'a Path,
        auth_token: Option<&'a str>,
        sink: &'a Arc<dyn UiEventSink>,
    ) -> Self {
        Self {
            endpoint,
            auth_token,
            sink,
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
            let Read { scope, request } =
                self.waiting.remove(index).expect("waiting terminal read");
            let endpoint = self.endpoint.to_owned();
            let auth_token = self.auth_token.map(str::to_owned);
            let job = self.jobs.spawn(async move {
                let request = background_rpc::request(
                    &endpoint,
                    auth_token.as_deref(),
                    "terminal read",
                    request,
                );
                match tokio::time::timeout(READ_TIMEOUT, request).await {
                    Ok(result) => scope.received(result),
                    Err(_) => scope.failed("Terminal read timed out.".into()),
                }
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
                Ok((_, event)) => event,
                Err(_) => scope.failed("Terminal read did not complete.".into()),
            };
            self.sink.emit(event);
        }
        self.start_ready();
    }
}
