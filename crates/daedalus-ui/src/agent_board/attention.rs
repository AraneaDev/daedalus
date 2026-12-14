pub use super::model::AttentionTarget;
use super::model::Target;
use super::{
    Action, AgentBoard, Appearance, EditorKind, PlanAction, PlanView, RequestAction, Rows,
    TeamAction, board_events, control, is_visible, label, plan_queries,
};
use crate::state::AppState;
use daedalus_proto::AgentState;
use daedalus_proto::agent_bus::{Board, EventKind, Outcome, PERSON};
use daedalus_proto::agent_plan::{PlanStatus, TaskAccess, TaskStatus};
use daedalus_proto::agent_team;
use daedalus_proto::board_copy;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

struct Item {
    target: AttentionTarget,
    title: String,
    reason: String,
    label: &'static str,
    action: Action,
    /// The row's other buttons, after the first.
    more: Vec<(String, Action)>,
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
    /// Project the same unresolved decisions as Needs you. Waiting panes have
    /// their own live rows, so a participant cannot duplicate one here.
    pub(crate) fn inbox_decisions(
        &self,
    ) -> Vec<(AttentionTarget, String, Option<daedalus_proto::PaneId>)> {
        let Some(board) = &self.snapshot else {
            return vec![];
        };
        items(self, board)
            .into_iter()
            .filter(|item| !matches!(item.target.kind, Target::Waiting(_)))
            .map(|item| {
                let pane = match (&item.action, &item.target.kind) {
                    (Action::Focus(pane), _) | (_, Target::Writer(pane)) => Some(*pane),
                    (_, Target::Reconnect(name)) => board
                        .participants
                        .iter()
                        .find(|member| member.name == *name)
                        .map(|member| member.pane),
                    _ => None,
                };
                (
                    item.target,
                    format!("{} · {}", item.title, item.reason),
                    pane,
                )
            })
            .collect()
    }

    /// The control that leads a request's Needs you row: its reason field while Decline
    /// asks for one, otherwise "Change…".
    pub fn request_row_control(&self, request: uuid::Uuid) -> Option<Action> {
        let workspace = self.workspace?;
        Some(
            if self
                .decline_draft
                .as_ref()
                .is_some_and(|(asked, _)| *asked == request)
            {
                Action::AgentRequest(RequestAction::ReasonField)
            } else {
                Action::Attention(AttentionTarget {
                    workspace,
                    kind: Target::AgentRequest(request),
                })
            },
        )
    }

    /// Whether an answer to `request`, from its row or from the Start dialog, is on its way.
    pub fn answering_request(&self, request: uuid::Uuid) -> bool {
        self.request_answer
            .is_some_and(|(_, asked)| asked == request)
            || self.team_start_request == Some(request)
    }

    /// Whether the board still lists `request` as waiting.
    pub fn request_waits(&self, request: uuid::Uuid) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|board| board.agent_requests.iter().any(|asked| asked.id == request))
    }

    /// Whether `action` is one of the controls on a request's row.
    pub fn on_request_row(&self, request: uuid::Uuid, action: &Action) -> bool {
        match action {
            Action::Attention(target) => target.kind == Target::AgentRequest(request),
            Action::AgentRequest(RequestAction::Start(id) | RequestAction::Decline(id)) => {
                *id == request
            }
            Action::AgentRequest(
                RequestAction::ReasonField
                | RequestAction::SendDecline
                | RequestAction::CancelDecline,
            ) => self
                .decline_draft
                .as_ref()
                .is_some_and(|(asked, _)| *asked == request),
            _ => false,
        }
    }

    pub fn restore_attention_focus(&mut self) -> bool {
        let Some(target) = self.attention_return.take() else {
            return false;
        };
        self.focused = Some(Action::Attention(target));
        true
    }
}

impl AppState {
    pub fn sync_agent_board_attention_focus(&mut self) {
        let panel = &self.agent_board;
        let target = match &panel.focused {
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
        let focus = decisions.iter().find(available).map_or_else(
            || self.agent_board.region_focus(),
            |item| Action::Attention(item.target.clone()),
        );
        self.agent_board.focused = Some(focus);
    }
}

/// The decisions waiting on the person, one row each: title, detail, then the row's
/// buttons, the first of which goes through the item's target.
pub(super) fn attention_rows(state: &AppState, board: &Board) -> Rows {
    items(&state.agent_board, board)
        .into_iter()
        .map(|item| {
            let unavailable = unavailable_reason(state, &item.action);
            let reason = match unavailable {
                Some(reason) if item.reason.is_empty() => reason.to_string(),
                Some(reason) => format!("{reason} · {}", item.reason),
                None => item.reason,
            };
            // Declining a request asks for its reason on the row.
            if let Target::AgentRequest(id) = item.target.kind
                && state
                    .agent_board
                    .decline_draft
                    .as_ref()
                    .is_some_and(|(asked, _)| *asked == id)
            {
                return vec![
                    label(item.title, Appearance::AttentionTitle),
                    label(reason, Appearance::AttentionReason),
                    control(
                        agent_team::DECLINE_REASON,
                        Action::AgentRequest(RequestAction::ReasonField),
                        Appearance::Input,
                    ),
                    control(
                        agent_team::DECLINE,
                        Action::AgentRequest(RequestAction::SendDecline),
                        Appearance::Danger,
                    ),
                    control(
                        agent_team::CANCEL,
                        Action::AgentRequest(RequestAction::CancelDecline),
                        Appearance::Button,
                    ),
                ];
            }
            let mut row = vec![
                label(item.title, Appearance::AttentionTitle),
                label(reason, Appearance::AttentionReason),
                if unavailable.is_some() {
                    label(item.label, Appearance::DisabledAttention)
                } else if let Target::Asks(_) = item.target.kind {
                    // Dismissing is local, so it never goes stale.
                    control(item.label, item.action, Appearance::Button)
                } else {
                    control(
                        item.label,
                        Action::Attention(item.target),
                        Appearance::Button,
                    )
                },
            ];
            row.extend(
                item.more
                    .into_iter()
                    .map(|(text, action)| control(text, action, Appearance::Button)),
            );
            row
        })
        .collect()
}

fn items(panel: &AgentBoard, board: &Board) -> Vec<Item> {
    let Some(workspace) = panel.workspace else {
        return Vec::new();
    };
    let now = panel.now_ms();
    let mut items = Vec::new();
    let mut add = |kind, title, reason, label, action, more| {
        items.push(Item {
            target: AttentionTarget { workspace, kind },
            title,
            reason,
            label,
            action,
            more,
        });
    };

    // A lead's requests for more agents, in the order they came.
    if let Some(team) = board.team.as_ref() {
        for (position, asked) in board.agent_requests.iter().enumerate() {
            add(
                Target::AgentRequest(asked.id),
                agent_team::request_title(asked, team, position),
                board_copy::request_reason(&asked.reason),
                agent_team::CHANGE_REQUEST,
                Action::Team(TeamAction::OpenFromRequest(asked.id)),
                vec![
                    (
                        agent_team::DECLINE.into(),
                        Action::AgentRequest(RequestAction::Decline(asked.id)),
                    ),
                    (
                        agent_team::START_IT.into(),
                        Action::AgentRequest(RequestAction::Start(asked.id)),
                    ),
                ],
            );
        }
    }

    let plan_board = panel.plans.board.as_ref().filter(|_| panel.plans_supported);
    let active = plan_board.and_then(|board| board.active.as_ref());
    if let Some(plan) = active.filter(|plan| plan.status == PlanStatus::AwaitingApproval) {
        let approve = (!panel.plans.busy()).then(|| {
            (
                board_copy::approve_revision(plan.revision),
                Action::Plan(PlanAction::Approve {
                    plan_id: plan.id,
                    revision: plan.revision,
                }),
            )
        });
        add(
            Target::Revision(plan.id, plan.revision),
            board_copy::revision_title(plan.revision, plan.tasks.len(), &plan.lead),
            plan.goal.clone(),
            board_copy::REVIEW,
            Action::Plan(PlanAction::Open(PlanView::Plan(plan.id))),
            approve.into_iter().collect(),
        );
    }

    for proposal in &board.proposals {
        add(
            Target::Task(proposal.id),
            proposal.goal.clone(),
            board_copy::proposal_detail(proposal, now),
            board_copy::REVIEW_TASK,
            Action::TaskDetails(proposal.id),
            vec![(
                board_copy::APPROVE_TASK.into(),
                Action::Approve(proposal.id),
            )],
        );
    }

    let events = board_events(panel, board);
    for member in board.participants.iter().filter(|member| member.online) {
        if member.agent_state == Some(AgentState::WaitingForApproval) {
            add(
                Target::Waiting(member.name.clone()),
                board_copy::waiting_title(&member.name),
                board_copy::screen_line(member.last_line.as_deref()).unwrap_or_default(),
                board_copy::OPEN_TERMINAL,
                Action::Focus(member.pane),
                Vec::new(),
            );
        }
    }
    for member in board.participants.iter().filter(|member| member.online) {
        // An agent waiting for approval has its own row above.
        if member.agent_state == Some(AgentState::WaitingForApproval)
            || !board_copy::is_blocked(&member.name, board, events)
        {
            continue;
        }
        let Some(event) = events.iter().rev().find(|event| {
            matches!(&event.kind, EventKind::TaskFinished { name, outcome: Outcome::Blocked, .. } if *name == member.name)
        }) else {
            continue;
        };
        let EventKind::TaskFinished { result, .. } = &event.kind else {
            continue;
        };
        add(
            Target::Blocked(event.sequence),
            board_copy::blocked_title(&member.name),
            board_copy::blocked_detail(event.at_ms, now, result),
            board_copy::OPEN_TERMINAL,
            Action::Focus(member.pane),
            vec![(
                board_copy::FOLLOW_UP_TASK.into(),
                Action::FollowUp(event.sequence),
            )],
        );
    }

    let mut covered_holds = HashSet::new();
    if let Some(plan) = active.filter(|plan| plan.status == PlanStatus::Running) {
        for task in &plan.tasks {
            let interrupted = match task.status {
                TaskStatus::Blocked => false,
                TaskStatus::Interrupted => true,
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
            if hold {
                covered_holds.insert(attempt.pane);
            }
            add(
                Target::Recovery(plan.id, task.spec.id.clone(), attempt.id),
                task.spec.goal.clone(),
                board_copy::recovery_detail(interrupted, &plan.goal, hold),
                board_copy::REVIEW_RECOVERY,
                Action::Plan(PlanAction::Open(PlanView::Task(
                    plan.id,
                    task.spec.id.clone(),
                ))),
                Vec::new(),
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
        add(
            Target::Reconnect(member.name.clone()),
            member.name.clone(),
            board_copy::reconnect_detail(*count),
            board_copy::RECONNECT_PARTICIPANT,
            Action::Edit(EditorKind::Reconnect(member.name.clone())),
            Vec::new(),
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
                    board_copy::CONFIRM_TERMINAL_STOPPED,
                    Action::Edit(EditorKind::ConfirmPlanStopped(hold.pane)),
                )
            } else {
                (board_copy::OPEN_TERMINAL, Action::Focus(hold.pane))
            };
            add(
                Target::Writer(hold.pane),
                terminal,
                "Previous write terminal holds new write work.".into(),
                review,
                action,
                Vec::new(),
            );
        }
    }

    // Questions to the person, until the person writes to that agent or dismisses them.
    for (index, event) in events.iter().enumerate() {
        let EventKind::Message { from, to, text } = &event.kind else {
            continue;
        };
        let answered = events[index + 1..].iter().any(|later| {
            matches!(&later.kind, EventKind::Message { from: by, to: target, .. } if by == PERSON && target == from)
        });
        if to != PERSON
            || from == PERSON
            || answered
            || panel.dismissed_asks.contains(&event.sequence)
        {
            continue;
        }
        add(
            Target::Asks(event.sequence),
            board_copy::asks_title(from),
            board_copy::asks_detail(text, event.at_ms, now),
            board_copy::DISMISS,
            Action::DismissAsk(event.sequence),
            vec![(board_copy::REPLY.into(), Action::ReplyTo(from.clone()))],
        );
    }
    items
}

#[cfg(test)]
mod inbox_tests {
    use super::*;
    use crate::state::test_support::make_workspace_with_three_panes;

    #[test]
    fn inbox_keeps_board_results_separate() {
        let mut state = AppState::new();
        let (one, ..) = make_workspace_with_three_panes();
        let (two, ..) = make_workspace_with_three_panes();
        let ids = [one.id, two.id];
        state.set_workspaces(vec![one, two]);
        let a = state.inbox.begin(ids[0], false);
        let b = state.inbox.begin(ids[1], false);
        for (id, ticket, name) in [(ids[1], b, "B"), (ids[0], a, "A")] {
            let board = Board {
                orchestrator: Some(name.into()),
                ..Default::default()
            };
            assert!(state.inbox.receive_board(id, ticket, Ok(board)));
        }
        assert!(state.agent_board.snapshot.is_none());
        for (id, name) in ids.into_iter().zip(["A", "B"]) {
            assert_eq!(
                state
                    .inbox
                    .panel(id)
                    .unwrap()
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .orchestrator
                    .as_deref(),
                Some(name)
            );
        }
    }

    #[test]
    fn inbox_discards_stale_reply() {
        let mut state = AppState::new();
        let (ws, ..) = make_workspace_with_three_panes();
        let id = ws.id;
        state.set_workspaces(vec![ws]);
        let ticket = state.inbox.begin(id, false);
        state.set_workspaces(vec![]);
        state.inbox.retain(&state.workspaces);
        assert!(!state.inbox.receive_board(id, ticket, Ok(Board::default())));
    }
}
