use super::{
    Action, AgentBoard, Appearance, Cell, Editor, EditorKind, Rows, SetupStep, append_wrapped,
    button, control, eligible_panes, label, pane_name, setup_step,
};
use crate::state::AppState;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Outcome, Participant};
use daedalus_proto::agent_plan::{
    self, ArtifactKind, Plan, PlanStatus, Task, TaskAccess, TaskStatus,
};
use daedalus_proto::{PaneId, WorkspaceId};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlanView {
    Overview,
    Plan(Uuid),
    Task(Uuid, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    Open(PlanView),
    Close,
    NewGoal,
    RegisterTerminal(Uuid, PaneId),
    GoalLeadPicker(Uuid),
    SelectLead(Uuid, String),
    ToggleTeammate(Uuid, String),
    SelectAssignee(Uuid, Option<String>),
    ConfirmStopped(Uuid),
    Approve { plan_id: Uuid, revision: u64 },
    CopyLeadCommand,
    OpenLeadTerminal(Uuid),
    CopyLeadBrief(Uuid),
}

#[derive(Debug, Default)]
pub struct Plans {
    pub board: Option<agent_plan::Board>,
    pub view: Option<PlanView>,
    pub created_goal: Option<Uuid>,
    pub feedback_draft: Option<(Uuid, String)>,
    pub pending: Option<Pending>,
    pub checking: bool,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub write_error: bool,
}

#[derive(Debug)]
pub struct Pending {
    pub ticket: Uuid,
    pub editor_session: Option<Uuid>,
    pub write: bool,
}

impl Plans {
    pub fn disconnected(&mut self) {
        self.board = None;
        self.pending = None;
        self.checking = false;
        self.refresh_at = None;
        self.error = Some("Reconnect to review workspace plans.".into());
        self.write_error = false;
    }

    pub fn busy(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.write)
    }
}

pub fn find_plan(board: &agent_plan::Board, id: Uuid) -> Option<&Plan> {
    board
        .active
        .iter()
        .chain(&board.history)
        .find(|plan| plan.id == id)
}

fn find_task<'a>(plan: &'a Plan, id: &str) -> Option<&'a Task> {
    plan.tasks.iter().find(|task| task.spec.id == id)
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

pub fn created_goal(plans: &Plans, id: Uuid) -> Option<&Plan> {
    plans
        .board
        .as_ref()?
        .active
        .as_ref()
        .filter(|plan| plan.id == id && plans.created_goal == Some(id))
}

pub fn online_lead_terminal(board: &agent_plan::Board, plan: &Plan) -> Option<PaneId> {
    board
        .participants
        .iter()
        .find(|member| member.name == plan.lead && member.online)
        .map(|member| member.pane)
}

fn plan_status(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::WaitingForPlan => "Waiting for plan",
        PlanStatus::AwaitingApproval => "Awaiting approval",
        PlanStatus::Running => "In progress",
        PlanStatus::Completed => "Completed",
        PlanStatus::Cancelled => "Cancelled",
    }
}

fn task_status(status: TaskStatus) -> &'static str {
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

fn action_origin(origin: &ActionOrigin) -> &'static str {
    match origin {
        ActionOrigin::DaemonRpc => "Workspace operator",
        ActionOrigin::DesktopDeclared => "Desktop",
        ActionOrigin::CliDeclared => "CLI",
        ActionOrigin::Http => "Browser",
        ActionOrigin::HumanAuthenticated => "Authenticated operator",
        ActionOrigin::AutomationAuthenticated => "Automation",
        ActionOrigin::DaemonBackground => "Daemon",
        ActionOrigin::LocalHook => "Local hook",
    }
}

fn access_label(access: TaskAccess) -> &'static str {
    match access {
        TaskAccess::Read => "Read-only",
        TaskAccess::Write => "Write",
    }
}

fn next_goal_action(plan: &Plan) -> Option<String> {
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

fn goal_summary(plan: &Plan) -> String {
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

pub(super) fn compact_rows(panel: &AgentBoard, width: usize) -> Rows {
    let plans = &panel.plans;
    let active = plans.board.as_ref().and_then(|board| board.active.as_ref());
    let mut rows = Vec::new();
    if let Some(plan) = active {
        rows.push(vec![label(goal_summary(plan), Appearance::Section)]);
        if let Some(next) = next_goal_action(plan) {
            append_wrapped(&mut rows, &format!("Next · {next}"), width);
        }
    } else if plans.board.is_none() {
        let status = plans.error.as_deref().unwrap_or("Loading workspace plans…");
        append_wrapped(&mut rows, status, width);
    }
    if plans.board.is_some()
        && !plans.write_error
        && let Some(error) = &plans.error
    {
        append_wrapped(&mut rows, &format!("Goal plans · {error}"), width);
    }
    rows.push(vec![button(
        "Goals",
        Action::Plan(PlanAction::Open(PlanView::Overview)),
    )]);
    rows
}

pub fn can_create(state: &AppState) -> bool {
    let panel = &state.agent_board;
    panel.plans_supported
        && panel.plans.board.as_ref().is_some_and(|board| {
            board.active.is_none()
                && (board.participants.iter().any(|member| member.online)
                    || panel.snapshot.as_ref().is_some_and(|snapshot| {
                        eligible_panes(state, snapshot, None).next().is_some()
                    }))
        })
}

pub fn back_action(panel: &AgentBoard) -> Action {
    if let (Some(target), Some(view)) = (&panel.attention_return, &panel.plans.view)
        && target.opens_plan_view(view)
    {
        return Action::AttentionBack;
    }
    Action::Plan(match &panel.plans.view {
        Some(PlanView::Overview) => PlanAction::Close,
        Some(PlanView::Plan(_)) | None => PlanAction::Open(PlanView::Overview),
        Some(PlanView::Task(id, _)) => PlanAction::Open(PlanView::Plan(*id)),
    })
}

pub(super) fn reviewed_plan(panel: &AgentBoard) -> Option<&Plan> {
    let (PlanView::Plan(id) | PlanView::Task(id, _)) = panel.plans.view.as_ref()? else {
        return None;
    };
    panel
        .plans
        .board
        .as_ref()?
        .active
        .as_ref()
        .filter(|plan| plan.id == *id && plan.status == PlanStatus::AwaitingApproval)
}

pub(super) fn revision_decisions(panel: &AgentBoard) -> Option<Vec<Cell>> {
    let plan = reviewed_plan(panel).filter(|_| !panel.plans.busy())?;
    Some(vec![
        control(
            format!("Approve revision {}", plan.revision),
            Action::Plan(PlanAction::Approve {
                plan_id: plan.id,
                revision: plan.revision,
            }),
            Appearance::Approval,
        ),
        button(
            "Send back",
            Action::Edit(EditorKind::SendPlanBack {
                plan_id: plan.id,
                revision: plan.revision,
            }),
        ),
    ])
}

pub(super) fn view_rows(
    state: &AppState,
    view: &PlanView,
    width: usize,
    back_visible: bool,
) -> (Vec<Cell>, Rows) {
    let panel = &state.agent_board;
    let mut list = List::new(width);
    let back = back_visible.then(|| back_action(panel));
    if let Some(error) = &panel.plans.error {
        list.text(error, Appearance::Muted);
    }
    let Some(board) = panel.plans.board.as_ref() else {
        list.text("Loading workspace plans…", Appearance::Muted);
        return list.finish("Goals", back);
    };
    let title = match view {
        PlanView::Overview => {
            overview(&mut list, state, board);
            "Goals"
        }
        PlanView::Plan(id) => {
            if let Some(plan) = find_plan(board, *id) {
                plan_rows(&mut list, panel, board, plan);
            } else {
                list.text("This plan is no longer available.", Appearance::Muted);
            }
            if reviewed_plan(panel).is_some() {
                "Revision review"
            } else {
                "Goal details"
            }
        }
        PlanView::Task(id, task_id) => {
            if let Some((plan, task)) = find_plan(board, *id)
                .and_then(|plan| find_task(plan, task_id).map(|task| (plan, task)))
            {
                task_rows(&mut list, panel, board, plan, task);
            } else {
                list.text("This task is no longer available.", Appearance::Muted);
            }
            "Task details"
        }
    };
    list.finish(title, back)
}

fn overview(list: &mut List, state: &AppState, board: &agent_plan::Board) {
    let panel = &state.agent_board;
    if let Some(plan) = &board.active {
        list.text(&goal_summary(plan), Appearance::Section);
        if let Some(next) = next_goal_action(plan) {
            list.text(&format!("Next · {next}"), Appearance::Muted);
        }
        let label = if plan.status == PlanStatus::AwaitingApproval {
            format!("Review revision {}", plan.revision)
        } else {
            "Open goal".into()
        };
        list.action(
            &label,
            PlanAction::Open(PlanView::Plan(plan.id)),
            Appearance::Primary,
        );
    }
    let holds = cancelled_writer_holds(board);
    if board.active.is_none() && board.history.is_empty() && holds.clone().next().is_none() {
        list.text("No goals yet.", Appearance::Muted);
    }
    if board.active.is_none() {
        if can_create(state) {
            list.action("New goal", PlanAction::NewGoal, Appearance::Primary);
        } else if panel.plans.error.is_none() {
            let step = panel
                .snapshot
                .as_ref()
                .map_or(SetupStep::OpenAgent, |snapshot| {
                    setup_step(state, snapshot, true)
                });
            list.text(step.detail(), Appearance::Explanation);
            list.control(step.label(), Action::SetupNext, Appearance::Button);
        }
    }
    if holds.clone().next().is_some() {
        list.text("Write task recovery", Appearance::Section);
        for hold in holds {
            list.text(&format!("Pane · {}", hold.pane), Appearance::Muted);
            if hold.can_confirm && !panel.plans.busy() {
                list.control(
                    "Review stopped pane",
                    Action::Edit(EditorKind::ConfirmPlanStopped(hold.pane)),
                    Appearance::Button,
                );
            } else if !hold.can_confirm {
                list.text(
                    "Stop the writer from its pane controls to resume scheduling writes.",
                    Appearance::Muted,
                );
                list.control(
                    "Open writer pane",
                    Action::Focus(hold.pane),
                    Appearance::Button,
                );
            }
        }
    }
    if !board.history.is_empty() {
        list.text("Recent goals", Appearance::Section);
        for plan in &board.history {
            list.action(
                &format!("{} · {}", plan_status(plan.status), plan.goal),
                PlanAction::Open(PlanView::Plan(plan.id)),
                Appearance::Button,
            );
        }
    }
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

fn plan_rows(list: &mut List, panel: &AgentBoard, board: &agent_plan::Board, plan: &Plan) {
    list.text(&plan.goal, Appearance::Section);
    list.text(
        &format!("{} · Revision {}", plan_status(plan.status), plan.revision),
        Appearance::Muted,
    );
    if let Some(approval) = &plan.approval {
        list.text(
            &format!(
                "Revision {} approved by {}",
                approval.revision,
                action_origin(&approval.origin)
            ),
            Appearance::Muted,
        );
    }
    if let Some(note) = &plan.feedback {
        list.text(&format!("Revision feedback · {note}"), Appearance::Muted);
    }
    if let Some(reason) = &plan.cancellation_reason {
        list.text(
            &format!("Cancellation reason · {reason}"),
            Appearance::Muted,
        );
    }
    if created_goal(&panel.plans, plan.id).is_some() {
        if online_lead_terminal(board, plan).is_some() {
            list.action(
                "Open lead terminal",
                PlanAction::OpenLeadTerminal(plan.id),
                Appearance::Primary,
            );
        }
        list.action(
            "Copy lead brief",
            PlanAction::CopyLeadBrief(plan.id),
            Appearance::Button,
        );
    } else if plan.status == PlanStatus::WaitingForPlan {
        list.text(
            "The lead can read the goal and its team with this command.",
            Appearance::Muted,
        );
        list.text("daedalus-ctl agent plan status", Appearance::Section);
        list.action(
            "Copy lead command",
            PlanAction::CopyLeadCommand,
            Appearance::Button,
        );
    }
    if plan.status == PlanStatus::AwaitingApproval {
        list.text("Proposed tasks", Appearance::Section);
        for task in &plan.tasks {
            let spec = &task.spec;
            list.text(&spec.goal, Appearance::Section);
            let name = &spec.assignee;
            let availability = if board
                .participants
                .iter()
                .any(|member| member.name == *name && member.online)
            {
                "Online"
            } else {
                "Offline"
            };
            list.text(
                &format!("{} · {name} · {availability}", access_label(spec.access)),
                Appearance::Muted,
            );
            let dependencies: Vec<_> = spec
                .dependencies
                .iter()
                .map(|id| find_task(plan, id).map_or(id.as_str(), |task| task.spec.goal.as_str()))
                .collect();
            let dependency_summary = if dependencies.is_empty() {
                "No prerequisites".into()
            } else {
                format!("Depends on {}", dependencies.join(", "))
            };
            list.text(&dependency_summary, Appearance::Muted);
            list.action(
                &format!("Task details · {}", spec.goal),
                PlanAction::Open(PlanView::Task(plan.id, spec.id.clone())),
                Appearance::Button,
            );
        }
    } else {
        list.text("Team", Appearance::Section);
        for (name, role) in std::iter::once((plan.lead.as_str(), "Lead"))
            .chain(plan.team.iter().map(|name| (name.as_str(), "Teammate")))
        {
            let member = board
                .participants
                .iter()
                .find(|member| member.name == name && member.online);
            if let Some(member) = member {
                list.control(
                    &format!("{role} · {name} · Open pane"),
                    Action::Focus(member.pane),
                    Appearance::Button,
                );
            } else {
                list.text(&format!("{role} · {name} · Offline"), Appearance::Muted);
            }
        }
        for status in [
            TaskStatus::Blocked,
            TaskStatus::Interrupted,
            TaskStatus::Running,
            TaskStatus::Ready,
            TaskStatus::WaitingOnPrerequisites,
            TaskStatus::WaitingForAssignee,
            TaskStatus::WaitingForWriter,
            TaskStatus::Done,
            TaskStatus::Cancelled,
        ] {
            let tasks: Vec<_> = plan
                .tasks
                .iter()
                .filter(|task| task.status == status)
                .collect();
            if !tasks.is_empty() {
                list.text(
                    &format!("{} · {}", task_status(status), tasks.len()),
                    Appearance::Section,
                );
                for task in tasks {
                    task_link(list, plan, task);
                }
            }
        }
    }
    if board
        .active
        .as_ref()
        .is_some_and(|active| active.id == plan.id)
        && !panel.plans.busy()
    {
        list.control(
            "Cancel goal",
            Action::Edit(EditorKind::CancelPlan {
                plan_id: plan.id,
                revision: plan.revision,
            }),
            Appearance::Button,
        );
    }
}

fn task_link(list: &mut List, plan: &Plan, task: &Task) {
    list.action(
        &format!(
            "{} · {} · {}",
            access_label(task.spec.access),
            task.spec.assignee,
            task.spec.goal
        ),
        PlanAction::Open(PlanView::Task(plan.id, task.spec.id.clone())),
        Appearance::Button,
    );
}

fn task_rows(
    list: &mut List,
    panel: &AgentBoard,
    board: &agent_plan::Board,
    plan: &Plan,
    task: &Task,
) {
    let spec = &task.spec;
    list.text(&spec.goal, Appearance::Section);
    let status = if plan.status == PlanStatus::AwaitingApproval {
        "Proposed"
    } else {
        task_status(task.status)
    };
    list.text(
        &format!("{status} · {} · {}", spec.id, access_label(spec.access)),
        Appearance::Muted,
    );
    if let Some(member) = board
        .participants
        .iter()
        .find(|member| member.name == spec.assignee && member.online)
    {
        list.control(
            &format!("{} · Open pane", spec.assignee),
            Action::Focus(member.pane),
            Appearance::Button,
        );
    } else {
        list.text(&format!("{} · Offline", spec.assignee), Appearance::Muted);
    }
    list.text("Completion criteria", Appearance::Section);
    list.text(&spec.done_when, Appearance::Muted);
    list.text("Prerequisites", Appearance::Section);
    if spec.dependencies.is_empty() {
        list.text("None", Appearance::Muted);
    }
    for id in &spec.dependencies {
        if let Some(prerequisite) = find_task(plan, id) {
            list.action(
                &format!("{} · {}", id, prerequisite.spec.goal),
                PlanAction::Open(PlanView::Task(plan.id, id.clone())),
                Appearance::Button,
            );
            if let Some(result) = prerequisite
                .attempts
                .last()
                .and_then(|attempt| attempt.result.as_ref())
            {
                result_rows(list, result);
            }
        }
    }
    if !spec.expected_outputs.is_empty() {
        list.text("Expected outputs", Appearance::Section);
        for output in &spec.expected_outputs {
            list.text(output, Appearance::Muted);
        }
    }
    if let Some(attempt) = task.attempts.last()
        && board
            .active
            .as_ref()
            .is_some_and(|active| active.id == plan.id)
        && matches!(task.status, TaskStatus::Blocked | TaskStatus::Interrupted)
        && !panel.plans.busy()
    {
        let hold = board
            .write_holds
            .iter()
            .find(|hold| hold.pane == attempt.pane);
        if spec.access == TaskAccess::Write && hold.is_some_and(|hold| !hold.can_confirm) {
            list.text(
                "Stop the writer from its pane controls before recovery.",
                Appearance::Muted,
            );
        } else {
            list.control(
                "Retry or reassign",
                Action::Edit(EditorKind::RecoverPlan {
                    plan_id: plan.id,
                    task_id: task.spec.id.clone(),
                    attempt_id: attempt.id,
                    needs_confirmation: spec.access == TaskAccess::Write && hold.is_some(),
                }),
                Appearance::Primary,
            );
        }
    }
    if !task.attempts.is_empty() {
        list.text("Attempt history", Appearance::Section);
        for (index, attempt) in task.attempts.iter().enumerate().rev() {
            let status = match attempt.outcome {
                Some(Outcome::Completed) => "Done",
                Some(Outcome::Blocked) => "Blocked",
                None if index + 1 < task.attempts.len() => "Superseded",
                None if task
                    .recoveries
                    .iter()
                    .any(|recovery| recovery.attempt_id == attempt.id) =>
                {
                    "Superseded"
                }
                None => task_status(task.status),
            };
            list.text(
                &format!("{} · {} · {status}", index + 1, attempt.assignee),
                Appearance::Section,
            );
            list.text(&format!("Attempt · {}", attempt.id), Appearance::Muted);
            list.text(&format!("Pane · {}", attempt.pane), Appearance::Muted);
            if let Some(result) = &attempt.result {
                result_rows(list, result);
            }
        }
    }
    for recovery in task.recoveries.iter().rev() {
        list.text(
            &format!(
                "Recovery · {} · {}",
                recovery.assignee,
                action_origin(&recovery.origin)
            ),
            Appearance::Muted,
        );
    }
}

fn result_rows(list: &mut List, result: &agent_plan::TaskResult) {
    list.text(&result.summary, Appearance::Muted);
    for artifact in &result.artifacts {
        let kind = match artifact.kind {
            ArtifactKind::GitCommit => "Git commit",
            ArtifactKind::WorkspacePath => "Workspace path",
            ArtifactKind::TestSummary => "Tests",
        };
        list.text(&format!("{kind} · {}", artifact.value), Appearance::Muted);
    }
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

pub(super) fn editor_rows(state: &AppState, editor: &Editor, width: usize) -> (Vec<Cell>, Rows) {
    let panel = &state.agent_board;
    let mut list = List::new(width);
    if editor.kind == EditorKind::NewGoal {
        list.text(
            "The lead will submit a plan for you to review before tasks can start.",
            Appearance::Muted,
        );
    }
    if panel.plans.busy() {
        list.text("Saving plan changes…", Appearance::Muted);
        return list.finish(editor.kind.title(), Some(Action::CancelEdit));
    }
    let board = panel.plans.board.as_ref();
    if let Some(error) = editor.error.as_ref().or(panel.plans.error.as_ref()) {
        list.text(error, Appearance::Muted);
    }
    for field in editor.fields() {
        let value = editor.value(*field);
        let label = if value.is_empty() {
            field.label().into()
        } else {
            format!("{} · {value}", field.label())
        };
        list.control(
            &label,
            Action::Field(*field, editor.session),
            Appearance::Input,
        );
    }
    let mut submit = None;
    match &editor.kind {
        EditorKind::NewGoal => {
            if let Some(snapshot) = &panel.snapshot {
                let terminals: Vec<_> = eligible_panes(state, snapshot, None).collect();
                for &pane in &terminals {
                    let caption = if terminals.len() == 1 {
                        "Add existing terminal".to_owned()
                    } else {
                        format!("Add existing terminal · {}", pane_name(state, pane))
                    };
                    list.action(
                        &caption,
                        PlanAction::RegisterTerminal(editor.session, pane),
                        Appearance::Button,
                    );
                }
            }
            if let Some(board) = board {
                if board.active.is_some() {
                    list.text(
                        "Another goal is active. Close it before creating this goal.",
                        Appearance::Muted,
                    );
                }
                let online = || board.participants.iter().filter(|member| member.online);
                let lead_online = online().any(|member| member.name == editor.plan_lead);
                let lead = if editor.plan_lead.is_empty() {
                    "Select an online lead".into()
                } else if lead_online {
                    editor.plan_lead.clone()
                } else {
                    format!("{} · offline", editor.plan_lead)
                };
                if online().next().is_some() {
                    list.action(
                        &format!("Lead · {lead}"),
                        PlanAction::GoalLeadPicker(editor.session),
                        Appearance::Input,
                    );
                    if editor.plan_lead_open {
                        for member in online() {
                            list.action(
                                &format!("Lead · {}", member.name),
                                PlanAction::SelectLead(editor.session, member.name.clone()),
                                if member.name == editor.plan_lead {
                                    Appearance::Selected
                                } else {
                                    Appearance::Button
                                },
                            );
                        }
                    }
                } else {
                    list.text(&format!("Lead · {lead}"), Appearance::DisabledPicker);
                }
                list.text("Teammates", Appearance::Section);
                for member in board
                    .participants
                    .iter()
                    .filter(|member| member.online && member.name != editor.plan_lead)
                {
                    let appearance = Appearance::Checkbox {
                        checked: editor.plan_team.contains(&member.name),
                    };
                    list.action(
                        &format!("Teammate · {}", member.name),
                        PlanAction::ToggleTeammate(editor.session, member.name.clone()),
                        appearance,
                    );
                }
                let mut selected_offline = false;
                for name in &editor.plan_team {
                    if !board
                        .participants
                        .iter()
                        .any(|member| member.online && member.name == *name)
                    {
                        selected_offline = true;
                        list.action(
                            &format!("Teammate · {name} · offline"),
                            PlanAction::ToggleTeammate(editor.session, name.clone()),
                            Appearance::Checkbox { checked: true },
                        );
                    }
                }
                if !lead_online {
                    list.text("Select an online lead.", Appearance::Muted);
                }
                if board.active.is_none() && lead_online && !selected_offline {
                    submit = Some("Create goal");
                }
            }
        }
        EditorKind::SendPlanBack { revision, .. } => {
            list.text(
                &format!("Send revision {revision} back to the lead."),
                Appearance::Muted,
            );
            submit = Some("Send back");
        }
        EditorKind::CancelPlan { .. } => {
            list.text("Cancelling stops scheduling and invalidates active claims. Use pane controls to stop any running terminal processes.", Appearance::Muted);
            submit = Some("Cancel goal");
        }
        EditorKind::RecoverPlan {
            plan_id,
            task_id,
            needs_confirmation,
            ..
        } => {
            if let Some((board, plan, task)) = board.and_then(|board| {
                let plan = find_plan(board, *plan_id)?;
                let task = find_task(plan, task_id)?;
                Some((board, plan, task))
            }) {
                list.text("Assignment", Appearance::Section);
                let mut selected = None;
                for member in recovery_candidates(board, plan) {
                    let retry = member.name == task.spec.assignee;
                    let assignee = (!retry).then(|| member.name.clone());
                    let choice = if retry { "Retry with" } else { "Reassign to" };
                    let status = if member.online { "" } else { " · Offline" };
                    let appearance = if editor.plan_assignee == assignee {
                        selected = Some(if retry { "Retry task" } else { "Reassign task" });
                        Appearance::Selected
                    } else {
                        Appearance::Button
                    };
                    list.action(
                        &format!("{choice} {}{status}", member.name),
                        PlanAction::SelectAssignee(editor.session, assignee),
                        appearance,
                    );
                }
                if *needs_confirmation {
                    confirmation(&mut list, editor);
                }
                if !needs_confirmation || editor.plan_confirmed {
                    submit = selected;
                }
            }
        }
        EditorKind::ConfirmPlanStopped(pane) => {
            list.text(&format!("Pane · {pane}"), Appearance::Muted);
            confirmation(&mut list, editor);
            if editor.plan_confirmed {
                submit = Some("Resume write scheduling");
            }
        }
        _ => unreachable!("standalone editor in plan layout"),
    }
    if let Some(label) = submit {
        list.control(label, Action::Submit, Appearance::Primary);
    }
    list.finish(editor.kind.title(), Some(Action::CancelEdit))
}

fn confirmation(list: &mut List, editor: &Editor) {
    list.text("The daemon could not confirm that the previous writer stopped. Confirm its process has stopped before another writer starts.", Appearance::Muted);
    list.action(
        "I verified that the previous writer stopped",
        PlanAction::ConfirmStopped(editor.session),
        if editor.plan_confirmed {
            Appearance::Selected
        } else {
            Appearance::Button
        },
    );
}

struct List {
    width: usize,
    rows: Rows,
}

impl List {
    fn new(width: usize) -> Self {
        Self {
            width,
            rows: Vec::new(),
        }
    }

    fn control(&mut self, label: &str, action: Action, appearance: Appearance) {
        self.rows.push(vec![control(label, action, appearance)]);
    }

    fn action(&mut self, label: &str, action: PlanAction, appearance: Appearance) {
        self.control(label, Action::Plan(action), appearance);
    }

    fn text(&mut self, text: &str, appearance: Appearance) {
        let capacity = self.width;
        for paragraph in text.lines() {
            let mut line = String::new();
            let mut columns = 0;
            for word in paragraph.split_whitespace() {
                if columns > 0 && columns + 1 + word.width() > capacity {
                    self.rows
                        .push(vec![label(std::mem::take(&mut line), appearance)]);
                    columns = 0;
                }
                if columns > 0 {
                    line.push(' ');
                    columns += 1;
                }
                for grapheme in word.graphemes(true) {
                    if columns > 0 && columns + grapheme.width() > capacity {
                        self.rows
                            .push(vec![label(std::mem::take(&mut line), appearance)]);
                        columns = 0;
                    }
                    line.push_str(grapheme);
                    columns += grapheme.width();
                }
            }
            if !line.is_empty() {
                self.rows.push(vec![label(line, appearance)]);
            }
        }
    }

    fn finish(self, title: &str, back: Option<Action>) -> (Vec<Cell>, Rows) {
        let appearance = if back == Some(Action::CancelEdit) {
            Appearance::EditorTitle
        } else {
            Appearance::Title
        };
        let mut header = vec![label(title, appearance)];
        if let Some(action) = back {
            header.push(button("Back", action));
        }
        (header, self.rows)
    }
}
