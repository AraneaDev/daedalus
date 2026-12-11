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

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_bus::Outcome;
    use daedalus_proto::agent_plan::{Attempt, PlanStatus, Task as PlanTask, TaskAccess, TaskSpec};

    const PLAN: Uuid = Uuid::from_u128(10);
    const OPEN: Uuid = Uuid::from_u128(11);

    fn attempt(assignee: &str, outcome: Option<Outcome>) -> Attempt {
        Attempt {
            id: if outcome.is_none() {
                OPEN
            } else {
                Uuid::from_u128(12)
            },
            assignee: assignee.into(),
            pane: PaneId(Uuid::from_u128(1)),
            outcome,
            result: None,
            started_at_ms: 0,
        }
    }

    fn plan(status: TaskStatus, attempts: Vec<Attempt>) -> Plan {
        Plan {
            id: PLAN,
            goal: "Ship".into(),
            lead: "lead".into(),
            team: vec!["builder".into()],
            revision: 1,
            status: PlanStatus::Running,
            approval: None,
            feedback: None,
            cancellation_reason: None,
            tasks: vec![PlanTask {
                spec: TaskSpec {
                    id: "build".into(),
                    assignee: "builder".into(),
                    goal: "Build it".into(),
                    done_when: "It builds".into(),
                    dependencies: vec![],
                    access: TaskAccess::Write,
                    expected_outputs: vec![],
                },
                status,
                attempts,
                recoveries: vec![],
            }],
            previous_tasks: vec![],
        }
    }

    fn direct(claimed: bool) -> Task {
        Task {
            id: Uuid::from_u128(20),
            from: "lead".into(),
            to: "builder".into(),
            goal: "Direct".into(),
            done_when: "done".into(),
            artifacts: vec![],
            claimed,
            created_at_ms: 0,
            claimed_at_ms: None,
        }
    }

    fn plan_claim() -> Option<Claimed> {
        Some(Claimed::Plan {
            plan_id: PLAN,
            task_id: "build".into(),
            attempt_id: OPEN,
        })
    }

    #[test]
    fn a_running_plan_task_with_the_callers_open_attempt_is_claimed() {
        let plan = plan(
            TaskStatus::Running,
            vec![
                attempt("builder", Some(Outcome::Blocked)),
                attempt("builder", None),
            ],
        );
        assert_eq!(claimed_in(&[], Some(&plan), "builder"), plan_claim());
    }

    #[test]
    fn a_plan_attempt_wins_over_a_claimed_direct_task() {
        let plan = plan(TaskStatus::Running, vec![attempt("builder", None)]);
        assert_eq!(
            claimed_in(&[direct(true)], Some(&plan), "builder"),
            plan_claim()
        );
    }

    #[test]
    fn someone_elses_or_a_closed_attempt_falls_back_to_the_direct_task() {
        let direct_claim = Some(Claimed::Direct {
            task: Uuid::from_u128(20),
        });
        let others = plan(TaskStatus::Running, vec![attempt("reviewer", None)]);
        let closed = plan(
            TaskStatus::Running,
            vec![attempt("builder", Some(Outcome::Completed))],
        );
        let ready = plan(TaskStatus::Ready, vec![attempt("builder", None)]);
        for plan in [&others, &closed, &ready] {
            assert_eq!(
                claimed_in(&[direct(true)], Some(plan), "builder"),
                direct_claim
            );
            assert_eq!(claimed_in(&[], Some(plan), "builder"), None);
        }
        assert_eq!(claimed_in(&[direct(false)], None, "builder"), None);
    }
}
