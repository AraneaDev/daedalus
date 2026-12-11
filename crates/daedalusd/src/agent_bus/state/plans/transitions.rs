use super::super::{State, invalid, now_ms, require_text};
use super::check_team;
use super::validation::{validate_graph, validate_result};
use crate::agent_bus::PaneAvailability;
use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{EventKind, Outcome};
use daedalus_proto::agent_plan::{
    Approval, Attempt, Claim, Command, Handoff, Plan, PlanStatus, Recovery, Task, TaskAccess,
    TaskResult, TaskSpec, TaskStatus,
};
use std::collections::HashSet;
use uuid::Uuid;

const ATTEMPT_LIMIT: usize = 8;
const PROPOSAL_LIMIT: u64 = 12;

/// What a plan command did: the revision and claim to reply with, and whether it
/// changed state (which decides whether stopped writers are pruned).
pub(super) struct Transition {
    pub(super) revision: Option<u64>,
    pub(super) claim: Option<Claim>,
    pub(super) changed: bool,
}

impl Transition {
    fn applied(revision: u64) -> Self {
        Self {
            revision: Some(revision),
            claim: None,
            changed: true,
        }
    }

    fn unchanged(revision: Option<u64>, claim: Option<Claim>) -> Self {
        Self {
            revision,
            claim,
            changed: false,
        }
    }
}

impl State {
    fn active_plan(&self, id: Uuid) -> Result<&Plan, ProtoError> {
        self.plans
            .active
            .as_ref()
            .filter(|plan| plan.id == id)
            .ok_or_else(|| invalid("This workspace has no active plan with that ID"))
    }

    fn active_plan_mut(&mut self, id: Uuid) -> Result<&mut Plan, ProtoError> {
        self.plans
            .active
            .as_mut()
            .filter(|plan| plan.id == id)
            .ok_or_else(|| invalid("This workspace has no active plan with that ID"))
    }

    pub(super) fn plan_transition(
        &mut self,
        command: Command,
        origin: ActionOrigin,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        match command {
            Command::Create {
                plan_id,
                goal,
                lead,
                team,
            } => self.create(plan_id, goal, lead, team, panes),
            Command::Propose {
                plan_id,
                base_revision,
                lead,
                tasks,
            } => self.propose(plan_id, base_revision, lead, tasks, panes),
            Command::Approve { plan_id, revision } => {
                let plan = self.active_plan_mut(plan_id)?;
                require_revision(plan, revision)?;
                if plan.status != PlanStatus::AwaitingApproval {
                    return Err(invalid("This plan has no proposal awaiting approval"));
                }
                plan.status = PlanStatus::Running;
                plan.approval = Some(Approval { revision, origin });
                Ok(Transition::applied(revision))
            }
            Command::SendBack {
                plan_id,
                revision,
                note,
            } => {
                require_text("Review note", &note, 2048)?;
                let plan = self.active_plan_mut(plan_id)?;
                require_revision(plan, revision)?;
                if plan.status != PlanStatus::AwaitingApproval {
                    return Err(invalid("This plan has no proposal awaiting approval"));
                }
                plan.status = PlanStatus::WaitingForPlan;
                plan.feedback = Some(note);
                let lead = plan.lead.clone();
                self.record(EventKind::PlanSentBack {
                    plan: plan_id,
                    lead,
                })?;
                Ok(Transition::applied(revision))
            }
            Command::Claim { plan_id, assignee } => self.plan_claim(plan_id, &assignee, panes),
            Command::Report {
                plan_id,
                task_id,
                attempt_id,
                assignee,
                outcome,
                result,
            } => self.report_attempt(
                plan_id, task_id, attempt_id, assignee, outcome, result, panes,
            ),
            Command::Recover {
                plan_id,
                task_id,
                attempt_id,
                assignee,
                confirm_stopped,
            } => self.recover_task(
                plan_id,
                task_id,
                attempt_id,
                assignee,
                confirm_stopped,
                origin,
                panes,
            ),
            Command::Cancel {
                plan_id,
                revision,
                reason,
            } => self.cancel_plan(plan_id, revision, reason, panes),
            Command::ConfirmStopped { pane } => {
                if panes.present.contains(&pane) || !self.plans.cancelled_writers.remove(&pane) {
                    return Err(invalid(
                        "There is no cancelled, offline writer with that pane ID",
                    ));
                }
                Ok(Transition {
                    revision: self.plans.active.as_ref().map(|plan| plan.revision),
                    claim: None,
                    changed: true,
                })
            }
        }
    }

    fn create(
        &mut self,
        plan_id: Uuid,
        goal: String,
        lead: String,
        team: Vec<String>,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        if plan_id.is_nil() || self.plans.known_ids.contains(&plan_id) {
            return Err(invalid("Choose a new, non-nil plan ID"));
        }
        if self.plans.active.is_some() {
            return Err(invalid(
                "Close the active plan before creating another goal",
            ));
        }
        require_text("Goal", &goal, 4096)?;
        self.require_online(&lead, &panes.online)?;
        let mut unique = HashSet::from([lead.as_str()]);
        for member in &team {
            self.require_online(member, &panes.online)?;
            if !unique.insert(member) {
                return Err(invalid("Choose each team member only once"));
            }
        }
        self.plans.known_ids.insert(plan_id);
        self.plans.active = Some(Plan {
            id: plan_id,
            goal,
            lead,
            team,
            revision: 0,
            status: PlanStatus::WaitingForPlan,
            approval: None,
            feedback: None,
            cancellation_reason: None,
            tasks: Vec::new(),
            previous_tasks: Vec::new(),
        });
        Ok(Transition::applied(0))
    }

    fn propose(
        &mut self,
        plan_id: Uuid,
        base_revision: u64,
        lead: String,
        tasks: Vec<TaskSpec>,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        let plan = self.active_plan(plan_id)?;
        require_revision(plan, base_revision)?;
        if !matches!(
            plan.status,
            PlanStatus::WaitingForPlan | PlanStatus::AwaitingApproval
        ) {
            return Err(invalid(
                "An approved graph cannot be changed. Close this run to propose a successor",
            ));
        }
        if plan.lead != lead {
            return Err(invalid(
                "Only the lead selected for this goal can propose its tasks",
            ));
        }
        self.require_online(&lead, &panes.online)?;
        validate_graph(plan, &tasks)?;
        let plan = self.active_plan_mut(plan_id)?;
        if plan.revision >= PROPOSAL_LIMIT {
            return Err(invalid(
                "This goal has reached its proposal limit. Close it to propose a successor",
            ));
        }
        plan.revision += 1;
        plan.status = PlanStatus::AwaitingApproval;
        plan.previous_tasks = plan.tasks.iter().map(|task| task.spec.clone()).collect();
        plan.tasks = tasks
            .into_iter()
            .map(|spec| Task {
                spec,
                status: TaskStatus::WaitingOnPrerequisites,
                attempts: Vec::new(),
                recoveries: Vec::new(),
            })
            .collect();
        Ok(Transition::applied(plan.revision))
    }

    #[allow(clippy::too_many_arguments)]
    fn report_attempt(
        &mut self,
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        assignee: String,
        outcome: Outcome,
        result: TaskResult,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        validate_result(&result)?;
        let pane = self.participant(&assignee)?;
        self.require_online(&assignee, &panes.online)?;
        let existing = self
            .plans
            .active
            .iter()
            .chain(&self.plans.history)
            .find(|plan| plan.id == plan_id)
            .ok_or_else(|| invalid("This workspace has no plan with that ID"))?;
        let revision = existing.revision;
        let task = find_task(existing, &task_id)?;
        let attempt = task
            .attempts
            .last()
            .filter(|attempt| {
                attempt.assignee == assignee && attempt.pane == pane && attempt.id == attempt_id
            })
            .ok_or_else(|| {
                invalid("This attempt is no longer active for the participant's pane")
            })?;
        if matches!(existing.status, PlanStatus::Running | PlanStatus::Completed)
            && matches!(task.status, TaskStatus::Blocked | TaskStatus::Done)
            && attempt.outcome == Some(outcome)
            && attempt.result.as_ref() == Some(&result)
        {
            return Ok(Transition::unchanged(Some(revision), None));
        }
        if existing.status != PlanStatus::Running || task.status != TaskStatus::Running {
            return Err(invalid("This attempt is no longer active"));
        }
        let plan = self.active_plan_mut(plan_id)?;
        let task = find_task_mut(plan, &task_id)?;
        let attempt = task
            .attempts
            .last_mut()
            .ok_or_else(|| invalid("This task has no active attempt"))?;
        attempt.outcome = Some(outcome);
        attempt.result = Some(result);
        task.status = match outcome {
            Outcome::Completed => TaskStatus::Done,
            Outcome::Blocked => TaskStatus::Blocked,
        };
        let lead = plan.lead.clone();
        let finished = plan
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Done);
        if finished {
            plan.status = PlanStatus::Completed;
            self.plans.close();
        }
        self.record(EventKind::PlanTaskReported {
            plan: plan_id,
            task_id,
            assignee,
            lead,
            outcome,
        })?;
        Ok(Transition::applied(revision))
    }

    #[allow(clippy::too_many_arguments)]
    fn recover_task(
        &mut self,
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        assignee: Option<String>,
        confirm_stopped: bool,
        origin: ActionOrigin,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        let plan = self.active_plan(plan_id)?;
        if plan.status != PlanStatus::Running {
            return Err(invalid("Only tasks in an approved run can be recovered"));
        }
        let task = find_task(plan, &task_id)?;
        let old = task
            .attempts
            .last()
            .filter(|attempt| attempt.id == attempt_id)
            .ok_or_else(|| invalid("This attempt has been superseded"))?;
        let interrupted = task.status == TaskStatus::Running && !panes.online.contains(&old.pane);
        if task.status != TaskStatus::Blocked && !interrupted {
            return Err(invalid(
                "Only blocked or interrupted tasks can be recovered",
            ));
        }
        if task.attempts.len() >= ATTEMPT_LIMIT {
            return Err(invalid(
                "This task has reached its retry limit. Close the run to approve a successor",
            ));
        }
        if task.spec.access == TaskAccess::Write
            && interrupted
            && !self.plans.known_stopped(old.pane, panes)
        {
            if panes.present.contains(&old.pane) {
                return Err(invalid(
                    "Close the previous writer’s pane before recovering this task",
                ));
            }
            if !confirm_stopped {
                return Err(invalid(
                    "Confirm that the previous writer has stopped before recovering this task",
                ));
            }
        }
        let assignee = assignee.unwrap_or_else(|| task.spec.assignee.clone());
        check_team(plan, &assignee)?;
        self.participant(&assignee)?;
        let plan = self.active_plan_mut(plan_id)?;
        let task = find_task_mut(plan, &task_id)?;
        task.recoveries.push(Recovery {
            attempt_id,
            assignee: assignee.clone(),
            origin,
        });
        task.spec.assignee = assignee;
        task.status = TaskStatus::Ready;
        Ok(Transition::applied(plan.revision))
    }

    fn cancel_plan(
        &mut self,
        plan_id: Uuid,
        revision: u64,
        reason: String,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        require_text("Cancellation reason", &reason, 2048)?;
        let holds = self.plans.holds(panes);
        let plan = self.active_plan_mut(plan_id)?;
        require_revision(plan, revision)?;
        plan.status = PlanStatus::Cancelled;
        plan.cancellation_reason = Some(reason);
        for task in &mut plan.tasks {
            if task.status != TaskStatus::Done {
                task.status = TaskStatus::Cancelled;
            }
        }
        self.plans.cancelled_writers.extend(holds);
        self.plans.close();
        Ok(Transition::applied(revision))
    }

    fn plan_claim(
        &mut self,
        plan_id: Uuid,
        assignee: &str,
        panes: &PaneAvailability,
    ) -> Result<Transition, ProtoError> {
        let pane = self.participant(assignee)?;
        self.require_online(assignee, &panes.online)?;
        let plan = self
            .plans
            .active
            .iter()
            .chain(&self.plans.history)
            .find(|plan| plan.id == plan_id)
            .ok_or_else(|| invalid("This workspace has no plan with that ID"))?;
        check_team(plan, assignee)?;
        let revision = Some(plan.revision);
        if plan.status != PlanStatus::Running {
            return Ok(Transition::unchanged(revision, None));
        }
        if let Some(task) = plan
            .tasks
            .iter()
            .find(|task| task.status == TaskStatus::Running && task.spec.assignee == assignee)
        {
            let claim = task
                .attempts
                .last()
                .filter(|attempt| attempt.pane == pane)
                .map(|attempt| make_claim(plan, task, attempt));
            return Ok(Transition::unchanged(revision, claim));
        }
        let writer_occupied = !self.plans.holds(panes).is_empty();
        let index = plan.tasks.iter().position(|task| {
            task.spec.assignee == assignee
                && self.task_status(plan, task, panes, writer_occupied) == TaskStatus::Ready
        });
        let Some(index) = index else {
            return Ok(Transition::unchanged(revision, None));
        };
        let plan = self.active_plan_mut(plan_id)?;
        let attempt = Attempt {
            id: Uuid::new_v4(),
            assignee: assignee.into(),
            pane,
            outcome: None,
            result: None,
            started_at_ms: now_ms(),
        };
        let claim = make_claim(plan, &plan.tasks[index], &attempt);
        let task = &mut plan.tasks[index];
        task.status = TaskStatus::Running;
        task.attempts.push(attempt);
        Ok(Transition {
            revision,
            claim: Some(claim),
            changed: true,
        })
    }
}

fn require_revision(plan: &Plan, expected: u64) -> Result<(), ProtoError> {
    if plan.revision == expected {
        Ok(())
    } else {
        Err(invalid(format!(
            "Plan revision changed to {}. Refresh the proposal before continuing",
            plan.revision
        )))
    }
}

fn find_task<'a>(plan: &'a Plan, id: &str) -> Result<&'a Task, ProtoError> {
    plan.tasks
        .iter()
        .find(|task| task.spec.id == id)
        .ok_or_else(|| invalid("This plan has no task with that ID"))
}

fn find_task_mut<'a>(plan: &'a mut Plan, id: &str) -> Result<&'a mut Task, ProtoError> {
    plan.tasks
        .iter_mut()
        .find(|task| task.spec.id == id)
        .ok_or_else(|| invalid("This plan has no task with that ID"))
}

fn make_claim(plan: &Plan, task: &Task, attempt: &Attempt) -> Claim {
    let prerequisites = task
        .spec
        .dependencies
        .iter()
        .filter_map(|id| {
            let dependency = find_task(plan, id).ok()?;
            let result = dependency.attempts.last()?.result.clone()?;
            Some(Handoff {
                task_id: id.clone(),
                result,
            })
        })
        .collect();
    Claim {
        plan_id: plan.id,
        task: task.spec.clone(),
        attempt_id: attempt.id,
        pane: attempt.pane,
        prerequisites,
    }
}
