//! Deduplication for accepted v2 mutations.

use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::{ActionCall, ActionReply};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, hash_map::Entry};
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

#[derive(Default)]
pub(super) struct ActionCalls {
    accepted: Mutex<HashMap<Uuid, Arc<AcceptedCall>>>,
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
        let accepted = {
            let mut calls = self.accepted.lock().await;
            match calls.entry(id) {
                Entry::Occupied(entry) => {
                    let cached = entry.get();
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
                    entry.insert(Arc::clone(&call));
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
    use daedalus_proto::actions_v2::{ActionRequest, ActionValue, EventCursor};
    use daedalus_proto::{ResponsePayload, WorkspaceId};
    use std::sync::atomic::{AtomicUsize, Ordering};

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
