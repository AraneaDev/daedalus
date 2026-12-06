use super::{Action, DaedalusApp, Editor, Instant, Uuid};
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_plan::{self, Command, PlanStatus};
use daedalus_ui::agent_board::plans::back_action;
use daedalus_ui::agent_board::{
    EditorKind, Field, PlanAction, PlanView, eligible_panes, is_visible, plan_queries, plans,
};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::state::ConnectionState;
use std::time::Duration;

impl DaedalusApp {
    pub(super) fn poll_agent_plan(&mut self, now: Instant) {
        let panel = &self.state.agent_board;
        if panel.plans_supported
            && panel.plans.pending.is_none()
            && is_visible(&self.state)
            && panel.plans.refresh_at.is_none_or(|at| at <= now)
        {
            self.request_agent_plan(None, None);
        }
    }

    fn request_agent_plan(&mut self, command: Option<Command>, editor_session: Option<Uuid>) {
        let panel = &mut self.state.agent_board;
        let Some(workspace_id) = self.state.active_workspace_id else {
            return;
        };
        let write = command.is_some();
        if self.state.connection != ConnectionState::Connected
            || panel.workspace != Some(workspace_id)
            || !panel.scope.is_current()
            || !panel.plans_supported
            || panel.plans.busy()
            || (!write && panel.plans.pending.is_some())
        {
            return;
        }
        let submitted_goal = match &command {
            Some(Command::Create { plan_id, .. }) => Some(*plan_id),
            _ => None,
        };
        let request = match command {
            Some(command) => ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            },
            None => ActionRequest::AgentPlanGet { workspace_id },
        };
        let ticket = Uuid::new_v4();
        panel.plans.pending = Some(plans::Pending {
            ticket,
            editor_session,
            write,
        });
        panel.plans.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        if write {
            panel.plans.checking = false;
            panel.plans.error = None;
            panel.plans.write_error = false;
        }
        let scope = panel.scope.clone();
        if !self.send_command(UiCommand::AgentPlan {
            ticket,
            request,
            scope,
        }) {
            let panel = &mut self.state.agent_board;
            let error = "The agent plan request could not be sent.";
            panel.plans.pending = None;
            if std::mem::take(&mut panel.plans.checking) {
                panel.notice = Some((format!("Could not refresh goal plans. {error}"), true));
            }
            panel.plans.error = Some(error.into());
            panel.plans.write_error = write;
        } else if let Some(editor) = self
            .state
            .agent_board
            .editor
            .as_mut()
            .filter(|editor| Some(editor.session) == submitted_goal)
        {
            editor.goal_submitted = true;
        }
    }

    pub(crate) fn receive_agent_plan(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<agent_plan::Board, String>,
    ) {
        let panel = &mut self.state.agent_board;
        if panel.workspace != Some(workspace)
            || !panel.scope.is_current()
            || self.state.active_workspace_id != Some(workspace)
            || panel
                .plans
                .pending
                .as_ref()
                .is_none_or(|pending| pending.ticket != ticket)
        {
            return;
        }
        let pending = panel
            .plans
            .pending
            .take()
            .expect("validated pending plan action");
        panel.plans.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        let checked = std::mem::take(&mut panel.plans.checking);
        match result {
            Ok(board) => {
                if checked && !panel.supported {
                    panel.notice = Some(("Board refreshed.".into(), false));
                }
                let mut closed_editor = false;
                if pending.write {
                    panel.plans.refresh_at = Some(Instant::now());
                }
                if pending.write
                    || !panel.plans.write_error
                    || (panel.editor.is_none() && panel.suspended_goal.is_none())
                {
                    panel.plans.error = None;
                    panel.plans.write_error = false;
                }
                if let Some(editor) = panel.editor.as_ref().filter(|editor| editor.kind.is_plan()) {
                    let succeeded = pending.editor_session == Some(editor.session);
                    if editor.kind == EditorKind::NewGoal {
                        let confirms_create =
                            succeeded || (!pending.write && editor.goal_submitted);
                        if confirms_create
                            && plan_queries::find_plan(&board, editor.session).is_some()
                        {
                            let id = editor.session;
                            panel.plans.created_goal = board
                                .active
                                .as_ref()
                                .filter(|plan| plan.id == id)
                                .map(|_| id);
                            panel.plans.view = Some(PlanView::Plan(id));
                            panel.plans.error = None;
                            panel.plans.write_error = false;
                            closed_editor = true;
                        } else if succeeded {
                            panel.inspector_offset = 0.;
                            panel.plans.error =
                                Some("The daemon did not confirm this goal.".into());
                            panel.plans.write_error = true;
                        }
                    } else if succeeded || !editor_matches(&editor.kind, &board) {
                        if let EditorKind::SendPlanBack { plan_id, .. } = editor.kind {
                            if !succeeded
                                && board.active.as_ref().is_some_and(|plan| plan.id == plan_id)
                            {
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
                        panel.list_offset = 0.;
                        panel.focused = Some(back_action(panel));
                    }
                }
                if let Some(Action::Plan(PlanAction::Approve { plan_id, revision })) =
                    &panel.focused
                    && !current_proposal(&board, *plan_id, *revision)
                {
                    panel.focused = Some(back_action(panel));
                    panel.list_offset = 0.;
                }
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
                        Some(Action::Plan(
                            PlanAction::GoalLeadPicker(_) | PlanAction::SelectLead(..),
                        )) if !available => {
                            panel.focused = Some(Action::Field(Field::Goal, editor.session));
                        }
                        Some(Action::Plan(PlanAction::SelectLead(_, name)))
                            if !board
                                .participants
                                .iter()
                                .any(|member| member.online && member.name == *name) =>
                        {
                            panel.focused =
                                Some(Action::Plan(PlanAction::GoalLeadPicker(editor.session)));
                        }
                        _ => {}
                    }
                }
                panel.plans.board = Some(board);
                panel.sync_participant_removal_focus();
                if closed_editor && panel.plans.view.is_none() {
                    panel.restore_attention_focus();
                }
            }
            Err(error) => {
                if checked {
                    panel.notice = Some((format!("Could not refresh goal plans. {error}"), true));
                }
                panel.plans.error = Some(error);
                panel.plans.write_error = pending.write;
                if pending.write {
                    if panel.editor.as_ref().is_some_and(|editor| {
                        editor.kind == EditorKind::NewGoal
                            && pending.editor_session == Some(editor.session)
                    }) {
                        panel.inspector_offset = 0.;
                    } else {
                        panel.list_offset = 0.;
                    }
                    panel.plans.refresh_at = Some(Instant::now());
                }
            }
        }
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    pub(super) fn open_plan_editor(&mut self, kind: EditorKind) {
        let new_goal = kind == EditorKind::NewGoal;
        if new_goal
            && (!plans::can_create(&self.state)
                || self
                    .state
                    .agent_board
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind == kind))
        {
            return;
        }
        let panel = &mut self.state.agent_board;
        if !panel.plans_supported
            || panel.workspace != self.state.active_workspace_id
            || !panel.scope.is_current()
            || panel.plans.busy()
        {
            return;
        }
        let Some(board) = panel.plans.board.as_ref() else {
            return;
        };
        if !editor_matches(&kind, board) {
            return;
        }
        if new_goal && panel.plans.view.is_none() && (!panel.supported || panel.snapshot.is_none())
        {
            panel.plans.view = Some(PlanView::Overview);
        }
        let orchestrator = panel
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.orchestrator.as_deref());
        let mut editor = Editor::new_plan(kind, board, orchestrator);
        if let EditorKind::SendPlanBack { plan_id, .. } = editor.kind
            && let Some((_, note)) = panel.plans.feedback_draft.take_if(|(id, _)| *id == plan_id)
        {
            editor.set_value(Field::Note, note);
        }
        panel.write_view = None;
        panel.details = None;
        if !new_goal {
            panel.list_offset = 0.;
        }
        panel.inspector_offset = 0.;
        panel.focused = Some(editor.fields().first().map_or(Action::CancelEdit, |field| {
            Action::Field(*field, editor.session)
        }));
        panel.editor = Some(editor);
        panel.plans.error = None;
    }

    fn register_goal_terminal(&mut self, session: Uuid, pane: daedalus_proto::PaneId) {
        let panel = &self.state.agent_board;
        if !is_visible(&self.state)
            || panel.plans.busy()
            || panel.suspended_goal.is_some()
            || !panel.editor.as_ref().is_some_and(|editor| {
                editor.kind == EditorKind::NewGoal && editor.session == session
            })
        {
            return;
        }
        let Some(snapshot) = &panel.snapshot else {
            return;
        };
        if !eligible_panes(&self.state, snapshot, None).any(|eligible| eligible == pane) {
            return;
        }
        let mut registration = Editor::new(EditorKind::Join(pane), snapshot);
        registration.goal_parent = Some(session);
        let panel = &mut self.state.agent_board;
        panel.focused = Some(Action::Field(Field::Name, registration.session));
        panel.suspended_goal = panel.editor.replace(registration);
        panel.list_offset = 0.;
        if !panel.needs_review {
            panel.error = None;
        }
    }

    pub(super) fn submit_plan_editor(&mut self) {
        if !is_visible(&self.state) {
            return;
        }
        let panel = &mut self.state.agent_board;
        if let Some(editor) = panel.editor.as_mut() {
            if editor.kind == EditorKind::NewGoal
                && panel
                    .plans
                    .board
                    .as_ref()
                    .is_some_and(|board| board.active.is_some())
            {
                panel.inspector_offset = 0.;
                return;
            }
            let result = editor.plan_request().and_then(|command| {
                let Some(board) = panel.plans.board.as_ref() else {
                    return Err("Wait for the workspace plans to refresh.".into());
                };
                if matches!(editor.kind, EditorKind::SendPlanBack { .. })
                    && !editor_matches(&editor.kind, board)
                {
                    return Err("The goal changed. Review its current revision.".into());
                }
                if let Command::Create { lead, team, .. } = &command {
                    let available = |name: &str| {
                        board
                            .participants
                            .iter()
                            .any(|member| member.online && member.name == name)
                    };
                    if !available(lead) || team.iter().any(|name| !available(name)) {
                        return Err("Select a lead and teammates with online panes.".into());
                    }
                }
                Ok(command)
            });
            match result {
                Ok(command) => {
                    if editor.kind == EditorKind::NewGoal {
                        editor.error = None;
                        panel.inspector_offset = 0.;
                    }
                    let session = editor.session;
                    panel.focused = Some(Action::CancelEdit);
                    self.request_agent_plan(Some(command), Some(session));
                }
                Err(error) => {
                    if editor.kind == EditorKind::NewGoal {
                        panel.inspector_offset = 0.;
                    } else {
                        panel.list_offset = 0.;
                    }
                    editor.error = Some(error);
                }
            }
        }
    }

    pub(super) fn activate_plan(&mut self, action: PlanAction) {
        let panel = &mut self.state.agent_board;
        if !panel.plans_supported
            || panel.workspace != self.state.active_workspace_id
            || !panel.scope.is_current()
        {
            return;
        }
        match action {
            PlanAction::Open(view) => {
                if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind == EditorKind::NewGoal)
                {
                    panel.editor = None;
                }
                panel.write_view = None;
                panel.details = None;
                panel.plans.view = Some(view);
                panel.list_offset = 0.;
                panel.focused = Some(back_action(panel));
            }
            PlanAction::Close => {
                panel.plans.view = None;
                panel.list_offset = 0.;
                if !panel.restore_attention_focus() {
                    panel.focused = if panel.snapshot.is_some() {
                        Some(Action::Plan(PlanAction::Open(PlanView::Overview)))
                    } else {
                        Some(Action::Toggle)
                    };
                }
            }
            PlanAction::NewGoal => self.open_plan_editor(EditorKind::NewGoal),
            PlanAction::RegisterTerminal(session, pane) => {
                self.register_goal_terminal(session, pane)
            }
            PlanAction::GoalLeadPicker(session) => {
                if let Some(editor) = plan_editor(panel, session)
                    && editor.kind == EditorKind::NewGoal
                {
                    editor.plan_lead_open = !editor.plan_lead_open;
                    panel.focused = Some(Action::Plan(PlanAction::GoalLeadPicker(session)));
                }
            }
            PlanAction::SelectLead(session, name) => {
                if online(panel, &name)
                    && let Some(editor) = plan_editor(panel, session)
                    && editor.kind == EditorKind::NewGoal
                    && editor.plan_lead_open
                {
                    // The previous lead becomes available for explicit teammate selection.
                    editor.plan_team.retain(|member| *member != name);
                    editor.plan_lead = name;
                    editor.plan_lead_open = false;
                    panel.focused = Some(Action::Plan(PlanAction::GoalLeadPicker(session)));
                }
            }
            PlanAction::ToggleTeammate(session, name) => {
                let available = online(panel, &name);
                if let Some(editor) = plan_editor(panel, session)
                    && editor.kind == EditorKind::NewGoal
                    && editor.plan_lead != name
                {
                    if let Some(index) = editor.plan_team.iter().position(|member| *member == name)
                    {
                        editor.plan_team.remove(index);
                    } else if available {
                        editor.plan_team.push(name.clone());
                    }
                    panel.focused = if available {
                        Some(Action::Plan(PlanAction::ToggleTeammate(session, name)))
                    } else {
                        Some(Action::CancelEdit)
                    };
                }
            }
            PlanAction::SelectAssignee(session, assignee) => {
                let eligible = assignee.as_deref().is_none_or(|name| {
                    panel.editor.as_ref().is_some_and(|editor| {
                        let EditorKind::RecoverPlan { plan_id, .. } = editor.kind else {
                            return false;
                        };
                        panel.plans.board.as_ref().is_some_and(|board| {
                            plan_queries::find_plan(board, plan_id).is_some_and(|plan| {
                                plan_queries::recovery_candidates(board, plan)
                                    .any(|candidate| candidate.name == name)
                            })
                        })
                    })
                });
                if eligible
                    && let Some(editor) = plan_editor(panel, session)
                    && matches!(editor.kind, EditorKind::RecoverPlan { .. })
                {
                    editor.plan_assignee = assignee.clone();
                    panel.focused =
                        Some(Action::Plan(PlanAction::SelectAssignee(session, assignee)));
                }
            }
            PlanAction::ConfirmStopped(session) => {
                if let Some(editor) = plan_editor(panel, session)
                    && matches!(
                        editor.kind,
                        EditorKind::RecoverPlan {
                            needs_confirmation: true,
                            ..
                        } | EditorKind::ConfirmPlanStopped(_)
                    )
                {
                    editor.plan_confirmed = !editor.plan_confirmed;
                    panel.focused = Some(Action::Plan(PlanAction::ConfirmStopped(session)));
                }
            }
            PlanAction::Approve { plan_id, revision } => {
                if panel
                    .plans
                    .board
                    .as_ref()
                    .is_some_and(|board| current_proposal(board, plan_id, revision))
                {
                    panel.focused = Some(back_action(panel));
                    self.request_agent_plan(Some(Command::Approve { plan_id, revision }), None);
                } else {
                    panel.plans.error =
                        Some("The proposal changed. Review the current revision.".into());
                    panel.plans.refresh_at = Some(Instant::now());
                    panel.plans.write_error = true;
                    panel.list_offset = 0.;
                    panel.focused = Some(back_action(panel));
                }
            }
            PlanAction::OpenLeadTerminal(id) => {
                if let Some(pane) = plans::created_goal(&panel.plans, id).and_then(|plan| {
                    plan_queries::online_lead_terminal(panel.plans.board.as_ref()?, plan)
                }) && self
                    .state
                    .active_workspace()
                    .is_some_and(|workspace| workspace.panes.contains(&pane))
                {
                    self.activate_agent_board(Action::Focus(pane));
                }
            }
            PlanAction::CopyLeadBrief(id) => {
                if let Some(workspace) = self.state.active_workspace_id
                    && let Some(plan) = plans::created_goal(&panel.plans, id)
                {
                    let brief = plan_queries::lead_brief(workspace, plan);
                    self.copy_board_text(brief, "Lead brief copied.");
                }
            }
            PlanAction::CopyLeadCommand => {
                if let Some(workspace) = self.state.active_workspace_id {
                    self.copy_board_text(
                        plan_queries::lead_command(workspace),
                        "Lead command copied.",
                    );
                }
            }
        }
    }
    fn copy_board_text(&mut self, text: String, success: &str) {
        self.state.agent_board.notice = Some(match self.write_clipboard_text(text) {
            Ok(()) => (success.into(), false),
            Err(error) => (error, true),
        });
    }
}

fn online(panel: &daedalus_ui::agent_board::AgentBoard, name: &str) -> bool {
    panel.plans.board.as_ref().is_some_and(|board| {
        board
            .participants
            .iter()
            .any(|member| member.online && member.name == name)
    })
}

fn plan_editor(
    panel: &mut daedalus_ui::agent_board::AgentBoard,
    session: Uuid,
) -> Option<&mut Editor> {
    if panel.plans.busy() {
        return None;
    }
    panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session)
}

fn current_proposal(board: &agent_plan::Board, id: Uuid, revision: u64) -> bool {
    board.active.as_ref().is_some_and(|plan| {
        plan.id == id && plan.revision == revision && plan.status == PlanStatus::AwaitingApproval
    })
}

fn editor_matches(kind: &EditorKind, board: &agent_plan::Board) -> bool {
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
        EditorKind::ConfirmPlanStopped(pane) => plan_queries::cancelled_writer_holds(board)
            .any(|hold| hold.pane == *pane && hold.can_confirm),
        _ => false,
    }
}
