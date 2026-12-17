//! Deduplication for accepted v2 mutations.

use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::{ActionCall, ActionReply, ActionRequest};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::future::Future;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::OnceCell;
use uuid::Uuid;

type Reply = Result<ActionReply, ProtoError>;

struct AcceptedCall {
    fingerprint: [u8; 32],
    origin: ActionOrigin,
    reply: Option<Arc<OnceCell<Reply>>>,
}

// Plan replies have a separate budget so routine terminal actions cannot expire a claim.
const RETAINED_PLAN_REPLIES: usize = 16;
const RETAINED_ACTION_REPLIES: usize = 256;
const RETAINED_REPLY_BYTES: usize = daedalus_proto::MAX_FRAME_SIZE;
// Request IDs stay reserved after their reply expires, but not forever: a long-lived browser
// session sends a fresh ID for every mutation, keystrokes included, so an unbounded set grows
// for as long as the daemon runs. Evicting the oldest random UUIDv4 makes a reuse collision
// negligible while bounding memory to a few MB.
const RESERVED_REQUEST_IDS: usize = 65_536;

#[derive(Default)]
struct ReplyWindow {
    completed: VecDeque<(Uuid, usize)>,
    bytes: usize,
}

struct CallCache {
    by_id: HashMap<Uuid, AcceptedCall>,
    // Reserved IDs in insertion order, so the oldest is evicted first.
    reserved: VecDeque<Uuid>,
    reserved_limit: usize,
    plan_replies: ReplyWindow,
    action_replies: ReplyWindow,
}

impl CallCache {
    fn with_reserved_limit(reserved_limit: usize) -> Self {
        Self {
            by_id: HashMap::new(),
            reserved: VecDeque::new(),
            reserved_limit,
            plan_replies: ReplyWindow::default(),
            action_replies: ReplyWindow::default(),
        }
    }

    fn reserve(&mut self, id: Uuid, call: AcceptedCall) {
        self.by_id.insert(id, call);
        self.reserved.push_back(id);
        while self.reserved.len() > self.reserved_limit {
            let evicted = self.reserved.pop_front().expect("over-limit request IDs");
            // An evicted call may still be running; its waiters hold the reply cell, and
            // `retain_reply` skips IDs that are no longer reserved.
            self.by_id.remove(&evicted);
        }
    }

    fn retain_reply(&mut self, id: Uuid, is_plan: bool, bytes: Option<usize>) {
        let Some(call) = self.by_id.get_mut(&id) else {
            // Evicted while in flight: the reply goes to its waiters but is not cached.
            return;
        };
        let Some(bytes) = bytes.filter(|&bytes| bytes <= RETAINED_REPLY_BYTES) else {
            call.reply = None;
            return;
        };
        let (window, limit) = if is_plan {
            (&mut self.plan_replies, RETAINED_PLAN_REPLIES)
        } else {
            (&mut self.action_replies, RETAINED_ACTION_REPLIES)
        };
        window.completed.push_back((id, bytes));
        window.bytes += bytes;
        while window.completed.len() > limit || window.bytes > RETAINED_REPLY_BYTES {
            let (expired, size) = window.completed.pop_front().expect("over-budget replies");
            window.bytes -= size;
            // Keep the identity reserved even after releasing the result, unless the ID
            // window has already evicted it.
            if let Some(call) = self.by_id.get_mut(&expired) {
                call.reply = None;
            }
        }
    }
}

// Count encoded payload bytes without allocating a second copy of the reply.
fn reply_size(reply: &Reply) -> Option<usize> {
    #[derive(Default)]
    struct ByteCount(usize);

    impl Write for ByteCount {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut count = ByteCount::default();
    serde_json::to_writer(&mut count, reply).ok()?;
    Some(count.0)
}

pub(super) struct ActionCalls {
    cache: Mutex<CallCache>,
}

impl Default for ActionCalls {
    fn default() -> Self {
        Self::with_reserved_limit(RESERVED_REQUEST_IDS)
    }
}

impl ActionCalls {
    fn with_reserved_limit(reserved_limit: usize) -> Self {
        Self {
            cache: Mutex::new(CallCache::with_reserved_limit(reserved_limit)),
        }
    }

    pub(super) async fn execute<F, Fut>(
        &self,
        call: &ActionCall,
        origin: ActionOrigin,
        execute: F,
    ) -> Reply
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Reply>,
    {
        if !call.request.mutates() {
            return execute().await;
        }
        let id = call.request_id.filter(|id| !id.is_nil()).ok_or_else(|| {
            ProtoError::InvalidRequest("Mutations require a non-nil request_id.".into())
        })?;
        let mut canonical = serde_json::to_value(call)
            .map_err(|_| ProtoError::Internal("Could not encode action call.".into()))?;
        canonical.sort_all_objects();
        let fingerprint = Sha256::digest(canonical.to_string()).into();
        let is_plan = matches!(call.request, ActionRequest::AgentPlanApply { .. });
        let reply = {
            let mut cache = self.cache.lock().unwrap_or_else(|err| err.into_inner());
            let cache = &mut *cache;
            match cache.by_id.entry(id) {
                Entry::Occupied(entry) => {
                    let cached = entry.get();
                    if cached.fingerprint != fingerprint || cached.origin != origin {
                        return Err(ProtoError::InvalidRequest(
                            "This request_id is already in use by a different call.".into(),
                        ));
                    }
                    Arc::clone(cached.reply.as_ref().ok_or_else(|| {
                        let message = if is_plan {
                            "This plan action reply expired. Read current plan status before retrying."
                        } else {
                            "This action reply expired. Read current state before retrying."
                        };
                        ProtoError::InvalidRequest(message.into())
                    })?)
                }
                Entry::Vacant(_) => {
                    let reply = Arc::new(OnceCell::new());
                    cache.reserve(
                        id,
                        AcceptedCall {
                            fingerprint,
                            origin,
                            reply: Some(Arc::clone(&reply)),
                        },
                    );
                    reply
                }
            }
        };
        reply
            .get_or_init(|| async {
                let reply = execute().await;
                let bytes = reply_size(&reply);
                self.cache
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .retain_reply(id, is_plan, bytes);
                reply
            })
            .await
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::actions_v2::{ActionValue, EventCursor};
    use daedalus_proto::{ResponsePayload, WorkspaceId};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn ordinary_mutation() -> ActionCall {
        ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request: ActionRequest::CloseWorkspace {
                workspace_id: WorkspaceId::new(),
                compose_down: false,
                remove_worktree: false,
                force_remove_worktree: false,
                remove_clean_team_worktrees: false,
                reviewed_team_worktrees: None,
            },
        }
    }

    fn receipt() -> Reply {
        Ok(ActionReply {
            result: ResponsePayload::Ok.into(),
            cursor: EventCursor {
                epoch: Uuid::nil(),
                sequence: 1,
            },
        })
    }

    #[tokio::test]
    async fn ordinary_reply_expires_without_releasing_the_request_id() {
        let calls = ActionCalls::default();
        let earliest = ordinary_mutation();
        calls
            .execute(&earliest, ActionOrigin::Http, async || receipt())
            .await
            .unwrap();
        let mut latest = earliest.clone();
        for _ in 0..256 {
            latest.request_id = Some(Uuid::new_v4());
            calls
                .execute(&latest, ActionOrigin::Http, async || receipt())
                .await
                .unwrap();
        }
        assert_eq!(
            calls
                .execute(&latest, ActionOrigin::Http, async || panic!("re-executed"))
                .await,
            receipt()
        );
        let expired = calls
            .execute(&earliest, ActionOrigin::Http, async || {
                panic!("re-executed")
            })
            .await
            .unwrap_err();
        assert!(expired.to_string().contains("reply expired"));

        let mut changed = earliest.clone();
        changed.request = ordinary_mutation().request;
        for (call, origin) in [
            (&changed, ActionOrigin::Http),
            (&earliest, ActionOrigin::DaemonRpc),
        ] {
            let error = calls
                .execute(call, origin, async || panic!("re-executed"))
                .await
                .unwrap_err();
            assert!(error.to_string().contains("already in use"));
        }
    }

    #[tokio::test]
    async fn oldest_request_id_is_released_past_the_reserved_window() {
        const LIMIT: usize = 4;
        let calls = ActionCalls::with_reserved_limit(LIMIT);
        let earliest = ordinary_mutation();
        calls
            .execute(&earliest, ActionOrigin::Http, async || receipt())
            .await
            .unwrap();
        let mut latest = earliest.clone();
        for _ in 0..LIMIT {
            latest.request_id = Some(Uuid::new_v4());
            calls
                .execute(&latest, ActionOrigin::Http, async || receipt())
                .await
                .unwrap();
        }

        let mut reused = earliest.clone();
        reused.request = ordinary_mutation().request;
        let executions = AtomicUsize::new(0);
        assert_eq!(
            calls
                .execute(&reused, ActionOrigin::Http, async || {
                    executions.fetch_add(1, Ordering::Relaxed);
                    receipt()
                })
                .await,
            receipt()
        );
        assert_eq!(executions.load(Ordering::Relaxed), 1);

        let mut changed = latest.clone();
        changed.request = ordinary_mutation().request;
        let error = calls
            .execute(&changed, ActionOrigin::Http, async || panic!("re-executed"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("already in use"));
    }

    #[tokio::test]
    async fn reserved_request_ids_stay_within_the_window() {
        const LIMIT: usize = 4;
        let calls = ActionCalls::with_reserved_limit(LIMIT);
        let mut call = ordinary_mutation();
        // Run past the reply window too, so expiring replies meet already evicted IDs.
        for _ in 0..RETAINED_ACTION_REPLIES + LIMIT {
            call.request_id = Some(Uuid::new_v4());
            calls
                .execute(&call, ActionOrigin::Http, async || receipt())
                .await
                .unwrap();
            let inner = calls.cache.lock().unwrap();
            assert!(inner.by_id.len() <= LIMIT);
            assert_eq!(inner.reserved.len(), inner.by_id.len());
            let window = &inner.action_replies;
            assert_eq!(
                window.bytes,
                window
                    .completed
                    .iter()
                    .map(|&(_, size)| size)
                    .sum::<usize>()
            );
        }
        assert_eq!(
            calls.cache.lock().unwrap().action_replies.completed.len(),
            RETAINED_ACTION_REPLIES
        );
    }

    #[tokio::test]
    async fn call_evicted_while_in_flight_still_answers_its_caller() {
        let calls = ActionCalls::with_reserved_limit(1);
        let pending = ordinary_mutation();
        let started = Notify::new();
        let finish = Notify::new();
        let (first, ()) = tokio::join!(
            calls.execute(&pending, ActionOrigin::Http, || async {
                started.notify_one();
                finish.notified().await;
                receipt()
            }),
            async {
                started.notified().await;
                let mut later = pending.clone();
                later.request_id = Some(Uuid::new_v4());
                calls
                    .execute(&later, ActionOrigin::Http, async || receipt())
                    .await
                    .unwrap();
                finish.notify_one();
            }
        );
        assert_eq!(first, receipt());
        let inner = calls.cache.lock().unwrap();
        assert!(!inner.by_id.contains_key(&pending.request_id.unwrap()));
        assert_eq!(inner.action_replies.completed.len(), 1);
    }

    #[tokio::test]
    async fn large_ordinary_replies_obey_a_byte_budget() {
        let calls = ActionCalls::default();
        let mut first = None;
        let mut latest = ordinary_mutation();
        for _ in 0..17 {
            latest.request_id = Some(Uuid::new_v4());
            first.get_or_insert_with(|| latest.clone());
            assert!(matches!(
                calls
                    .execute(&latest, ActionOrigin::Http, async || {
                        Err(ProtoError::InvalidRequest("x".repeat(1024 * 1024)))
                    })
                    .await,
                Err(ProtoError::InvalidRequest(message)) if message.len() == 1024 * 1024
            ));
        }
        let expired = calls
            .execute(&first.unwrap(), ActionOrigin::Http, async || {
                panic!("re-executed")
            })
            .await
            .unwrap_err();
        assert!(expired.to_string().contains("reply expired"));
        assert!(matches!(
            calls
                .execute(&latest, ActionOrigin::Http, async || panic!("re-executed"))
                .await,
            Err(ProtoError::InvalidRequest(message)) if message.len() == 1024 * 1024
        ));
    }

    #[tokio::test]
    async fn oldest_plan_reply_is_released_without_reusing_its_request_id() {
        use daedalus_proto::agent_plan::Command;

        let cache = ActionCalls::default();
        let request = ActionRequest::AgentPlanApply {
            workspace_id: WorkspaceId::new(),
            command: Command::Claim {
                plan_id: Uuid::new_v4(),
                assignee: "builder".into(),
            },
        };
        let earliest = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request,
        };
        let execute = || async {
            Ok(ActionReply {
                result: ResponsePayload::Ok.into(),
                cursor: EventCursor {
                    epoch: Uuid::nil(),
                    sequence: 1,
                },
            })
        };
        cache
            .execute(&earliest, ActionOrigin::Http, execute)
            .await
            .unwrap();
        for _ in 0..RETAINED_PLAN_REPLIES {
            let mut next = earliest.clone();
            next.request_id = Some(Uuid::new_v4());
            cache
                .execute(&next, ActionOrigin::Http, execute)
                .await
                .unwrap();
        }
        {
            let inner = cache.cache.lock().unwrap();
            assert_eq!(inner.plan_replies.completed.len(), RETAINED_PLAN_REPLIES);
            assert!(inner.by_id[&earliest.request_id.unwrap()].reply.is_none());
        }
        let replay = cache
            .execute(&earliest, ActionOrigin::Http, || async {
                panic!("an expired plan action must never execute again")
            })
            .await;
        assert!(replay.unwrap_err().to_string().contains("reply expired"));
    }

    #[tokio::test]
    async fn plan_call_remains_joinable_while_later_replies_fill_the_cache() {
        use daedalus_proto::agent_plan::Command;

        let calls = ActionCalls::default();
        let pending = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request: ActionRequest::AgentPlanApply {
                workspace_id: WorkspaceId::new(),
                command: Command::Claim {
                    plan_id: Uuid::new_v4(),
                    assignee: "builder".into(),
                },
            },
        };
        let started = Notify::new();
        let finish = Notify::new();
        let (first, retry) = tokio::join!(
            calls.execute(&pending, ActionOrigin::Http, || async {
                started.notify_one();
                finish.notified().await;
                receipt()
            }),
            async {
                started.notified().await;
                for _ in 0..RETAINED_PLAN_REPLIES {
                    let mut later = pending.clone();
                    later.request_id = Some(Uuid::new_v4());
                    calls
                        .execute(&later, ActionOrigin::Http, async || receipt())
                        .await
                        .unwrap();
                }
                finish.notify_one();
                calls
                    .execute(&pending, ActionOrigin::Http, async || panic!("re-executed"))
                    .await
            }
        );
        assert_eq!(first, receipt());
        assert_eq!(retry, receipt());
    }

    #[tokio::test]
    async fn concurrent_retries_execute_once_and_keep_the_original_reply() {
        let calls = ActionCalls::default();
        let request = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: Some(Uuid::new_v4()),
            request: ActionRequest::CloseWorkspace {
                workspace_id: WorkspaceId::new(),
                compose_down: false,
                remove_worktree: false,
                force_remove_worktree: false,
                remove_clean_team_worktrees: false,
                reviewed_team_worktrees: None,
            },
        };
        let executions = AtomicUsize::new(0);
        let execute = || async {
            let count = executions.fetch_add(1, Ordering::Relaxed) + 1;
            tokio::task::yield_now().await;
            Ok(ActionReply {
                result: ActionValue::from(ResponsePayload::Ok),
                cursor: EventCursor {
                    epoch: Uuid::new_v4(),
                    sequence: count as u64,
                },
            })
        };
        let (first, retry) = tokio::join!(
            calls.execute(&request, ActionOrigin::Http, execute),
            calls.execute(&request, ActionOrigin::Http, execute)
        );
        assert_eq!(first.unwrap(), retry.unwrap());
        assert_eq!(executions.load(Ordering::Relaxed), 1);
        let mut changed = request;
        changed.request = ActionRequest::TerminalInput {
            pane_id: daedalus_proto::PaneId::new(),
            text: "text".into(),
            submit: false,
        };
        assert!(
            calls
                .execute(&changed, ActionOrigin::Http, execute)
                .await
                .is_err()
        );
        assert!(
            calls
                .execute(&changed, ActionOrigin::DaemonRpc, execute)
                .await
                .is_err()
        );
        assert_eq!(executions.load(Ordering::Relaxed), 1);
    }
}
