//! Who an agent short form acts as, and which task it has claimed.

use super::{plan, request_bus};
use crate::client::{ClientError, DaemonClient};
use daedalus_proto::agent_bus::{Participant, Reply, Request, Task};
use daedalus_proto::agent_plan::{Plan, TaskStatus};
use daedalus_proto::{PaneId, WorkspaceId};
use uuid::Uuid;

pub(super) const UNJOINED: &str = "This terminal has not joined the board. Run: dae join NAME";
pub(super) const NOTHING_CLAIMED: &str = "Nothing is claimed. Run: dae next";
pub(super) const OUTSIDE_PANE: &str =
    "This must run inside a Daedalus agent terminal. From elsewhere, use: daedalus-ctl agent";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Claimed {
    Plan {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
    },
    Direct {
        task: Uuid,
    },
}

/// The pane this process runs in, from `DAEDALUS_PANE_ID`.
pub(crate) fn pane_from_env() -> Result<PaneId, ClientError> {
    std::env::var("DAEDALUS_PANE_ID")
        .ok()
        .and_then(|value| value.parse().ok())
        .map(PaneId)
        .ok_or_else(|| OUTSIDE_PANE.into())
}

pub(super) fn participant_on(
    participants: &[Participant],
    pane: PaneId,
) -> Result<String, ClientError> {
    participants
        .iter()
        .find(|member| member.pane == pane)
        .map(|member| member.name.clone())
        .ok_or_else(|| UNJOINED.into())
}

/// The participant joined from this pane.
pub(super) async fn me(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
) -> Result<String, ClientError> {
    let pane = pane_from_env()?;
    match request_bus(client, workspace, Request::List).await? {
        Reply::Members { participants, .. } => participant_on(&participants, pane),
        _ => Err("The daemon did not return the participants.".into()),
    }
}

/// A plan attempt in progress for `name` wins over a claimed direct task.
pub(super) fn claimed_in(tasks: &[Task], active: Option<&Plan>, name: &str) -> Option<Claimed> {
    let attempt = active.and_then(|plan| {
        plan.tasks
            .iter()
            .filter(|task| task.spec.assignee == name && task.status == TaskStatus::Running)
            .find_map(|task| {
                let attempt = task
                    .attempts
                    .iter()
                    .rev()
                    .find(|attempt| attempt.outcome.is_none() && attempt.assignee == name)?;
                Some(Claimed::Plan {
                    plan_id: plan.id,
                    task_id: task.spec.id.clone(),
                    attempt_id: attempt.id,
                })
            })
    });
    attempt.or_else(|| {
        tasks
            .iter()
            .find(|task| task.to == name && task.claimed)
            .map(|task| Claimed::Direct { task: task.id })
    })
}

pub(super) async fn claimed(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    name: &str,
) -> Result<Option<Claimed>, ClientError> {
    let board = plan::board(client, workspace).await?;
    let Reply::Board(bus) = request_bus(client, workspace, Request::Board).await? else {
        return Err("The daemon did not return the board.".into());
    };
    Ok(claimed_in(&bus.tasks, board.active.as_ref(), name))
}
