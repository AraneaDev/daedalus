use std::collections::HashMap;

use daedalus_proto::WorkspaceId;
use tokio::task::{Id, JoinError};
use tracing::warn;
use uuid::Uuid;

use super::UiEvent;
use crate::ui_commands::WorkspaceScope;

/// The request data a lane needs to answer for a task that panicked before it could.
pub(super) enum LaneFailure {
    AgentBoard {
        workspace_id: WorkspaceId,
        ticket: Uuid,
        scope: WorkspaceScope,
    },
    AgentPlan {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    ActionFeed {
        token: u64,
    },
    Worktrees {
        session: u64,
    },
}

impl LaneFailure {
    /// The lane's normal error reply, so the waiting view stops waiting.
    pub(super) fn event(self) -> Option<UiEvent> {
        Some(match self {
            Self::AgentBoard {
                workspace_id,
                ticket,
                scope,
            } => {
                // A standalone board operation never replies to a retired workspace.
                if !scope.is_current() {
                    return None;
                }
                UiEvent::AgentBoard {
                    workspace_id,
                    ticket,
                    result: Box::new(Err("Agent Board task failed unexpectedly.".into())),
                }
            }
            Self::AgentPlan {
                workspace_id,
                ticket,
            } => UiEvent::AgentPlan {
                workspace_id,
                ticket,
                result: Box::new(Err("Agent plan task failed unexpectedly.".into())),
            },
            Self::ActionFeed { token } => UiEvent::ActionFeedPage {
                token,
                result: Err("Workbench activity task failed unexpectedly.".into()),
            },
            Self::Worktrees { session } => UiEvent::WorktreesDiscovered {
                session,
                result: Err("Worktree discovery task failed unexpectedly.".into()),
            },
        })
    }
}

/// Unwraps a finished lane task started with its failure data in `pending`.
///
/// The entry is removed on every outcome. A panic is logged with the lane name and
/// returns the failure data, whose `event` is the lane's error reply; a cancellation
/// from `abort_all` returns `Err(None)` and stays silent.
pub(super) fn settle<T>(
    lane: &'static str,
    result: Result<(Id, T), JoinError>,
    pending: &mut HashMap<Id, LaneFailure>,
) -> Result<T, Option<LaneFailure>> {
    match result {
        Ok((id, value)) => {
            pending.remove(&id);
            Ok(value)
        }
        Err(error) => {
            let failure = pending.remove(&error.id());
            if !error.is_panic() {
                return Err(None);
            }
            warn!(lane, %error, "bridge lane task panicked");
            Err(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::task::JoinSet;

    #[tokio::test]
    async fn panicked_lane_task_sends_its_lane_error_reply() {
        let mut tasks = JoinSet::<UiEvent>::new();
        let mut pending = HashMap::new();
        let id = tasks.spawn(async { panic!("lane fixture panic") }).id();
        pending.insert(id, LaneFailure::ActionFeed { token: 42 });

        let result = tasks.join_next_with_id().await.unwrap();
        let failure = settle("workbench activity", result, &mut pending);

        assert!(pending.is_empty());
        assert!(matches!(
            failure.map_err(|failure| failure.and_then(LaneFailure::event)),
            Err(Some(UiEvent::ActionFeedPage { token: 42, result: Err(message) }))
                if message.contains("task failed unexpectedly")
        ));
    }

    #[tokio::test]
    async fn cancelled_and_finished_lane_tasks_forget_their_failure_data() {
        let mut tasks = JoinSet::new();
        let mut pending = HashMap::new();
        let id = tasks.spawn(std::future::pending::<u8>()).id();
        pending.insert(id, LaneFailure::Worktrees { session: 3 });
        tasks.abort_all();
        let cancelled = tasks.join_next_with_id().await.unwrap();
        assert!(matches!(
            settle("worktree discovery", cancelled, &mut pending),
            Err(None)
        ));
        assert!(pending.is_empty());

        let id = tasks.spawn(async { 7 }).id();
        pending.insert(id, LaneFailure::Worktrees { session: 4 });
        let finished = tasks.join_next_with_id().await.unwrap();
        assert!(matches!(
            settle("worktree discovery", finished, &mut pending),
            Ok(7)
        ));
        assert!(pending.is_empty());
    }

    #[test]
    fn each_lane_failure_uses_its_lane_error_reply() {
        let workspace_id = WorkspaceId::new();
        let ticket = Uuid::new_v4();
        assert!(matches!(
            LaneFailure::Worktrees { session: 9 }.event(),
            Some(UiEvent::WorktreesDiscovered {
                session: 9,
                result: Err(_)
            })
        ));
        assert!(matches!(
            LaneFailure::AgentPlan { workspace_id, ticket }.event(),
            Some(UiEvent::AgentPlan { workspace_id: id, ticket: t, result })
                if id == workspace_id && t == ticket && result.is_err()
        ));
        let scope = WorkspaceScope::default();
        assert!(matches!(
            LaneFailure::AgentBoard { workspace_id, ticket, scope: scope.clone() }.event(),
            Some(UiEvent::AgentBoard { workspace_id: id, ticket: t, result })
                if id == workspace_id && t == ticket && result.is_err()
        ));
        scope.retire();
        assert!(
            LaneFailure::AgentBoard {
                workspace_id,
                ticket,
                scope
            }
            .event()
            .is_none()
        );
    }
}
