use super::{Action, AgentBoard, Appearance, BoardLayout, Editor, EditorKind, Item, button};
use crate::layout::Rect;
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Outcome, Participant};
use daedalus_proto::agent_plan::{
    self, ArtifactKind, Plan, PlanStatus, Task, TaskAccess, TaskStatus,
};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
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
    SelectLead(Uuid, String),
    ToggleTeammate(Uuid, String),
    SelectAssignee(Uuid, Option<String>),
    ConfirmStopped(Uuid),
    Approve { plan_id: Uuid, revision: u64 },
    CopyLeadCommand,
}

#[derive(Debug, Default)]
pub struct Plans {
    pub board: Option<agent_plan::Board>,
    pub view: Option<PlanView>,
    pub pending: Option<Pending>,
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

pub(super) fn compact(panel: &AgentBoard, bounds: Rect, s: f32, items: &mut Vec<Item>) {
    let plans = &panel.plans;
    let summary = plans
        .board
        .as_ref()
        .and_then(|board| board.active.as_ref())
        .map(|plan| {
            let done = plan
                .tasks
                .iter()
                .filter(|task| task.status == TaskStatus::Done)
                .count();
            if plan.tasks.is_empty() {
                format!("{} · {}", plan_status(plan.status), plan.goal)
            } else {
                format!(
                    "{} · {done}/{} done · {}",
                    plan_status(plan.status),
                    plan.tasks.len(),
                    plan.goal
                )
            }
        });
    let rect = |y, h| Rect::new(bounds.x, bounds.y + y * s, bounds.width, h * s);
    items.push(Item {
        rect: rect(0., 23.),
        label: summary.unwrap_or_else(|| {
            if plans.board.is_some() {
                "Workspace plans".into()
            } else {
                plans
                    .error
                    .clone()
                    .unwrap_or_else(|| "Loading workspace plans…".into())
            }
        }),
        appearance: Appearance::Section,
        action: None,
    });
    let width = ((bounds.width - 6. * s) / 2.).max(0.);
    items.push(button(
        Rect::new(bounds.x, bounds.y + 26. * s, width, 28. * s),
        "Plans",
        Action::Plan(PlanAction::Open(PlanView::Overview)),
        Appearance::Button,
    ));
    if can_create(plans) {
        items.push(button(
            Rect::new(
                bounds.x + width + 6. * s,
                bounds.y + 26. * s,
                width,
                28. * s,
            ),
            "New goal",
            Action::Plan(PlanAction::NewGoal),
            Appearance::Primary,
        ));
    }
}

pub fn can_create(plans: &Plans) -> bool {
    plans.board.as_ref().is_some_and(|board| {
        board.active.is_none() && board.participants.iter().any(|member| member.online)
    })
}

pub(super) fn layout(panel: &AgentBoard, view: &PlanView, bounds: Rect, scale: f32) -> BoardLayout {
    let mut list = List::new(bounds, scale);
    let back = match view {
        PlanView::Overview => PlanAction::Close,
        PlanView::Plan(_) => PlanAction::Open(PlanView::Overview),
        PlanView::Task(plan, _) => PlanAction::Open(PlanView::Plan(*plan)),
    };
    let back = ("Back", Action::Plan(back));
    if let Some(error) = &panel.plans.error {
        list.text(error, Appearance::Muted);
    }
    let Some(board) = panel.plans.board.as_ref() else {
        list.text("Loading workspace plans…", Appearance::Muted);
        return list.finish("Workspace plans", back, panel.first, None);
    };
    let title = match view {
        PlanView::Overview => {
            overview(&mut list, panel, board);
            "Workspace plans"
        }
        PlanView::Plan(id) => {
            if let Some(plan) = find_plan(board, *id) {
                plan_rows(&mut list, panel, board, plan);
            } else {
                list.text("This plan is no longer available.", Appearance::Muted);
            }
            "Goal details"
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
    list.finish(title, back, panel.first, None)
}

fn overview(list: &mut List, panel: &AgentBoard, board: &agent_plan::Board) {
    if let Some(plan) = &board.active {
        list.text(
            &format!("{} · {}", plan_status(plan.status), plan.goal),
            Appearance::Section,
        );
        list.text(&format!("Lead · {}", plan.lead), Appearance::Muted);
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
    } else if can_create(&panel.plans) {
        list.action("New goal", PlanAction::NewGoal, Appearance::Primary);
    } else {
        list.text(
            "Register an open agent pane in Agents to start a goal.",
            Appearance::Muted,
        );
    }
    let holds = cancelled_writer_holds(board);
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
    if plan.status == PlanStatus::WaitingForPlan {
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
    if plan.status == PlanStatus::AwaitingApproval {
        list.text("Proposed tasks", Appearance::Section);
        for task in &plan.tasks {
            task_link(list, plan, task);
        }
        if !panel.plans.busy() {
            list.action(
                &format!("Approve revision {}", plan.revision),
                PlanAction::Approve {
                    plan_id: plan.id,
                    revision: plan.revision,
                },
                Appearance::Primary,
            );
            list.control(
                "Send back with note",
                Action::Edit(EditorKind::SendPlanBack {
                    plan_id: plan.id,
                    revision: plan.revision,
                }),
                Appearance::Button,
            );
        }
    } else {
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

pub(super) fn editor_layout(
    panel: &AgentBoard,
    editor: &Editor,
    bounds: Rect,
    scale: f32,
) -> BoardLayout {
    let mut list = List::new(bounds, scale);
    if panel.plans.busy() {
        list.text("Saving plan changes…", Appearance::Muted);
        return list.finish(
            editor.kind.title(),
            ("Back", Action::CancelEdit),
            0,
            Some(editor.session),
        );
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
            if let Some(board) = board {
                list.text("Lead", Appearance::Section);
                for member in board.participants.iter().filter(|member| member.online) {
                    let appearance = if editor.plan_lead == member.name {
                        Appearance::Selected
                    } else {
                        Appearance::Button
                    };
                    list.action(
                        &format!("Lead · {}", member.name),
                        PlanAction::SelectLead(editor.session, member.name.clone()),
                        appearance,
                    );
                }
                list.text("Teammates", Appearance::Section);
                for member in board
                    .participants
                    .iter()
                    .filter(|member| member.online && member.name != editor.plan_lead)
                {
                    let appearance = if editor.plan_team.contains(&member.name) {
                        Appearance::Selected
                    } else {
                        Appearance::Button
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
                            &format!("Remove offline teammate {name}"),
                            PlanAction::ToggleTeammate(editor.session, name.clone()),
                            Appearance::Selected,
                        );
                    }
                }
                let lead_online = board
                    .participants
                    .iter()
                    .any(|member| member.online && member.name == editor.plan_lead);
                if !lead_online {
                    list.text("Select an online lead.", Appearance::Muted);
                }
                if lead_online && !selected_offline {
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
    list.finish(
        editor.kind.title(),
        ("Back", Action::CancelEdit),
        panel.first,
        Some(editor.session),
    )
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
    bounds: Rect,
    scale: f32,
    rows: Vec<(String, Appearance, Option<Action>)>,
}

impl List {
    fn new(bounds: Rect, scale: f32) -> Self {
        Self {
            bounds,
            scale,
            rows: Vec::new(),
        }
    }

    fn control(&mut self, label: &str, action: Action, appearance: Appearance) {
        self.rows.push((label.to_owned(), appearance, Some(action)));
    }

    fn action(&mut self, label: &str, action: PlanAction, appearance: Appearance) {
        self.control(label, Action::Plan(action), appearance);
    }

    fn text(&mut self, text: &str, appearance: Appearance) {
        let capacity = ((self.bounds.width / self.scale - 50.) / 9.).max(1.) as usize;
        for paragraph in text.lines() {
            let mut line = String::new();
            let mut columns = 0;
            for word in paragraph.split_whitespace() {
                if columns > 0 && columns + 1 + word.width() > capacity {
                    self.rows
                        .push((std::mem::take(&mut line), appearance, None));
                    columns = 0;
                }
                if columns > 0 {
                    line.push(' ');
                    columns += 1;
                }
                for grapheme in word.graphemes(true) {
                    if columns > 0 && columns + grapheme.width() > capacity {
                        self.rows
                            .push((std::mem::take(&mut line), appearance, None));
                        columns = 0;
                    }
                    line.push_str(grapheme);
                    columns += grapheme.width();
                }
            }
            if !line.is_empty() {
                self.rows.push((line, appearance, None));
            }
        }
    }

    fn finish(
        self,
        title: &str,
        back: (&str, Action),
        first: usize,
        editor_session: Option<Uuid>,
    ) -> BoardLayout {
        let Self {
            bounds,
            scale: s,
            rows,
        } = self;
        let x = bounds.x + 14. * s;
        let w = (bounds.width - 28. * s).max(0.);
        let row = |y, h| Rect::new(x, bounds.y + y * s, w, h * s);
        let title_w = (w - 80. * s).max(0.);
        let mut items = vec![
            Item {
                rect: Rect::new(x, bounds.y + 10. * s, title_w, 30. * s),
                label: title.into(),
                appearance: Appearance::Title,
                action: None,
            },
            button(
                Rect::new(
                    x + title_w + 6. * s,
                    bounds.y + 10. * s,
                    (w - title_w - 6. * s).max(0.),
                    30. * s,
                ),
                back.0,
                back.1,
                Appearance::Button,
            ),
        ];
        let visible = ((bounds.height / s - 45.) / 30.).floor().max(0.) as usize;
        let paginate = rows.len() > visible;
        let visible = if paginate {
            visible.saturating_sub(1)
        } else {
            visible
        };
        let max_first = rows.len().saturating_sub(visible);
        let first = first.min(max_first);
        for (index, (label, appearance, action)) in
            rows.into_iter().skip(first).take(visible).enumerate()
        {
            items.push(Item {
                rect: row(45. + 30. * index as f32, 28.),
                label,
                appearance,
                action,
            });
        }
        if paginate && visible > 0 {
            let y = 45. + 30. * visible as f32;
            let width = ((w - 6. * s) / 2.).max(0.);
            if first > 0 {
                items.push(button(
                    Rect::new(x, row(y, 28.).y, width, 28. * s),
                    "Previous",
                    Action::Page(-(visible as isize)),
                    Appearance::Button,
                ));
            }
            if first < max_first {
                items.push(button(
                    Rect::new(x + width + 6. * s, row(y, 28.).y, width, 28. * s),
                    "Next",
                    Action::Page(visible as isize),
                    Appearance::Button,
                ));
            }
        }
        BoardLayout {
            bounds,
            editor_session,
            items,
            max_first,
        }
    }
}
