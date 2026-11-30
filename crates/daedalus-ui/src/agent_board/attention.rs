use super::{
    Action, AgentBoard, Appearance, EditorKind, PlanAction, PlanView, Rows, Tab, button,
    is_visible, label, plans,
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
    label: String,
    action: Action,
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
            || panel.editor.is_some()
            || panel.plans.view.is_some()
            || Some(self.workspace) != state.active_workspace_id
        {
            return None;
        }
        match self.current_action(panel)? {
            Action::Focus(pane)
                if !state
                    .active_workspace()
                    .is_some_and(|ws| ws.panes.contains(&pane)) =>
            {
                None
            }
            Action::Edit(EditorKind::ConfirmPlanStopped(_)) if panel.plans.busy() => None,
            action => Some(action),
        }
    }

    fn current_action(&self, panel: &AgentBoard) -> Option<Action> {
        items(panel, panel.snapshot.as_ref()?)
            .into_iter()
            .find(|item| item.target == *self)
            .map(|item| item.action)
    }
}

impl AgentBoard {
    pub fn sync_attention_focus(&mut self) {
        if let Some(Action::Attention(target)) = &self.focused
            && target.current_action(self).is_none()
        {
            self.focused = Some(Action::Tab(Tab::Tasks));
            self.first = 0;
        }
    }

    pub fn restore_attention_focus(&mut self) -> bool {
        let Some(target) = self.attention_return.take() else {
            return false;
        };
        self.focused = Some(Action::Attention(target));
        self.first = 0;
        self.sync_attention_focus();
        true
    }
}

pub(super) fn attention_rows(panel: &AgentBoard, board: &Board) -> Rows {
    let items = items(panel, board);
    if items.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![vec![label("Needs you", Appearance::Section)]];
    rows.extend(
        items
            .into_iter()
            .map(|item| vec![button(item.label, Action::Attention(item.target))]),
    );
    rows
}

fn items(panel: &AgentBoard, board: &Board) -> Vec<Item> {
    let Some(workspace) = panel.workspace else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut add = |kind, label, action| {
        items.push(Item {
            target: AttentionTarget { workspace, kind },
            label,
            action,
        });
    };
    for proposal in &board.proposals {
        add(
            Target::Task(proposal.id),
            format!("Review task · {} · Awaiting approval", proposal.goal),
            Action::TaskDetails(proposal.id),
        );
    }

    let plan_board = panel.plans.board.as_ref().filter(|_| panel.plans_supported);
    let active = plan_board.and_then(|board| board.active.as_ref());
    if let Some(plan) = active.filter(|plan| plan.status == PlanStatus::AwaitingApproval) {
        add(
            Target::Revision(plan.id, plan.revision),
            format!(
                "Review revision {} · {} · Awaiting approval",
                plan.revision, plan.goal
            ),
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
                " · Previous writer must stop before recovery"
            } else {
                ""
            };
            add(
                Target::Recovery(plan.id, task.spec.id.clone(), attempt.id),
                format!(
                    "Review recovery · {} · {reason}{writer_reason}",
                    task.spec.goal
                ),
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
            format!(
                "Reconnect participant · {} · Offline · {count} active assignment{suffix}",
                member.name
            ),
            Action::Edit(EditorKind::Reconnect(member.name.clone())),
        );
    }

    if let Some(plan_board) = plan_board {
        for hold in plans::cancelled_writer_holds(plan_board)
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
                    "Review stop confirmation",
                    Action::Edit(EditorKind::ConfirmPlanStopped(hold.pane)),
                )
            } else {
                ("Open terminal", Action::Focus(hold.pane))
            };
            add(
                Target::Writer(hold.pane),
                format!("{review} · {terminal} · Writer holds new write work"),
                action,
            );
        }
    }
    items
}
