use super::EditorKind;
use daedalus_proto::agent_bus::Participant;
use daedalus_proto::agent_plan::{self, Plan, PlanStatus, TaskAccess, TaskStatus};
use daedalus_proto::{PaneId, WorkspaceId};
use uuid::Uuid;

pub fn find_plan(board: &agent_plan::Board, id: Uuid) -> Option<&Plan> {
    board
        .active
        .iter()
        .chain(&board.history)
        .find(|plan| plan.id == id)
}

pub fn lead_command(workspace: WorkspaceId) -> String {
    format!("daedalus-ctl agent plan status --workspace {workspace}")
}

pub fn lead_brief(workspace: WorkspaceId, plan: &Plan) -> String {
    format!(
        "{}\nWorkspace: {workspace}\nPlan: {}\n\n{}",
        plan.goal,
        plan.id,
        lead_command(workspace)
    )
}

pub fn online_lead_terminal(board: &agent_plan::Board, plan: &Plan) -> Option<PaneId> {
    board
        .participants
        .iter()
        .find(|member| member.name == plan.lead && member.online)
        .map(|member| member.pane)
}

pub(super) fn plan_status(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::WaitingForPlan => "Waiting for plan",
        PlanStatus::AwaitingApproval => "Awaiting approval",
        PlanStatus::Running => "In progress",
        PlanStatus::Completed => "Completed",
        PlanStatus::Cancelled => "Cancelled",
    }
}

pub(super) fn task_status(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::WaitingOnPrerequisites => "Waiting on prerequisites",
        TaskStatus::WaitingForAssignee => "Waiting for assignee",
        TaskStatus::WaitingForWriter => "Waiting for writer",
        TaskStatus::Ready => "Ready",
        TaskStatus::Running => "In progress",
        TaskStatus::Blocked => "Blocked",
        TaskStatus::Interrupted => "Interrupted",
        TaskStatus::Done => "Done",
        TaskStatus::Cancelled => "Cancelled",
    }
}

pub(super) fn next_goal_action(plan: &Plan) -> Option<String> {
    match plan.status {
        PlanStatus::WaitingForPlan => Some(format!("{} proposes a plan", plan.lead)),
        PlanStatus::AwaitingApproval => {
            Some(format!("Operator reviews revision {}", plan.revision))
        }
        PlanStatus::Completed | PlanStatus::Cancelled => None,
        PlanStatus::Running => {
            let priority = [
                TaskStatus::Blocked,
                TaskStatus::Interrupted,
                TaskStatus::Ready,
                TaskStatus::Running,
                TaskStatus::WaitingForAssignee,
                TaskStatus::WaitingForWriter,
                TaskStatus::WaitingOnPrerequisites,
            ];
            let task = priority
                .iter()
                .find_map(|status| plan.tasks.iter().find(|task| task.status == *status))?;
            let assignee = &task.spec.assignee;
            let next = match task.status {
                TaskStatus::Blocked | TaskStatus::Interrupted => {
                    "Operator reviews task recovery".to_string()
                }
                TaskStatus::Ready => format!("{assignee} can start a task"),
                TaskStatus::Running => format!("{assignee} is working"),
                TaskStatus::WaitingForAssignee => format!("{assignee} needs to reconnect"),
                TaskStatus::WaitingForWriter => "Waiting for a write terminal".to_string(),
                TaskStatus::WaitingOnPrerequisites => "Waiting for prerequisite tasks".to_string(),
                TaskStatus::Done | TaskStatus::Cancelled => return None,
            };
            Some(next)
        }
    }
}

pub(super) fn goal_summary(plan: &Plan) -> String {
    let done = plan
        .tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Done)
        .count();
    format!(
        "{} · {done}/{} done · {}",
        plan_status(plan.status),
        plan.tasks.len(),
        plan.goal
    )
}

pub fn cancelled_writer_holds(
    board: &agent_plan::Board,
) -> impl Iterator<Item = &agent_plan::WriteHold> + Clone {
    board.write_holds.iter().filter(move |hold| {
        !board
            .active
            .iter()
            .flat_map(|plan| &plan.tasks)
            .any(|task| {
                task.spec.access == TaskAccess::Write
                    && matches!(task.status, TaskStatus::Running | TaskStatus::Interrupted)
                    && task
                        .attempts
                        .last()
                        .is_some_and(|attempt| attempt.pane == hold.pane)
            })
    })
}

pub fn recovery_candidates<'a>(
    board: &'a agent_plan::Board,
    plan: &'a Plan,
) -> impl Iterator<Item = &'a Participant> {
    board
        .participants
        .iter()
        .filter(move |member| member.name == plan.lead || plan.team.contains(&member.name))
}

pub fn current_proposal(board: &agent_plan::Board, id: Uuid, revision: u64) -> bool {
    board.active.as_ref().is_some_and(|plan| {
        plan.id == id && plan.revision == revision && plan.status == PlanStatus::AwaitingApproval
    })
}

pub fn editor_matches(kind: &EditorKind, board: &agent_plan::Board) -> bool {
    match kind {
        EditorKind::NewGoal => board.active.is_none(),
        EditorKind::SendPlanBack { plan_id, revision } => {
            current_proposal(board, *plan_id, *revision)
        }
        EditorKind::CancelPlan { plan_id, revision } => board
            .active
            .as_ref()
            .is_some_and(|plan| plan.id == *plan_id && plan.revision == *revision),
        EditorKind::RecoverPlan {
            plan_id,
            task_id,
            attempt_id,
            needs_confirmation,
        } => board
            .active
            .as_ref()
            .filter(|plan| plan.id == *plan_id)
            .and_then(|plan| plan.tasks.iter().find(|task| task.spec.id == *task_id))
            .filter(|task| {
                matches!(
                    task.status,
                    agent_plan::TaskStatus::Blocked | agent_plan::TaskStatus::Interrupted
                )
            })
            .and_then(|task| {
                task.attempts
                    .last()
                    .filter(|attempt| attempt.id == *attempt_id)
                    .map(|attempt| (task, attempt))
            })
            .is_some_and(|(task, attempt)| {
                if task.spec.access != agent_plan::TaskAccess::Write {
                    return true;
                }
                match board
                    .write_holds
                    .iter()
                    .find(|hold| hold.pane == attempt.pane)
                {
                    Some(hold) => hold.can_confirm && *needs_confirmation,
                    None => true,
                }
            }),
        EditorKind::ConfirmPlanStopped(pane) => {
            cancelled_writer_holds(board).any(|hold| hold.pane == *pane && hold.can_confirm)
        }
        _ => false,
    }
}
