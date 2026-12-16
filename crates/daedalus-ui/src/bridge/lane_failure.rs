use std::collections::HashMap;

use daedalus_proto::{PaneId, WorkspaceId};
use tokio::task::{Id, JoinError};
use tracing::warn;
use uuid::Uuid;

use super::{UiEvent, WorkbenchOperation};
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
    AgentTeam {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    PreviewCloseGroup {
        ticket: Uuid,
    },
    CloseWorkspaceTeam {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    ActionFeed {
        token: u64,
    },
    AgentTerminalTail {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    WorktreePreview {
        ticket: u64,
    },
    Worktrees {
        session: u64,
    },
    SetupInspection {
        session: u64,
    },
    Diagnostics {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    Activity {
        token: u64,
    },
    Files {
        ticket: Uuid,
    },
    WorkspaceActivity {
        workspace_id: WorkspaceId,
        ticket: Uuid,
    },
    FailureTrace {
        pane_id: PaneId,
        ticket: Uuid,
    },
    /// A manual widget operation. A poll has no failure data: its failure stays silent.
    Widget {
        workspace_id: WorkspaceId,
        operation: WorkbenchOperation,
    },
    Image {
        pane_id: PaneId,
        token: Uuid,
    },
    Hydration {
        pane_id: PaneId,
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
            Self::AgentTeam {
                workspace_id,
                ticket,
            } => UiEvent::AgentTeam {
                workspace_id,
                ticket,
                result: Box::new(Err(daedalus_proto::agent_team::TEAM_ACTION_FAILED.into())),
            },
            Self::PreviewCloseGroup { ticket } => UiEvent::CloseGroupPreview {
                ticket,
                result: Err("Could not check linked workspaces.".into()),
            },
            Self::CloseWorkspaceTeam {
                workspace_id,
                ticket,
            } => UiEvent::CloseWorkspaceTeam {
                workspace_id,
                ticket,
                team_running: false,
                worktrees: Box::new(Err(daedalus_proto::agent_team::TEAM_ACTION_FAILED.into())),
            },
            Self::ActionFeed { token } => UiEvent::ActionFeedPage {
                token,
                result: Err("Workbench activity task failed unexpectedly.".into()),
            },
            Self::AgentTerminalTail {
                workspace_id,
                ticket,
            } => UiEvent::AgentTerminalTail {
                workspace_id,
                ticket,
                result: Err(daedalus_proto::board_copy::TERMINAL_READ_FAILED.into()),
            },
            Self::WorktreePreview { ticket } => UiEvent::WorktreePreview {
                ticket,
                result: Err("Worktree preview failed. Edit the branch to retry.".into()),
            },
            Self::Worktrees { session } => UiEvent::WorktreesDiscovered {
                session,
                result: Err("Worktree discovery task failed unexpectedly.".into()),
            },
            Self::SetupInspection { session } => UiEvent::SetupInspected {
                session,
                result: Err("Setup inspection task failed unexpectedly.".into()),
            },
            Self::Diagnostics {
                workspace_id,
                ticket,
            } => UiEvent::Diagnostics {
                workspace_id,
                ticket,
                result: Box::new(Err("Diagnostics task failed unexpectedly.".into())),
            },
            Self::Activity { token } => UiEvent::ActivityReadFailed(token),
            Self::Files { ticket } => UiEvent::FilesRead {
                ticket,
                result: Err("File inspection failed.".into()),
            },
            Self::WorkspaceActivity {
                workspace_id,
                ticket,
            } => UiEvent::WorkspaceActivityRead {
                workspace_id,
                ticket,
                result: Err("Workspace activity task failed unexpectedly.".into()),
            },
            Self::FailureTrace { pane_id, ticket } => UiEvent::RunnerFailureTrace {
                pane_id,
                ticket,
                result: Box::new(Err(
                    "Runner failure details task failed unexpectedly.".into()
                )),
            },
            Self::Widget {
                workspace_id,
                operation,
            } => UiEvent::Workbench {
                workspace_id,
                operation,
                response: Box::new(Err("Widget task failed unexpectedly.".into())),
            },
            Self::Image { pane_id, token } => UiEvent::ImagePreview {
                pane_id,
                token,
                result: Err("Image preview task failed unexpectedly.".into()),
            },
            // The same reply as a failed read, so the pane retries when it becomes visible.
            Self::Hydration { pane_id } => UiEvent::DeferredSnapshot {
                pane_id,
                snapshot: None,
                retry_on_visible: true,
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
            settle_one(lane, Err(error), failure)
        }
    }
}

/// [`settle`] for a lane that keeps one task's failure data beside its handle.
pub(super) fn settle_one<T>(
    lane: &'static str,
    result: Result<T, JoinError>,
    failure: Option<LaneFailure>,
) -> Result<T, Option<LaneFailure>> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if error.is_panic() => {
            warn!(lane, %error, "bridge lane task panicked");
            Err(failure)
        }
        Err(_) => Err(None),
    }
}

/// The event to emit for a settled lane task: its own on success, the lane's error
/// reply after a panic, and nothing after a cancellation.
pub(super) fn reply(settled: Result<UiEvent, Option<LaneFailure>>) -> Option<UiEvent> {
    settled
        .map(Some)
        .unwrap_or_else(|failure| failure.and_then(LaneFailure::event))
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

    #[tokio::test]
    async fn panicked_image_and_hydration_reads_send_their_error_reply() {
        let mut tasks = JoinSet::<UiEvent>::new();
        let mut pending = HashMap::new();
        let (pane_id, token) = (PaneId::new(), Uuid::new_v4());
        let id = tasks.spawn(async { panic!("image fixture panic") }).id();
        pending.insert(id, LaneFailure::Image { pane_id, token });
        let result = tasks.join_next_with_id().await.unwrap();
        assert!(matches!(
            reply(settle("image preview", result, &mut pending)),
            Some(UiEvent::ImagePreview { pane_id: p, token: t, result: Err(message) })
                if p == pane_id && t == token && message.contains("task failed unexpectedly")
        ));

        let id = tasks
            .spawn(async { panic!("hydration fixture panic") })
            .id();
        pending.insert(id, LaneFailure::Hydration { pane_id });
        let result = tasks.join_next_with_id().await.unwrap();
        assert!(matches!(
            reply(settle("deferred hydration", result, &mut pending)),
            Some(UiEvent::DeferredSnapshot { pane_id: p, snapshot: None, retry_on_visible: true })
                if p == pane_id
        ));
        assert!(pending.is_empty());
    }

    #[tokio::test]
    async fn settle_one_answers_a_panicked_handle_but_not_a_cancelled_one() {
        let panicked = tokio::spawn(async { panic!("inspection fixture panic") }).await;
        assert!(matches!(
            reply(settle_one(
                "setup inspection",
                panicked.map(|()| UiEvent::Connected),
                Some(LaneFailure::SetupInspection { session: 5 }),
            )),
            Some(UiEvent::SetupInspected {
                session: 5,
                result: Err(_)
            })
        ));
        let task = tokio::spawn(std::future::pending::<UiEvent>());
        task.abort();
        assert!(
            reply(settle_one(
                "setup inspection",
                task.await,
                Some(LaneFailure::SetupInspection { session: 6 }),
            ))
            .is_none()
        );
    }

    #[test]
    fn inspection_and_widget_failures_use_their_lane_error_reply() {
        let workspace_id = WorkspaceId::new();
        let ticket = Uuid::new_v4();
        let pane_id = PaneId::new();
        assert!(matches!(
            LaneFailure::Diagnostics { workspace_id, ticket }.event(),
            Some(UiEvent::Diagnostics { workspace_id: id, ticket: t, result })
                if id == workspace_id && t == ticket && result.is_err()
        ));
        assert!(matches!(
            LaneFailure::Activity { token: 8 }.event(),
            Some(UiEvent::ActivityReadFailed(8))
        ));
        assert!(matches!(
            LaneFailure::WorkspaceActivity { workspace_id, ticket }.event(),
            Some(UiEvent::WorkspaceActivityRead { workspace_id: id, ticket: t, result: Err(_) })
                if id == workspace_id && t == ticket
        ));
        assert!(matches!(
            LaneFailure::FailureTrace { pane_id, ticket }.event(),
            Some(UiEvent::RunnerFailureTrace { pane_id: p, ticket: t, result })
                if p == pane_id && t == ticket && result.is_err()
        ));
        assert!(matches!(
            LaneFailure::Widget { workspace_id, operation: WorkbenchOperation::Read }.event(),
            Some(UiEvent::Workbench { workspace_id: id, operation: WorkbenchOperation::Read, response })
                if id == workspace_id && response.is_err()
        ));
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
