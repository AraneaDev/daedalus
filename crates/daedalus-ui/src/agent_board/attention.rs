use super::{
    Action, AgentBoard, Appearance, EditorKind, PlanAction, PlanView, Rows, Tab, control,
    is_visible, label, plan_queries,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::Board;
use daedalus_proto::agent_plan::{PlanStatus, TaskAccess, TaskStatus};
use daedalus_proto::{PaneId, WorkspaceId};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionTarget {
    workspace: WorkspaceId,
    kind: Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Task(Uuid),
    Revision(Uuid, u64),
    Recovery(Uuid, String, Uuid),
    Reconnect(String),
    Writer(PaneId),
}

struct Item {
    target: AttentionTarget,
    title: String,
    reason: String,
    label: &'static str,
    action: Action,
}

fn unavailable_reason(state: &AppState, action: &Action) -> Option<&'static str> {
    match action {
        Action::Focus(pane)
            if !state
                .active_workspace()
                .is_some_and(|ws| ws.panes.contains(pane)) =>
        {
            Some("Terminal unavailable")
        }
        Action::Edit(EditorKind::ConfirmPlanStopped(_)) if state.agent_board.plans.busy() => {
            Some("Wait for the current goal update")
        }
        _ => None,
    }
}

impl AttentionTarget {
    pub fn opens_task(&self, task: Uuid) -> bool {
        matches!(&self.kind, Target::Task(id) if *id == task)
    }

    pub(super) fn opens_plan_view(&self, view: &PlanView) -> bool {
        match (&self.kind, view) {
            (Target::Revision(id, _), PlanView::Plan(plan_id)) => id == plan_id,
            (Target::Recovery(id, task, _), PlanView::Task(plan_id, task_id)) => {
                id == plan_id && task == task_id
            }
            _ => false,
        }
    }

    pub fn resolve(&self, state: &AppState) -> Option<Action> {
        let panel = &state.agent_board;
        if !is_visible(state)
            || panel.tab != Tab::Tasks
            || panel
                .editor
                .as_ref()
                .is_some_and(|editor| editor.kind != EditorKind::NewGoal)
            || panel.plans.view.is_some()
            || Some(self.workspace) != state.active_workspace_id
        {
            return None;
        }
        let action = self.current_action(panel)?;
        unavailable_reason(state, &action)
            .is_none()
            .then_some(action)
    }

    fn current_action(&self, panel: &AgentBoard) -> Option<Action> {
        items(panel, panel.snapshot.as_ref()?)
            .into_iter()
            .find(|item| item.target == *self)
            .map(|item| item.action)
    }
}

impl AgentBoard {
    pub fn first_task_approval(&self) -> Option<Action> {
        let board = self.snapshot.as_ref()?;
        let target = AttentionTarget {
            workspace: self.workspace?,
            kind: Target::Task(board.proposals.first()?.id),
        };
        Some(Action::Attention(target))
    }

    pub fn restore_attention_focus(&mut self) -> bool {
        let Some(target) = self.attention_return.take() else {
            return false;
        };
        self.focused = Some(Action::Attention(target));
        self.list_offset = 0.;
        true
    }
}

impl AppState {
    pub fn sync_agent_board_attention_focus(&mut self) {
        let panel = &self.agent_board;
        let target = match &panel.focused {
            Some(Action::FocusApprovals)
                if panel
                    .snapshot
                    .as_ref()
                    .is_none_or(|board| board.proposals.is_empty()) =>
            {
                None
            }
            Some(Action::Attention(target)) => Some(target),
            _ => return,
        };
        let decisions = panel
            .snapshot
            .as_ref()
            .map_or_else(Vec::new, |board| items(panel, board));
        let available = |item: &&Item| unavailable_reason(self, &item.action).is_none();
        if target.is_some_and(|target| {
            decisions
                .iter()
                .filter(available)
                .any(|item| item.target == *target)
        }) {
            return;
        }
        let focus = decisions
            .iter()
            .find(available)
            .map_or(Action::Tab(Tab::Tasks), |item| {
                Action::Attention(item.target.clone())
            });
        self.agent_board.focused = Some(focus);
        self.agent_board.list_offset = 0.;
    }
}

pub(super) fn attention_rows(state: &AppState, board: &Board) -> Rows {
    let items = items(&state.agent_board, board);
    if items.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![vec![label("Needs you", Appearance::Section)]];
    rows.extend(items.into_iter().map(|item| {
        let unavailable = unavailable_reason(state, &item.action);
        let reason = match unavailable {
            Some(reason) => format!("{reason} · {}", item.reason),
            None => item.reason,
        };
        vec![
            label(item.title, Appearance::AttentionTitle),
            label(reason, Appearance::AttentionReason),
            if unavailable.is_some() {
                label(item.label, Appearance::DisabledAttention)
            } else {
                control(
                    item.label,
                    Action::Attention(item.target),
                    Appearance::Button,
                )
            },
        ]
    }));
    rows
}

fn items(panel: &AgentBoard, board: &Board) -> Vec<Item> {
    let Some(workspace) = panel.workspace else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut add = |kind, title, reason, label, action| {
        items.push(Item {
            target: AttentionTarget { workspace, kind },
            title,
            reason,
            label,
            action,
        });
    };
    for proposal in &board.proposals {
        add(
            Target::Task(proposal.id),
            proposal.goal.clone(),
            format!("To {} · Awaiting approval", proposal.to),
            "Review task",
            Action::TaskDetails(proposal.id),
        );
    }

    let plan_board = panel.plans.board.as_ref().filter(|_| panel.plans_supported);
    let active = plan_board.and_then(|board| board.active.as_ref());
    if let Some(plan) = active.filter(|plan| plan.status == PlanStatus::AwaitingApproval) {
        add(
            Target::Revision(plan.id, plan.revision),
            plan.goal.clone(),
            format!("Revision {} awaits approval.", plan.revision),
            "Review revision",
            Action::Plan(PlanAction::Open(PlanView::Plan(plan.id))),
        );
    }

    let mut covered_holds = HashSet::new();
    if let Some(plan) = active.filter(|plan| plan.status == PlanStatus::Running) {
        for task in &plan.tasks {
            let reason = match task.status {
                TaskStatus::Blocked => "Blocked",
                TaskStatus::Interrupted => "Interrupted",
                _ => continue,
            };
            let Some(attempt) = task.attempts.last() else {
                continue;
            };
            let hold = task.spec.access == TaskAccess::Write
                && plan_board.is_some_and(|board| {
                    board
                        .write_holds
                        .iter()
                        .any(|hold| hold.pane == attempt.pane)
                });
            let writer_reason = if hold {
                covered_holds.insert(attempt.pane);
                " · Previous write terminal must stop before recovery"
            } else {
                ""
            };
            add(
                Target::Recovery(plan.id, task.spec.id.clone(), attempt.id),
                task.spec.goal.clone(),
                format!("{reason} · {}{writer_reason}", plan.goal),
                "Review recovery",
                Action::Plan(PlanAction::Open(PlanView::Task(
                    plan.id,
                    task.spec.id.clone(),
                ))),
            );
        }
    }

    let mut assignments = HashMap::new();
    for task in &board.tasks {
        *assignments.entry(task.to.as_str()).or_insert(0) += 1;
    }
    for member in board.participants.iter().filter(|member| !member.online) {
        let Some(count) = assignments.get(member.name.as_str()) else {
            continue;
        };
        let suffix = if *count == 1 { "" } else { "s" };
        add(
            Target::Reconnect(member.name.clone()),
            member.name.clone(),
            format!("Offline · {count} active assignment{suffix}"),
            "Reconnect participant",
            Action::Edit(EditorKind::Reconnect(member.name.clone())),
        );
    }

    if let Some(plan_board) = plan_board {
        for hold in plan_queries::cancelled_writer_holds(plan_board)
            .filter(|hold| !covered_holds.contains(&hold.pane))
        {
            let terminal = plan_board
                .participants
                .iter()
                .find(|member| member.pane == hold.pane)
                .map_or_else(
                    || format!("Terminal {}", hold.pane),
                    |member| format!("{} terminal", member.name),
                );
            let (review, action) = if hold.can_confirm {
                (
                    "Confirm terminal stopped",
                    Action::Edit(EditorKind::ConfirmPlanStopped(hold.pane)),
                )
            } else {
                ("Open terminal", Action::Focus(hold.pane))
            };
            add(
                Target::Writer(hold.pane),
                terminal,
                "Previous write terminal holds new write work.".into(),
                review,
                action,
            );
        }
    }
    items
}
