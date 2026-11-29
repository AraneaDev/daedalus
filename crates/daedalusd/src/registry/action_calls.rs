//! Deduplication for accepted v2 mutations.

use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::{ActionCall, ActionReply, ActionRequest};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::future::Future;
use std::sync::Arc;
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

type Reply = Result<ActionReply, ProtoError>;

struct AcceptedCall {
    fingerprint: [u8; 32],
    origin: ActionOrigin,
    reply: OnceCell<Reply>,
}

// A plan reply can contain an entire workspace's plan and recent history.
const RETAINED_PLAN_REPLIES: usize = 16;

enum StoredCall {
    Accepted(Arc<AcceptedCall>),
    ExpiredPlan,
}

#[derive(Default)]
struct CallCache {
    by_id: HashMap<Uuid, StoredCall>,
    plan_replies: VecDeque<Uuid>,
}

#[derive(Default)]
pub(super) struct ActionCalls {
    cache: Mutex<CallCache>,
}

impl ActionCalls {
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
        let accepted = {
            let mut cache = self.cache.lock().await;
            match cache.by_id.entry(id) {
                Entry::Occupied(entry) => {
                    let StoredCall::Accepted(cached) = entry.get() else {
                        return Err(ProtoError::InvalidRequest(
                            "This plan action reply expired. Read current plan status before retrying.".into(),
                        ));
                    };
                    if cached.fingerprint != fingerprint || cached.origin != origin {
                        return Err(ProtoError::InvalidRequest(
                            "This request_id is already in use by a different call.".into(),
                        ));
                    }
                    Arc::clone(cached)
                }
                Entry::Vacant(entry) => {
                    let call = Arc::new(AcceptedCall {
                        fingerprint,
                        origin,
                        reply: OnceCell::new(),
                    });
                    entry.insert(StoredCall::Accepted(Arc::clone(&call)));
                    if is_plan {
                        cache.plan_replies.push_back(id);
                        if cache.plan_replies.len() > RETAINED_PLAN_REPLIES
                            && let Some(expired) = cache.plan_replies.pop_front()
                        {
                            // Keep the ID reserved so an old claim cannot execute against new work.
                            cache.by_id.insert(expired, StoredCall::ExpiredPlan);
                        }
                    }
                    call
                }
            }
        };
        accepted.reply.get_or_init(execute).await.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::actions_v2::{ActionValue, EventCursor};
    use daedalus_proto::{ResponsePayload, WorkspaceId};
    use std::sync::atomic::{AtomicUsize, Ordering};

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
            let inner = cache.cache.lock().await;
            assert_eq!(inner.plan_replies.len(), RETAINED_PLAN_REPLIES);
            assert!(matches!(
                inner.by_id[&earliest.request_id.unwrap()],
                StoredCall::ExpiredPlan
            ));
        }
        let replay = cache
            .execute(&earliest, ActionOrigin::Http, || async {
                panic!("an expired plan action must never execute again")
            })
            .await;
        assert!(replay.unwrap_err().to_string().contains("reply expired"));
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
