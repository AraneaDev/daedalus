pub use super::model::{Pending, PlanAction, PlanView, Plans};
use super::plan_queries::{
    cancelled_writer_holds, find_plan, goal_summary, next_goal_action, online_lead_terminal,
    plan_status, recovery_candidates, task_status,
};
use super::{
    Action, AgentBoard, Appearance, Cell, Drawer, Editor, EditorKind, GoalView, Rows, SetupStep,
    append_wrapped, button, control, eligible_panes, label, pane_name, setup_step,
};
use crate::state::AppState;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::Outcome;
use daedalus_proto::agent_plan::{
    self, ArtifactKind, Plan, PlanStatus, Task, TaskAccess, TaskStatus,
};
use daedalus_proto::board_copy;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

fn find_task<'a>(plan: &'a Plan, id: &str) -> Option<&'a Task> {
    plan.tasks.iter().find(|task| task.spec.id == id)
}

pub fn created_goal(plans: &Plans, id: Uuid) -> Option<&Plan> {
    plans
        .board
        .as_ref()?
        .active
        .as_ref()
        .filter(|plan| plan.id == id && plans.created_goal == Some(id))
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

pub(super) fn compact_rows(panel: &AgentBoard, width: usize) -> Rows {
    let plans = &panel.plans;
    let active = plans.board.as_ref().and_then(|board| board.active.as_ref());
    let mut rows = Vec::new();
    // The goal line in the header opens the goals; the work column shows what comes next.
    if let Some(plan) = active {
        rows.push(vec![label(goal_summary(plan), Appearance::Section)]);
        if let Some(next) = next_goal_action(plan) {
            append_wrapped(&mut rows, &format!("Next · {next}"), width);
        }
    } else if plans.board.is_none() {
        // A section status wraps to its own height and is announced; a failure in the error
        // colour as an alert.
        rows.push(vec![match &plans.error {
            Some(error) => label(error, Appearance::SectionStatus { failed: true }),
            None => label(
                "Loading workspace plans…",
                Appearance::SectionStatus { failed: false },
            ),
        }]);
    }
    if plans.board.is_some()
        && !plans.write_error
        && let Some(error) = &plans.error
    {
        rows.push(vec![label(
            format!("Goal plans · {error}"),
            Appearance::SectionStatus { failed: true },
        )]);
    }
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

/// Whether the open goal drawer shows what a Needs you item opened, so closing it returns
/// there.
pub fn returns_to_attention(panel: &AgentBoard) -> bool {
    matches!(
        (&panel.attention_return, &panel.plans.view),
        (Some(target), Some(view)) if target.opens_plan_view(view)
    )
}

/// Where the goal drawer's way back goes: from a task to its plan, from a plan to the
/// history, and from the history, or what a Needs you item opened, out of the drawer.
/// Each is a button in the drawer's header.
pub fn back_action(panel: &AgentBoard) -> Action {
    if returns_to_attention(panel) {
        return Action::CloseDrawer;
    }
    match &panel.plans.view {
        Some(PlanView::Overview) => Action::CloseDrawer,
        Some(PlanView::Plan(_)) | None => Action::Plan(PlanAction::Open(PlanView::Overview)),
        Some(PlanView::Task(id, _)) => Action::Plan(PlanAction::Open(PlanView::Plan(*id))),
    }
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
        button(
            board_copy::SEND_BACK,
            Action::Edit(EditorKind::SendPlanBack {
                plan_id: plan.id,
                revision: plan.revision,
            }),
        ),
        control(
            board_copy::approve_revision(plan.revision),
            Action::Plan(PlanAction::Approve {
                plan_id: plan.id,
                revision: plan.revision,
            }),
            Appearance::Approval,
        ),
    ])
}

/// The goal pill's tone, by the plan's state.
fn goal_tone(status: PlanStatus) -> board_copy::Tone {
    match status {
        PlanStatus::WaitingForPlan | PlanStatus::Cancelled => board_copy::Tone::Muted,
        PlanStatus::AwaitingApproval => board_copy::Tone::Waiting,
        PlanStatus::Running => board_copy::Tone::Working,
        PlanStatus::Completed => board_copy::Tone::Accent,
    }
}

/// The goal drawer's header: the goal's pill and title, the switch between its plan and
/// the history, and Close. A board without the standalone bus shows the goals in place of
/// the work, with nothing to close.
fn drawer_header(board: Option<&agent_plan::Board>, view: &PlanView, closable: bool) -> Vec<Cell> {
    let mut cells = Vec::new();
    let plan = match view {
        PlanView::Plan(id) | PlanView::Task(id, _) => board.and_then(|board| find_plan(board, *id)),
        PlanView::Overview => None,
    };
    match view {
        PlanView::Plan(_) => {
            if let Some(plan) = plan {
                cells.push(label(
                    board_copy::goal_pill(plan),
                    Appearance::StatePill(goal_tone(plan.status)),
                ));
                cells.push(label(plan.goal.clone(), Appearance::DrawerTitle));
            } else {
                cells.push(label("Goal details", Appearance::DrawerTitle));
            }
            cells.push(button(
                board_copy::HISTORY,
                Action::Plan(PlanAction::Open(PlanView::Overview)),
            ));
        }
        PlanView::Task(id, task_id) => {
            let title = plan
                .and_then(|plan| find_task(plan, task_id))
                .map_or("Task details", |task| task.spec.goal.as_str());
            cells.push(label(title, Appearance::DrawerTitle));
            cells.push(button(
                board_copy::BACK_TO_PLAN,
                Action::Plan(PlanAction::Open(PlanView::Plan(*id))),
            ));
        }
        PlanView::Overview => {
            cells.push(label("Goals", Appearance::DrawerTitle));
            if let Some(active) = board.and_then(|board| board.active.as_ref())
                && closable
            {
                cells.push(button(
                    board_copy::BACK_TO_PLAN,
                    Action::OpenDrawer(Drawer::Goal(GoalView::Plan(active.id))),
                ));
            }
        }
    }
    if closable {
        cells.push(button(board_copy::CLOSE, Action::CloseDrawer));
    }
    cells
}

pub(super) fn view_rows(
    state: &AppState,
    view: &PlanView,
    width: usize,
    closable: bool,
) -> (Vec<Cell>, Rows) {
    let panel = &state.agent_board;
    let mut list = List::new(width);
    if let Some(error) = &panel.plans.error {
        list.text(error, Appearance::SectionStatus { failed: true });
    }
    let header = drawer_header(panel.plans.board.as_ref(), view, closable);
    let Some(board) = panel.plans.board.as_ref() else {
        list.text(
            "Loading workspace plans…",
            Appearance::SectionStatus { failed: false },
        );
        return (header, list.rows);
    };
    match view {
        PlanView::Overview => overview(&mut list, state, board),
        PlanView::Plan(id) => {
            if let Some(plan) = find_plan(board, *id) {
                plan_rows(&mut list, panel, board, plan);
            } else {
                list.text("This plan is no longer available.", Appearance::Muted);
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
        }
    }
    (header, list.rows)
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

fn plan_rows(list: &mut List, panel: &AgentBoard, board: &agent_plan::Board, plan: &Plan) {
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
    plan_table(list, plan);
    if plan.status != PlanStatus::AwaitingApproval {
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

/// The plan as a table: "#", "Task", "Agent", "Access", "After", each task marked "new"
/// or "changed" against the revision before, with the changes summed up above it. A
/// task's goal opens its attempts and results.
fn plan_table(list: &mut List, plan: &Plan) {
    let current: Vec<_> = plan.tasks.iter().map(|task| task.spec.clone()).collect();
    let (marks, summary) = board_copy::revision_changes(
        &plan.previous_tasks,
        &current,
        plan.revision.saturating_sub(1),
    );
    if let Some(summary) = summary {
        list.text(&summary, Appearance::Explanation);
    }
    list.rows.push(
        board_copy::GOAL_TABLE
            .iter()
            .map(|heading| label(*heading, Appearance::TableHeading))
            .collect(),
    );
    for (index, task) in plan.tasks.iter().enumerate() {
        let spec = &task.spec;
        let after: Vec<String> = spec
            .dependencies
            .iter()
            .filter_map(|id| plan.tasks.iter().position(|other| other.spec.id == *id))
            .map(|position| (position + 1).to_string())
            .collect();
        let mut row = vec![
            label((index + 1).to_string(), Appearance::TableCell),
            control(
                spec.goal.clone(),
                Action::Plan(PlanAction::Open(PlanView::Task(plan.id, spec.id.clone()))),
                Appearance::TableCell,
            ),
            label(spec.assignee.clone(), Appearance::TableCell),
            label(access_label(spec.access), Appearance::TableCell),
            label(after.join(", "), Appearance::TableCell),
        ];
        let mark = marks.get(index).copied().unwrap_or(board_copy::Mark::None);
        if mark != board_copy::Mark::None {
            row.push(label(mark.label(), Appearance::Pill));
        }
        list.rows.push(row);
        if plan.status != PlanStatus::AwaitingApproval {
            list.text(task_status(task.status), Appearance::Muted);
        }
    }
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

pub(super) fn plan_editor_rows(
    state: &AppState,
    editor: &Editor,
    width: usize,
) -> (Vec<Cell>, Rows) {
    let panel = &state.agent_board;
    let mut list = List::new(width);
    if editor.kind == EditorKind::NewGoal {
        list.text(
            "The lead will submit a plan for you to review before tasks can start.",
            Appearance::Muted,
        );
    }
    if panel.plans.busy() {
        list.text(
            "Saving plan changes…",
            Appearance::SectionStatus { failed: false },
        );
        return list.finish(editor.kind.title(), Some(Action::CancelEdit));
    }
    let board = panel.plans.board.as_ref();
    let error = editor.error.as_ref().or(panel.plans.error.as_ref());
    // New goal says what stopped it right above Create goal, which sits under its fields.
    let error_at_submit = editor.kind == EditorKind::NewGoal;
    if let Some(error) = error.filter(|_| !error_at_submit) {
        list.text(error, Appearance::SectionStatus { failed: true });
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
        EditorKind::NewGoal => submit = new_goal_rows(&mut list, state, board, editor),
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
            submit = recover_plan_rows(
                &mut list,
                board,
                editor,
                *plan_id,
                task_id,
                *needs_confirmation,
            );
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
    if let Some(error) = error.filter(|_| error_at_submit) {
        list.text(error, Appearance::SectionStatus { failed: true });
    }
    if let Some(label) = submit {
        list.control(label, Action::Submit, Appearance::Primary);
    }
    list.finish(editor.kind.title(), Some(Action::CancelEdit))
}

fn new_goal_rows(
    list: &mut List,
    state: &AppState,
    board: Option<&agent_plan::Board>,
    editor: &Editor,
) -> Option<&'static str> {
    let panel = &state.agent_board;
    let mut submit = None;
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
    submit
}

fn recover_plan_rows(
    list: &mut List,
    board: Option<&agent_plan::Board>,
    editor: &Editor,
    plan_id: Uuid,
    task_id: &str,
    needs_confirmation: bool,
) -> Option<&'static str> {
    let mut submit = None;
    if let Some((board, plan, task)) = board.and_then(|board| {
        let plan = find_plan(board, plan_id)?;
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
        if needs_confirmation {
            confirmation(list, editor);
        }
        if !needs_confirmation || editor.plan_confirmed {
            submit = selected;
        }
    }
    submit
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
            // Closing the goals view returns to the task list, so say where Back goes.
            let label = if action == Action::Plan(PlanAction::Close) {
                "Back to tasks"
            } else {
                "Back"
            };
            header.push(button(label, action));
        }
        (header, self.rows)
    }
}
