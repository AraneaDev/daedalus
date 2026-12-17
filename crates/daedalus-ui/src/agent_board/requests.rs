use super::plan_queries::{self, current_proposal, editor_matches};
use super::plans::{Pending, back_action};
use super::{
    Action, AgentBoard, ComposeBox, EditorKind, Field, PlanAction, PlanView, WorkspaceScope,
};
use crate::bridge::AgentBoardCheck;
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::Request;
use daedalus_proto::agent_plan;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// What the controller must do after [`AgentBoard::begin_request`].
#[derive(Debug)]
pub enum BeginOutcome {
    /// No further action.
    Ignored,
    /// The board changed (a refused request) and must be redrawn.
    Redraw,
    /// Another request is in flight and one is already deferred.
    Busy,
    /// Send the request, then report the result to
    /// [`AgentBoard::finish_request_send`].
    Send(Box<Dispatch>),
}

/// A request the board has recorded as pending and that the controller sends.
#[derive(Debug)]
pub struct Dispatch {
    pub workspace_id: WorkspaceId,
    pub ticket: Uuid,
    pub request: Request,
    pub check: AgentBoardCheck,
    pub scope: WorkspaceScope,
    pub followup: RequestFollowup,
}

/// State the board needs once it knows whether the request was sent.
#[derive(Debug)]
pub struct RequestFollowup {
    timeline: bool,
}

/// The exact draft before addressing and whitespace normalization.
#[derive(Clone, Debug)]
pub struct SubmittedMessage {
    pub origin: ComposeBox,
    pub draft: String,
}

impl AgentBoard {
    pub fn begin_request(
        &mut self,
        active_workspace: Option<WorkspaceId>,
        connected: bool,
        request: Request,
        message: Option<SubmittedMessage>,
    ) -> BeginOutcome {
        let panel = self;
        let Some(workspace_id) = active_workspace else {
            return BeginOutcome::Ignored;
        };
        if panel.workspace != Some(workspace_id) || !panel.scope.is_current() || !panel.supported {
            return BeginOutcome::Ignored;
        }
        if !connected {
            return BeginOutcome::Ignored;
        }
        if let Request::Leave { name } = &request
            && let Some(blocker) = panel.participant_removal_blocker(name)
        {
            panel.error = Some(blocker.message().into());
            // Back to the menu whose removal was refused, or to the agent's card.
            if panel.editor.is_none() && panel.plans.view.is_none() {
                panel.focused = Some(if panel.agent_drawer.as_ref() == Some(name) {
                    Action::AgentMenu(name.clone())
                } else {
                    Action::FilterWork(Some(name.clone()))
                });
            }
            return BeginOutcome::Redraw;
        }
        let timeline = matches!(request, Request::Timeline { .. });
        if timeline
            && (matches!(panel.active_request, Some(Request::Timeline { .. }))
                || matches!(panel.deferred, Some(Request::Timeline { .. })))
        {
            return BeginOutcome::Ignored;
        }
        if request == Request::List && panel.participant_refresh_pending() {
            return BeginOutcome::Ignored;
        }
        if panel.pending.is_some() {
            if request != Request::Board {
                if panel.deferred.is_none() {
                    panel.deferred = Some(request);
                    panel.deferred_message = message;
                } else {
                    return BeginOutcome::Busy;
                }
            }
            return BeginOutcome::Ignored;
        }
        if panel.needs_review && request.is_write() {
            panel.error = Some("Refresh the board to check the previous operation.".into());
            return BeginOutcome::Ignored;
        }
        let ticket = Uuid::new_v4();
        panel.pending = Some(ticket);
        panel.active_request = Some(request.clone());
        panel.active_message = message;
        if request == Request::Board
            && panel.visible == Some(true)
            && let Some(visit) = panel.terminal_visit.as_mut()
        {
            visit.refresh = Some(ticket);
        }
        panel.confirmed = false;
        if request.is_write() {
            panel.refresh_queued = false;
            panel.notice = None;
            panel.write_view = Some(panel.details);
        }
        let expected_mode = match &request {
            Request::Dispatch { .. } => panel.editor.as_ref().map(|editor| editor.mode),
            Request::SetApprovalMode { mode } => panel
                .approval_draft
                .filter(|draft| draft.mode == *mode)
                .map(|draft| draft.reviewed),
            _ => None,
        };
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        let scope = panel.scope.clone();
        let check = AgentBoardCheck {
            inbox_after: None,
            mode: expected_mode,
            reconnect: panel
                .editor
                .as_ref()
                .is_some_and(|editor| matches!(editor.kind, EditorKind::Rebind { .. })),
            offline_task: panel.redispatch.is_some(),
            cancel_stage: panel.cancel_stage,
        };
        BeginOutcome::Send(Box::new(Dispatch {
            workspace_id,
            ticket,
            request,
            check,
            scope,
            followup: RequestFollowup { timeline },
        }))
    }

    /// Records whether the request from [`Self::begin_request`] reached the bridge.
    pub fn finish_request_send(&mut self, followup: RequestFollowup, sent: bool) {
        let RequestFollowup { timeline } = followup;
        if !sent {
            self.abandon_request();
            if timeline {
                self.activity_refresh_pending = false;
                self.timeline_error = Some("Could not check for new events.".into());
            }
        } else {
            self.timeline_loading = timeline;
            if timeline {
                self.activity_refresh_pending = false;
            }
        }
    }

    /// Forgets the in-flight request and the state recorded for its reply.
    pub fn abandon_request(&mut self) {
        self.pending = None;
        self.active_request = None;
        self.active_message = None;
        self.write_view = None;
        self.checking = false;
        self.submitted_editor = None;
        self.redispatch = None;
        self.cancel_stage = None;
    }

    /// Resets the board after the daemon connection is lost.
    pub fn disconnected(&mut self) {
        let interrupted_write = self.active_request.as_ref().is_some_and(Request::is_write);
        self.abandon_request();
        self.deferred_message = None;
        self.snapshot = None;
        self.participant_roster = None;
        self.participant_notice = None;
        self.approval_draft = None;
        if interrupted_write {
            self.needs_review = true;
            self.error = Some("The daemon did not confirm the operation. Reconnect and check the board before trying again.".into());
        } else if !self.needs_review {
            self.error = Some("Reconnect to review agent tasks.".into());
        }
        self.refresh_at = None;
        // Nor may a worktrees read the next board refresh sends again.
        self.worktrees_pending = None;
        // A terminal read lost with the connection must not hold up the next one.
        if self.tail_pending.take().is_some() || self.agent_drawer.is_some() {
            self.tail_refresh_at = self.agent_drawer.as_ref().map(|_| Instant::now());
        }
        self.plans.disconnected();
    }

    /// Closes a plan editor that the received plan board confirms or
    /// invalidates. Returns whether the editor was closed.
    pub fn reconcile_plan_editor(&mut self, board: &agent_plan::Board, pending: &Pending) -> bool {
        let panel = self;
        let mut closed_editor = false;
        if let Some(editor) = panel.editor.as_ref().filter(|editor| editor.kind.is_plan()) {
            let succeeded = pending.editor_session == Some(editor.session);
            if editor.kind == EditorKind::NewGoal {
                let confirms_create = succeeded || (!pending.write && editor.goal_submitted);
                if confirms_create && plan_queries::find_plan(board, editor.session).is_some() {
                    let id = editor.session;
                    panel.plans.created_goal = board
                        .active
                        .as_ref()
                        .filter(|plan| plan.id == id)
                        .map(|_| id);
                    panel.plans.view = Some(PlanView::Plan(id));
                    // New goal goes away with an active goal; closing the plan focuses the
                    // goal line in its place.
                    panel.clear_drawer_openers();
                    panel.plans.error = None;
                    panel.plans.write_error = false;
                    closed_editor = true;
                } else if succeeded {
                    panel.drawer_offset = 0.;
                    panel.plans.error = Some("The daemon did not confirm this goal.".into());
                    panel.plans.write_error = true;
                }
            } else if succeeded || !editor_matches(&editor.kind, board) {
                if let EditorKind::SendPlanBack { plan_id, .. } = editor.kind {
                    if !succeeded && board.active.as_ref().is_some_and(|plan| plan.id == plan_id) {
                        panel.plans.feedback_draft =
                            Some((plan_id, editor.value(Field::Note).to_owned()));
                    } else if succeeded {
                        panel.plans.feedback_draft = None;
                    }
                }
                if !succeeded && panel.plans.error.is_none() {
                    panel.plans.error =
                        Some("The goal changed. Review its current revision.".into());
                }
                closed_editor = true;
            }
            if closed_editor {
                panel.editor = None;
                panel.work_offset = 0.;
                panel.focused = Some(back_action(panel));
            }
        }
        closed_editor
    }

    /// Moves focus off an Approve button whose proposal is no longer current.
    pub fn drop_stale_approval_focus(&mut self, board: &agent_plan::Board) {
        let panel = self;
        if let Some(Action::Plan(PlanAction::Approve { plan_id, revision })) = &panel.focused
            && !current_proposal(board, *plan_id, *revision)
        {
            panel.focused = Some(back_action(panel));
            panel.work_offset = 0.;
        }
    }

    /// Closes the goal lead picker and repairs its focus when the chosen or
    /// any lead went offline.
    pub fn repair_goal_lead_focus(&mut self, board: &agent_plan::Board) {
        let panel = self;
        if let Some(editor) = panel
            .editor
            .as_mut()
            .filter(|editor| editor.kind == EditorKind::NewGoal)
        {
            let available = board.participants.iter().any(|member| member.online);
            if !available {
                editor.plan_lead_open = false;
            }
            match &panel.focused {
                Some(Action::Plan(PlanAction::GoalLeadPicker(_) | PlanAction::SelectLead(..)))
                    if !available =>
                {
                    panel.focused = Some(Action::Field(Field::Goal, editor.session));
                }
                Some(Action::Plan(PlanAction::SelectLead(_, name)))
                    if !board
                        .participants
                        .iter()
                        .any(|member| member.online && member.name == *name) =>
                {
                    panel.focused = Some(Action::Plan(PlanAction::GoalLeadPicker(editor.session)));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_board() -> (AgentBoard, WorkspaceId) {
        let workspace = WorkspaceId::new();
        let board = AgentBoard {
            workspace: Some(workspace),
            supported: true,
            ..AgentBoard::default()
        };
        (board, workspace)
    }

    #[test]
    fn a_second_request_is_deferred_and_a_third_is_busy() {
        let (mut board, workspace) = ready_board();
        let BeginOutcome::Send(dispatch) =
            board.begin_request(Some(workspace), true, Request::Board, None)
        else {
            panic!("the first request is sent");
        };
        assert_eq!(board.pending, Some(dispatch.ticket));
        board.finish_request_send(dispatch.followup, true);
        assert!(matches!(
            board.begin_request(Some(workspace), true, Request::List, None),
            BeginOutcome::Ignored
        ));
        assert_eq!(board.deferred, Some(Request::List));
        assert!(matches!(
            board.begin_request(Some(workspace), true, Request::Timeline { after: 0 }, None),
            BeginOutcome::Busy
        ));
    }

    #[test]
    fn an_unsent_request_is_abandoned() {
        let (mut board, workspace) = ready_board();
        let BeginOutcome::Send(dispatch) =
            board.begin_request(Some(workspace), true, Request::Timeline { after: 0 }, None)
        else {
            panic!("the request is sent");
        };
        board.finish_request_send(dispatch.followup, false);
        assert_eq!(board.pending, None);
        assert_eq!(board.active_request, None);
        assert_eq!(
            board.timeline_error.as_deref(),
            Some("Could not check for new events.")
        );
    }
}
