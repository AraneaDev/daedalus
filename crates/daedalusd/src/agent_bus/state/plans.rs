mod transitions;
mod validation;

use super::{State, invalid};
use crate::agent_bus::PaneAvailability;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::EventKind;
use daedalus_proto::agent_plan::{
    Board, Claim, Command, Plan, PlanStatus, Reply, Task, TaskAccess, TaskStatus, WriteHold,
};
use daedalus_proto::{PaneId, ProtoError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet, VecDeque};
use uuid::Uuid;

const HISTORY_LIMIT: usize = 8;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Plans {
    active: Option<Plan>,
    history: VecDeque<Plan>,
    // Retain IDs after history eviction so an ancient retry cannot create new work.
    known_ids: BTreeSet<Uuid>,
    receipts: VecDeque<Receipt>,
    // Closed plans are immutable. Keep earlier history still referenced by a
    // retained acceptance receipt without copying full result histories into it.
    replay_history: VecDeque<Plan>,
    cancelled_writers: HashSet<PaneId>,
    stopped: HashSet<PaneId>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    key: (Uuid, Option<u64>),
    fingerprint: [u8; 32],
    history: Vec<Uuid>,
    reply: Reply,
}

impl Plans {
    pub(super) fn occupies(&self, name: &str) -> bool {
        self.active.as_ref().is_some_and(|plan| {
            plan.tasks.iter().any(|task| {
                task.status == TaskStatus::Running
                    && task
                        .attempts
                        .last()
                        .is_some_and(|attempt| attempt.assignee == name)
            })
        })
    }

    /// The lead of the open plan, if there is one.
    pub(super) fn lead(&self) -> Option<&str> {
        self.active.as_ref().map(|plan| plan.lead.as_str())
    }

    /// The goal of the open plan, if there is one.
    pub(super) fn goal(&self) -> Option<&str> {
        self.active.as_ref().map(|plan| plan.goal.as_str())
    }

    /// Tasks claimable by their assignee as far as the plan goes: the plan is
    /// running, every prerequisite is done, and nobody has taken the task yet.
    fn ready_tasks(&self) -> BTreeSet<(Uuid, String, String)> {
        self.active
            .iter()
            .filter(|plan| plan.status == PlanStatus::Running)
            .flat_map(|plan| {
                plan.tasks
                    .iter()
                    .filter(|task| {
                        matches!(
                            task.status,
                            TaskStatus::Ready | TaskStatus::WaitingOnPrerequisites
                        ) && dependencies_done(plan, task)
                    })
                    .map(|task| (plan.id, task.spec.id.clone(), task.spec.assignee.clone()))
            })
            .collect()
    }

    #[allow(dead_code, reason = "team joins use this in the next task")]
    /// Puts `name` on the team of the plan that is waiting, awaiting approval or running.
    pub(super) fn add_to_team(&mut self, name: &str) {
        if let Some(plan) = &mut self.active
            && matches!(
                plan.status,
                PlanStatus::WaitingForPlan | PlanStatus::AwaitingApproval | PlanStatus::Running
            )
            && !on_team(plan, name)
        {
            plan.team.push(name.to_owned());
        }
    }

    pub(super) fn uses_participant(&self, name: &str) -> bool {
        self.active.as_ref().is_some_and(|plan| on_team(plan, name))
    }

    fn known_stopped(&self, pane: PaneId, panes: &PaneAvailability) -> bool {
        !panes.online.contains(&pane)
            && (panes.stopped.contains(&pane) || self.stopped.contains(&pane))
    }

    fn tracked_writer_panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.cancelled_writers.iter().copied().chain(
            self.active
                .iter()
                .flat_map(|plan| plan.tasks.iter())
                .filter_map(running_writer),
        )
    }

    fn holds(&self, panes: &PaneAvailability) -> HashSet<PaneId> {
        self.tracked_writer_panes()
            .filter(|&pane| !self.known_stopped(pane, panes))
            .collect()
    }

    fn tracks_writer(&self, pane: PaneId) -> bool {
        self.tracked_writer_panes().any(|tracked| tracked == pane)
    }

    fn close(&mut self) {
        if let Some(plan) = self.active.take() {
            self.history.push_front(plan);
        }
        if self.history.len() > HISTORY_LIMIT
            && let Some(expired) = self.history.pop_back()
        {
            self.receipts.retain(|entry| entry.key.0 != expired.id);
            let referenced: HashSet<_> = self
                .receipts
                .iter()
                .flat_map(|entry| &entry.history)
                .copied()
                .collect();
            self.replay_history
                .retain(|plan| referenced.contains(&plan.id));
            if referenced.contains(&expired.id) {
                self.replay_history.push_back(expired);
            }
        }
    }

    fn replay(&self, receipt: &Receipt) -> Result<Reply, ProtoError> {
        let mut reply = receipt.reply.clone();
        for id in &receipt.history {
            let plan = self
                .history
                .iter()
                .chain(&self.replay_history)
                .find(|plan| plan.id == *id)
                .ok_or_else(|| {
                    ProtoError::Internal("A plan receipt referenced missing history".into())
                })?;
            reply.board.history.push(plan.clone());
        }
        Ok(reply)
    }

    fn prune_stopped(&mut self, panes: &PaneAvailability) {
        self.cancelled_writers.retain(|pane| {
            panes.online.contains(pane)
                || (!panes.stopped.contains(pane) && !self.stopped.contains(pane))
        });
        let active = &self.active;
        self.stopped.extend(
            active
                .iter()
                .flat_map(|plan| &plan.tasks)
                .filter_map(running_writer)
                .filter(|pane| panes.stopped.contains(pane)),
        );
        self.stopped.retain(|pane| {
            active
                .iter()
                .flat_map(|plan| &plan.tasks)
                .any(|task| running_writer(task) == Some(*pane))
        });
    }
}

impl State {
    pub(in crate::agent_bus) fn tracked_writer_panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.plans.tracked_writer_panes()
    }

    pub(in crate::agent_bus) fn plan_read(&self, panes: &PaneAvailability) -> Reply {
        let revision = self.plans.active.as_ref().map(|plan| plan.revision);
        self.plan_reply(revision, None, panes)
    }

    pub(in crate::agent_bus) fn note_plan_pane_stopped(&mut self, pane: PaneId) -> bool {
        if !self.plans.tracks_writer(pane) {
            return false;
        }
        let removed = self.plans.cancelled_writers.remove(&pane);
        let running = self.plans.tracks_writer(pane);
        let recorded = running && self.plans.stopped.insert(pane);
        removed || recorded
    }

    pub(in crate::agent_bus) fn plan_write(
        &mut self,
        command: Command,
        origin: ActionOrigin,
        panes: &PaneAvailability,
    ) -> Result<(Reply, bool), ProtoError> {
        if command.requires_operator()
            && !matches!(
                origin,
                ActionOrigin::DaemonRpc | ActionOrigin::Http | ActionOrigin::HumanAuthenticated
            )
        {
            return Err(ProtoError::Unauthorized(
                "This plan action requires an operator credential".into(),
            ));
        }
        let key = match &command {
            Command::Create { plan_id, .. } => Some((*plan_id, None)),
            Command::Propose {
                plan_id,
                base_revision,
                ..
            } => Some((*plan_id, Some(*base_revision))),
            _ => None,
        };
        let receipt = key
            .map(|key| {
                let bytes = serde_json::to_vec(&command)
                    .map_err(|error| ProtoError::Internal(error.to_string()))?;
                let fingerprint: [u8; 32] = Sha256::digest(bytes).into();
                Ok((key, fingerprint))
            })
            .transpose()?;
        if let Some((key, fingerprint)) = receipt
            && let Some(previous) = self.plans.receipts.iter().find(|entry| entry.key == key)
        {
            return if previous.fingerprint == fingerprint {
                Ok((self.plans.replay(previous)?, false))
            } else {
                Err(invalid(
                    "This plan ID or proposal base revision was already used with a different payload",
                ))
            };
        }
        let ready_before = self.plans.ready_tasks();
        let transitions::Transition {
            revision,
            claim,
            changed,
        } = self.plan_transition(command, origin, panes)?;
        self.record_newly_ready(&ready_before)?;
        if changed {
            self.plans.prune_stopped(panes);
        }
        let reply = self.plan_reply(revision, claim, panes);
        if let Some((key, fingerprint)) = receipt {
            let mut accepted = reply.clone();
            let history = accepted
                .board
                .history
                .drain(..)
                .map(|plan| plan.id)
                .collect();
            self.plans.receipts.push_back(Receipt {
                key,
                fingerprint,
                history,
                reply: accepted,
            });
        }
        Ok((reply, changed))
    }

    /// Tell the assignees of tasks that became claimable since `before`.
    fn record_newly_ready(
        &mut self,
        before: &BTreeSet<(Uuid, String, String)>,
    ) -> Result<(), ProtoError> {
        for (plan, task_id, assignee) in self.plans.ready_tasks().difference(before).cloned() {
            self.record(EventKind::PlanTaskReady {
                plan,
                task_id,
                assignee,
            })?;
        }
        Ok(())
    }

    fn plan_reply(
        &self,
        revision: Option<u64>,
        claim: Option<Claim>,
        panes: &PaneAvailability,
    ) -> Reply {
        let mut holds: Vec<_> = self.plans.holds(panes).into_iter().collect();
        holds.sort_unstable_by_key(|pane| pane.0);
        let mut active = self.plans.active.clone();
        if let Some(plan) = &mut active {
            let statuses = plan
                .tasks
                .iter()
                .map(|task| self.task_status(plan, task, panes, !holds.is_empty()))
                .collect::<Vec<_>>();
            for (task, status) in plan.tasks.iter_mut().zip(statuses) {
                task.status = status;
            }
        }
        Reply {
            revision,
            claim,
            board: Board {
                lead: self.orchestrator.clone(),
                participants: self.participants(panes),
                active,
                history: self.plans.history.iter().cloned().collect(),
                write_holds: holds
                    .into_iter()
                    .map(|pane| WriteHold {
                        pane,
                        can_confirm: !panes.present.contains(&pane),
                    })
                    .collect(),
            },
        }
    }

    fn task_status(
        &self,
        plan: &Plan,
        task: &Task,
        panes: &PaneAvailability,
        writer_occupied: bool,
    ) -> TaskStatus {
        match task.status {
            TaskStatus::Running
                if task
                    .attempts
                    .last()
                    .is_some_and(|attempt| !panes.online.contains(&attempt.pane)) =>
            {
                TaskStatus::Interrupted
            }
            TaskStatus::Ready | TaskStatus::WaitingOnPrerequisites => {
                if plan.status != PlanStatus::Running || !dependencies_done(plan, task) {
                    TaskStatus::WaitingOnPrerequisites
                } else if self
                    .require_online(&task.spec.assignee, &panes.online)
                    .is_err()
                    || self.plans.occupies(&task.spec.assignee)
                    || self.has_standalone_claim(&task.spec.assignee)
                {
                    TaskStatus::WaitingForAssignee
                } else if task.spec.access == TaskAccess::Write && writer_occupied {
                    TaskStatus::WaitingForWriter
                } else {
                    TaskStatus::Ready
                }
            }
            status => status,
        }
    }

    fn has_standalone_claim(&self, assignee: &str) -> bool {
        self.tasks
            .iter()
            .any(|task| task.claimed && task.to == assignee)
    }
}

fn running_writer(task: &Task) -> Option<PaneId> {
    if task.spec.access == TaskAccess::Write && task.status == TaskStatus::Running {
        task.attempts.last().map(|attempt| attempt.pane)
    } else {
        None
    }
}

fn on_team(plan: &Plan, assignee: &str) -> bool {
    plan.lead == assignee || plan.team.iter().any(|name| name == assignee)
}

fn check_team(plan: &Plan, assignee: &str) -> Result<(), ProtoError> {
    if on_team(plan, assignee) {
        Ok(())
    } else {
        Err(invalid("That participant is not on the selected plan team"))
    }
}

fn dependencies_done(plan: &Plan, task: &Task) -> bool {
    task.spec.dependencies.iter().all(|id| {
        plan.tasks
            .iter()
            .any(|candidate| candidate.spec.id == *id && candidate.status == TaskStatus::Done)
    })
}
