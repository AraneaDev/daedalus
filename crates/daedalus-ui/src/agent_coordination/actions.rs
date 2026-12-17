use super::{DaedalusApp, close_goal_lead_picker_unless};
use daedalus_proto::agent_bus::{ApprovalMode, PERSON, Request};
use daedalus_proto::{PaneId, WorkspaceId};
use daedalus_ui::agent_board::plans::back_action;
use daedalus_ui::agent_board::{
    self, Action, AgentBoard, ComposeBox, ConversationFilter, DraftMode, Drawer, Editor,
    EditorKind, Field, GoalView, PlanAction, PlanView, Popover, TeamAction, WorktreeAction,
};
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::ConnectionState;
use std::time::Instant;
use uuid::Uuid;

impl DaedalusApp {
    pub(crate) fn activate_agent_board(&mut self, action: Action) {
        let visible = agent_board::is_visible(&self.state);
        if let Action::Focus(pane) = &action
            && !self.can_focus_board_pane(*pane)
        {
            return;
        }
        let workspace = self.state.active_workspace_id;
        // New goal is the Start dialog's first mode: while the dialog shows a team mode,
        // it switches modes and keeps the team draft.
        let action = if super::teams::opens_new_goal(&action)
            && self.state.agent_board.team_dialog().is_some()
        {
            Action::Team(TeamAction::Mode(DraftMode::NewGoal))
        } else {
            action
        };
        if action == Action::SetupNext {
            self.activate_setup_step(visible, workspace);
            return;
        }
        // The header's "More actions" starts on its first item.
        let menu_first = agent_board::header_menu_actions(&self.state)
            .into_iter()
            .next();
        let panel = &mut self.state.agent_board;
        let choosing_workspace =
            matches!(action, Action::WorkspacePicker | Action::ChooseWorkspace(_));
        if choosing_workspace && (!visible || self.state.workspaces.len() < 2) {
            return;
        }
        if matches!(action, Action::Edit(EditorKind::Brief(_)))
            && (panel.editor.is_some() || panel.team_draft.is_some())
        {
            return;
        }
        if blocked_while_submitting(panel, &action) {
            return;
        }
        // A choice from a menu returns focus to the button that opened the menu.
        let menu_opener = match &action {
            Action::Lead(_) | Action::SetNudges { .. } | Action::CopyBrief(_) => {
                panel.more_actions_open.clone().map(Action::AgentMenu)
            }
            Action::CheckBoard if panel.popover == Some(Popover::MoreActions) => {
                Some(Action::Popover(Some(Popover::MoreActions)))
            }
            _ => None,
        };
        if !choosing_workspace {
            close_transient_pickers(panel, &action);
        }
        match action {
            Action::WorkspacePicker => toggle_workspace_picker(panel),
            Action::ChooseWorkspace(id) => {
                if !self.choose_workspace(id, workspace) {
                    return;
                }
            }
            Action::Toggle if visible => self.close_agent_board(workspace),
            Action::Toggle => self.open_agent_board(),
            Action::SetupNext => unreachable!(),
            Action::OpenDrawer(drawer) => {
                self.open_drawer(drawer);
                return;
            }
            Action::CloseDrawer => {
                if !self.close_drawer(workspace) {
                    return;
                }
            }
            Action::Popover(popover) => {
                if !toggle_popover(panel, visible, popover, menu_first) {
                    return;
                }
            }
            Action::Attention(target) => {
                let Some(route) = target.resolve(&self.state) else {
                    return;
                };
                if !matches!(route, Action::Focus(_)) {
                    self.state.agent_board.attention_return = Some(target);
                }
                self.activate_agent_board(route);
                return;
            }
            Action::AttentionBack => attention_back(panel),
            Action::Team(action) => {
                self.activate_team(action, visible);
                return;
            }
            Action::AgentRequest(action) => self.activate_request(action, visible),
            Action::Worktree(action) => self.activate_worktree(action, visible),
            Action::Plan(action) => self.activate_plan(action),
            Action::Edit(kind) if kind.is_plan() => self.open_plan_editor(kind),
            Action::Conversation(filter) => {
                // "Show all in Conversation" sits in Work, beside a drawer that hides the
                // conversation it filters.
                if visible {
                    let _ = self.uncover_conversation();
                }
                select_conversation(&mut self.state.agent_board, visible, filter);
            }
            Action::ConversationAgentPicker => toggle_agent_picker(panel, visible),
            Action::ComposeField => {
                if visible {
                    panel.focused = Some(Action::ComposeField);
                }
            }
            Action::SetCompose(text) => {
                if visible {
                    panel.set_compose(String::new());
                    panel.compose_insert(ComposeBox::Conversation, &text);
                    panel.focused = Some(Action::ComposeField);
                }
            }
            Action::SendConversation => self.send_conversation(visible),
            Action::AgentMenu(name) => toggle_agent_menu(panel, visible, name),
            Action::ThreadField => {
                if visible && panel.agent_drawer.is_some() {
                    panel.focused = Some(Action::ThreadField);
                }
            }
            Action::SetThread(text) => {
                if visible && panel.agent_drawer.is_some() {
                    panel.set_box(ComposeBox::Thread, String::new());
                    panel.compose_insert(ComposeBox::Thread, &text);
                    panel.focused = Some(Action::ThreadField);
                }
            }
            Action::SendThread => self.send_thread(visible),
            Action::ToggleFold(sequence) => {
                if visible {
                    if !panel.folded_open.remove(&sequence) {
                        panel.folded_open.insert(sequence);
                    }
                    panel.focused = Some(Action::ToggleFold(sequence));
                }
            }
            Action::RefreshActivity => {
                let after = panel.timeline_cursor;
                self.request_agent_board(Request::Timeline { after });
            }
            Action::CheckBoard => {
                // Without a board yet, Refresh board also lists the agents, so the Team
                // column fills while the board read is failing.
                let roster = visible && panel.supported && panel.snapshot.is_none();
                let checked = self.check_board(visible);
                if roster {
                    self.request_agent_board(Request::List);
                }
                if !checked {
                    return;
                }
            }
            Action::Edit(kind) => self.open_editor(kind),
            Action::Field(field, session) => select_editor_field(panel, field, session),
            Action::SetField(field, session, text) => {
                set_editor_field(panel, field, session, text);
            }
            Action::SetOutcome(outcome) => {
                if let Some(editor) = panel.editor.as_mut() {
                    editor.outcome = outcome;
                }
            }
            Action::CancelEdit => {
                if !self.cancel_edit(workspace) {
                    return;
                }
            }
            Action::Submit
                if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind.is_plan()) =>
            {
                self.submit_plan_editor();
            }
            Action::ParticipantPicker(field, session) => {
                toggle_participant_picker(panel, field, session);
            }
            Action::SelectParticipant(field, session, name) => {
                select_participant(panel, field, session, name);
            }
            Action::Submit => {
                if !self.submit_editor() {
                    return;
                }
            }
            Action::FilterWork(name) => {
                if !filter_tasks(panel, name) {
                    return;
                }
            }
            Action::ExpandNeedsYou => {
                // Focus lands on the first decision Show all revealed.
                let first = agent_board::needs_you_first_hidden(&self.state);
                let panel = &mut self.state.agent_board;
                panel.needs_you_expanded = true;
                panel.focused = first.or_else(|| Some(panel.region_focus()));
            }
            Action::DismissAsk(sequence) => self.dismiss_ask(sequence),
            Action::ReplyTo(name) => self.reply_to(name, visible),
            Action::TaskDetails(task) => self.open_task_details(task),
            Action::ResultDetails(sequence) => self.open_result_details(sequence),
            Action::CloseDetails => self.close_task_details(),
            Action::ConfirmCancel { task, redispatch } => {
                self.confirm_task_cancellation(task, redispatch);
            }
            Action::CancelTask { task, redispatch } => {
                if panel.pending.is_some() || panel.needs_review {
                    return;
                }
                self.cancel_reviewed_task(task, redispatch);
            }
            Action::FollowUp(sequence) => self.open_task_follow_up(sequence),
            // Asking focuses "Keep", so a second Enter does not remove anyone; keeping
            // returns focus to the menu the question came from.
            Action::ConfirmLeave(Some(name)) => {
                panel.confirm_leave = Some(name);
                panel.focused = Some(Action::ConfirmLeave(None));
            }
            Action::ConfirmLeave(None) => {
                if let Some(kept) = panel.confirm_leave.take() {
                    panel.focused = Some(Action::AgentMenu(kept));
                }
            }
            Action::Mode(mode) => {
                if !draft_mode(panel, visible, mode) {
                    return;
                }
            }
            Action::SaveMode => {
                if !self.save_mode(visible) {
                    return;
                }
            }
            Action::Focus(pane) => self.focus_pane(pane),
            Action::CopyBrief(brief) => self.copy_board_text(brief, "Brief copied."),
            request => {
                let request = match request {
                    Action::Lead(name) => Request::SelectOrchestrator { name },
                    Action::SetNudges { name, enabled } => Request::SetNudges { name, enabled },
                    Action::Approve(task) => Request::Approve { task },
                    Action::Reject(task) => Request::Reject { task },
                    Action::Request(request) => request,
                    _ => unreachable!(),
                };
                self.request_agent_board(request);
            }
        }
        if let Some(opener) = menu_opener {
            self.state.agent_board.focused = Some(opener);
        }
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    /// Whether `Action::Focus(pane)` may run: the board is visible and the pane is in the
    /// active workspace.
    pub(super) fn can_focus_board_pane(&self, pane: PaneId) -> bool {
        agent_board::is_visible(&self.state)
            && self
                .state
                .active_workspace()
                .is_some_and(|workspace| workspace.panes.contains(&pane))
    }

    /// Runs `Action::Field` with the steps `activate_agent_board` applies to it.
    pub(super) fn activate_editor_field(&mut self, field: Field, session: Uuid) {
        let action = Action::Field(field, session);
        let panel = &mut self.state.agent_board;
        if blocked_while_submitting(panel, &action) {
            return;
        }
        close_transient_pickers(panel, &action);
        select_editor_field(panel, field, session);
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    /// Handles `SetupNext`, which never reaches the main dispatch.
    fn activate_setup_step(&mut self, visible: bool, workspace: Option<WorkspaceId>) {
        let panel = &self.state.agent_board;
        if !visible || workspace != panel.workspace || panel.workspace_picker_return.is_some() {
            return;
        }
        let goal = panel.plans.view == Some(agent_board::PlanView::Overview)
            || (!panel.supported && panel.plans.view.is_none());
        if !self.setup_next_allowed(goal) {
            return;
        }
        let step = panel
            .snapshot
            .as_ref()
            .map_or(agent_board::SetupStep::OpenAgent, |snapshot| {
                agent_board::setup_step(&self.state, snapshot, goal)
            });
        let focus = match step {
            agent_board::SetupStep::OpenAgent => {
                self.open_agent_picker();
                return;
            }
            agent_board::SetupStep::Register(pane) => Action::Edit(EditorKind::Join(pane)),
            agent_board::SetupStep::ChooseOrchestrator(name) => Action::Lead(name),
            agent_board::SetupStep::Reconnect(name) => Action::Edit(EditorKind::Reconnect(name)),
        };
        if matches!(focus, Action::Edit(EditorKind::Join(_))) {
            self.activate_agent_board(focus);
        } else {
            self.focus_agent_board(focus);
        }
    }

    fn setup_next_allowed(&self, goal: bool) -> bool {
        let panel = &self.state.agent_board;
        !(panel.editor.is_some()
            || panel.details.is_some()
            || if goal {
                !panel.plans_supported
                    || panel.plans.error.is_some()
                    || panel
                        .plans
                        .board
                        .as_ref()
                        .is_none_or(|board| board.active.is_some())
                    || agent_board::plans::can_create(&self.state)
            } else {
                panel.plans.view.is_some()
                    || panel.snapshot.as_ref().is_none_or(|board| {
                        board
                            .orchestrator
                            .as_deref()
                            .is_some_and(|name| board.participant_online(name))
                    })
            })
    }

    // The arm helpers that return `bool` return false where their arm used to return early,
    // so `activate_agent_board` still skips its closing focus sync and redraw.
    fn choose_workspace(&mut self, id: WorkspaceId, workspace: Option<WorkspaceId>) -> bool {
        let panel = &mut self.state.agent_board;
        if panel.workspace_picker_return.is_none()
            || !self
                .state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == id)
        {
            return false;
        }
        if workspace == Some(id) {
            toggle_workspace_picker(&mut self.state.agent_board);
        } else {
            self.activate_workspace(id);
        }
        true
    }

    fn close_agent_board(&mut self, workspace: Option<WorkspaceId>) {
        let panel = &mut self.state.agent_board;
        let restore = panel.return_to.take();
        panel.visible = Some(false);
        panel.terminal_visit = None;
        panel.workspace_picker_return = None;
        panel.refresh_queued = false;
        panel.activity_refresh_pending = false;
        panel.clear_drawer_openers();
        panel.focused = None;
        panel.details = None;
        panel.attention_return = None;
        panel.plans.view = None;
        panel.editor = None;
        panel.suspended_goal = None;
        panel.discard_approval_draft();
        if let Some(pane) = restore.filter(|pane| Some(*pane) != self.state.focused_pane_id()) {
            self.activate_session(HitTarget::SelectSession(pane));
        }
        if let Some(id) = workspace {
            self.resume_setup_installer_review(id);
        }
        self.schedule_resize_flush();
        if self
            .state
            .inbox
            .return_from
            .take()
            .is_some_and(|id| Some(id) == workspace)
        {
            self.open_inbox();
        }
    }

    fn open_drawer(&mut self, drawer: Drawer) {
        let route = match drawer {
            Drawer::Task(task) => Action::TaskDetails(task),
            Drawer::Result(sequence) => Action::ResultDetails(sequence),
            Drawer::Goal(view) => {
                // What opened the drawer gets focus back when it closes; switching between
                // the plan and the history inside it keeps that.
                let panel = &mut self.state.agent_board;
                if panel.plans.view.is_none() {
                    panel.push_drawer_opener(Action::OpenDrawer(Drawer::Goal(view.clone())));
                }
                Action::Plan(PlanAction::Open(match view {
                    GoalView::Plan(id) => PlanView::Plan(id),
                    GoalView::History => PlanView::Overview,
                }))
            }
            Drawer::Edit(kind) => Action::Edit(kind),
            Drawer::Team => Action::Team(TeamAction::Open(DraftMode::Team)),
            Drawer::Agent(name) => {
                self.open_agent_drawer(name);
                return;
            }
        };
        self.activate_agent_board(route);
    }

    /// Opens an agent's drawer in place of any other: its terminal tail is read now and
    /// every two seconds after, and its inbox once.
    fn open_agent_drawer(&mut self, name: String) {
        if !agent_board::is_visible(&self.state) {
            return;
        }
        let panel = &mut self.state.agent_board;
        if !panel
            .snapshot
            .as_ref()
            .is_some_and(|board| board.participants.iter().any(|member| member.name == name))
        {
            return;
        }
        if panel.agent_drawer.as_ref() != Some(&name) {
            panel.push_drawer_opener(Action::OpenDrawer(Drawer::Agent(name.clone())));
        }
        panel.editor = None;
        panel.suspended_goal = None;
        panel.details = None;
        panel.plans.view = None;
        panel.attention_return = None;
        if panel.agent_drawer.as_ref() != Some(&name) {
            panel.close_agent_drawer();
            panel.set_box(ComposeBox::Thread, String::new());
        }
        panel.agent_drawer = Some(name.clone());
        panel.tail_refresh_at = Some(Instant::now());
        panel.drawer_offset = 0.;
        panel.focused = Some(Action::CloseDrawer);
        self.request_agent_board(Request::Inbox { name, after: 0 });
        self.poll_agent_tail(Instant::now());
        self.request_redraw();
    }

    /// Sends what the agent drawer's box holds, as the person, to that agent. Like the
    /// conversation box, one message at a time.
    fn send_thread(&mut self, visible: bool) {
        let panel = &mut self.state.agent_board;
        if !visible || panel.agent_drawer.is_none() {
            return;
        }
        panel.focused = Some(Action::ThreadField);
        if person_message_in_flight(panel) {
            return;
        }
        if let Some(request) = panel.thread_request() {
            panel.thread_error = None;
            self.request_message(request, ComposeBox::Thread);
        }
    }

    /// Closes whatever the drawer shows and returns focus to what opened it.
    fn close_drawer(&mut self, workspace: Option<WorkspaceId>) -> bool {
        let panel = &mut self.state.agent_board;
        if panel.editor.is_some() {
            return self.cancel_edit(workspace);
        }
        if panel.plans.view.take().is_some() {
            panel.drawer_offset = 0.;
            if !panel.restore_attention_focus() {
                panel.focused = Some(
                    panel
                        .pop_drawer_opener()
                        .unwrap_or_else(|| panel.goal_line_action()),
                );
            }
            return true;
        }
        if panel.details.is_some() {
            self.close_task_details();
            return true;
        }
        if panel.agent_drawer.is_some() {
            panel.close_agent_drawer();
            panel.drawer_offset = 0.;
            panel.focused = Some(
                panel
                    .pop_drawer_opener()
                    .unwrap_or_else(|| panel.region_focus()),
            );
            return true;
        }
        false
    }

    /// Closes every drawer layer that covers the conversation, innermost first and each the
    /// way Escape closes it, so focus can move into the conversation. What the drawer would
    /// return focus to is dropped: the caller moves focus on. Returns whether the
    /// conversation is uncovered; a layer that does not close leaves it covered and keeps
    /// its opener.
    fn uncover_conversation(&mut self) -> bool {
        let multiple_workspaces = self.state.workspaces.len() > 1;
        // A layer that does not close, such as an editor restoring its draft, still ends
        // the walk.
        for _ in 0..8 {
            let panel = &self.state.agent_board;
            if panel.drawer().is_none() {
                break;
            }
            let escape = panel.escape_action(multiple_workspaces);
            if escape == Action::Toggle {
                break;
            }
            self.activate_agent_board(escape);
        }
        let panel = &mut self.state.agent_board;
        let uncovered = panel.drawer().is_none();
        if uncovered {
            panel.clear_drawer_openers();
        }
        uncovered
    }

    /// Hides a question to the person on this device; the workspace remembers it.
    fn dismiss_ask(&mut self, sequence: u64) {
        use daedalus_ui::view_preferences::DISMISSED_ASKS_KEPT;
        // Focus moves to the next row, or the one before, so the keyboard keeps its place.
        let next = agent_board::needs_you_neighbour(&self.state, &Action::DismissAsk(sequence));
        let panel = &mut self.state.agent_board;
        if !panel.dismissed_asks.contains(&sequence) {
            panel.dismissed_asks.push(sequence);
            let excess = panel
                .dismissed_asks
                .len()
                .saturating_sub(DISMISSED_ASKS_KEPT);
            panel.dismissed_asks.drain(..excess);
        }
        panel.focused = next.or_else(|| Some(panel.region_focus()));
        let dismissed = panel.dismissed_asks.clone();
        self.save_workspace_view(|view| view.dismissed_asks = dismissed);
    }

    /// Starts a message to the agent that asked: the box names it, and takes focus.
    fn reply_to(&mut self, name: String, visible: bool) {
        if !visible {
            return;
        }
        // A drawer layer that refuses to close keeps the box hidden: the draft stays as it
        // is rather than filling a box nobody sees.
        if !self.uncover_conversation() {
            return;
        }
        let panel = &mut self.state.agent_board;
        panel.set_compose(format!("@{name} "));
        panel.focused = Some(Action::ComposeField);
    }

    /// Sends what the box holds: to the agent it names first, or to the whole team.
    fn send_conversation(&mut self, visible: bool) {
        let panel = &mut self.state.agent_board;
        if !visible {
            return;
        }
        panel.focused = Some(Action::ComposeField);
        if person_message_in_flight(panel) {
            return;
        }
        match panel.compose_request() {
            None => {}
            Some(Err(refusal)) => panel.conversation_error = Some(refusal),
            Some(Ok(request)) => {
                panel.conversation_error = None;
                self.request_message(request, ComposeBox::Conversation);
            }
        }
    }

    fn check_board(&mut self, visible: bool) -> bool {
        let panel = &mut self.state.agent_board;
        if !visible
            || self.state.connection != ConnectionState::Connected
            || !panel.can_refresh_board()
        {
            return false;
        }
        panel.notice = None;
        if panel.plans_supported {
            panel.plans.refresh_at = Some(Instant::now());
            panel.plans.checking = !panel.supported
                || panel.plans.view.is_some()
                || panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind.is_plan());
        }
        if panel.supported {
            match &panel.active_request {
                Some(Request::Board) => panel.checking = true,
                Some(_) => panel.refresh_queued = true,
                None => self.start_board_check(),
            }
        }
        self.poll_agent_plan(Instant::now());
        true
    }

    fn open_editor(&mut self, kind: EditorKind) {
        let panel = &mut self.state.agent_board;
        if let Some(snapshot) = panel.snapshot.as_ref() {
            let opener = Action::Edit(kind.clone());
            let editor = Editor::new(kind, snapshot);
            // The control that opened the drawer takes focus back when it closes.
            panel.push_drawer_opener(opener);
            panel.focused = match editor.kind {
                EditorKind::Dispatch => Some(Action::ParticipantPicker(Field::To, editor.session)),
                _ => editor
                    .fields()
                    .first()
                    .map(|field| Action::Field(*field, editor.session)),
            };
            panel.editor = Some(editor);
            panel.drawer_offset = 0.;
            if !panel.needs_review {
                panel.error = None;
            }
        }
    }

    fn cancel_edit(&mut self, workspace: Option<WorkspaceId>) -> bool {
        let panel = &mut self.state.agent_board;
        if panel.restore_goal_draft(workspace) {
            self.request_redraw();
            return false;
        }
        let closed_editor = panel.editor.take();
        let plan_editor = closed_editor
            .as_ref()
            .is_some_and(|editor| editor.kind.is_plan());
        let goal_editor = closed_editor.is_some_and(|editor| editor.kind == EditorKind::NewGoal);
        if goal_editor {
            // Closing New goal closes the Start dialog, team draft and all.
            panel.team_draft = None;
        }
        panel.drawer_offset = 0.;
        // The editor's own opener goes whichever way focus returns, so it never lingers over
        // the opener of the drawer beneath. Plan editors other than New goal record none.
        let opener = if plan_editor && !goal_editor {
            None
        } else {
            panel.pop_drawer_opener()
        };
        if plan_editor && panel.plans.view.is_some() {
            panel.focused = Some(back_action(panel));
        } else if !panel.restore_attention_focus() {
            panel.focused = Some(if plan_editor && !goal_editor {
                back_action(panel)
            } else if panel.details.is_some() {
                // The editor opened over the details: focus returns to the control that
                // opened it (and the details' own opener comes back beneath).
                opener.unwrap_or(Action::CloseDetails)
            } else {
                opener.unwrap_or_else(|| panel.region_focus())
            });
        }
        true
    }

    fn submit_editor(&mut self) -> bool {
        let panel = &mut self.state.agent_board;
        if let Some(editor) = panel.editor.as_mut()
            && matches!(editor.kind, EditorKind::Brief(_))
        {
            let text = editor.value(Field::Brief);
            if text.trim().is_empty() {
                editor.error = Some("Enter a brief.".into());
            } else {
                let text = text.to_owned();
                self.copy_board_text(text, "Brief copied.");
            }
            return true;
        }
        if panel.needs_review || panel.pending.is_some() {
            return false;
        }
        if let Some(editor) = panel.editor.as_mut()
            && let Some(board) = &panel.snapshot
        {
            match editor.refresh_policy(board).and_then(|()| editor.request()) {
                Ok(request) => {
                    panel.submitted_editor = Some(editor.session);
                    self.request_agent_board(request);
                    let panel = &mut self.state.agent_board;
                    if panel.editor_submitting() {
                        panel.focused = Some(Action::CancelEdit);
                        panel.drawer_offset = 0.;
                    }
                }
                Err(error) => {
                    editor.error = Some(error);
                    if matches!(
                        panel.focused,
                        Some(Action::ParticipantPicker(..) | Action::SelectParticipant(..))
                    ) {
                        // Picker focus would scroll back past the error.
                        panel.focused = Some(Action::Submit);
                    }
                    panel.drawer_offset = f32::MAX;
                }
            }
        }
        true
    }

    fn save_mode(&mut self, visible: bool) -> bool {
        let panel = &mut self.state.agent_board;
        if !visible || panel.editor.is_some() {
            return false;
        }
        let Some(draft) = panel.approval_draft else {
            return false;
        };
        if panel.active_request.as_ref().is_some_and(Request::is_write)
            || panel.deferred.as_ref().is_some_and(Request::is_write)
        {
            return false;
        }
        if panel
            .snapshot
            .as_ref()
            .is_none_or(|board| board.mode != draft.reviewed)
        {
            panel.error = Some(
                "The approval policy changed. Review the current policy before saving.".into(),
            );
        } else {
            panel.focused = Some(Action::SaveMode);
            self.request_agent_board(Request::SetApprovalMode { mode: draft.mode });
        }
        true
    }

    pub(super) fn focus_pane(&mut self, pane: PaneId) {
        let panel = &mut self.state.agent_board;
        let context = panel.snapshot.as_ref().and_then(|board| {
            let member = board
                .participants
                .iter()
                .find(|member| member.pane == pane)?;
            let task = match panel.details {
                Some(agent_board::Details::Task(id)) => {
                    board.task(id).filter(|task| task.to == member.name)
                }
                _ => None,
            };
            Some(task.map_or_else(
                || member.name.clone(),
                |task| format!("{} · {}", member.name, task.goal),
            ))
        });
        panel.terminal_visit = Some(agent_board::TerminalVisit {
            pane,
            context,
            details: panel.details,
            attention: panel.attention_return.clone(),
            team_offset: panel.team_offset,
            work_offset: panel.work_offset,
            conversation_offset: panel.conversation_offset,
            drawer_offset: panel.drawer_offset,
            refresh: None,
        });
        panel.attention_return = None;
        panel.focused = None;
        panel.visible = Some(false);
        panel.editor = None;
        panel.suspended_goal = None;
        panel.discard_approval_draft();
        panel.details = None;
        self.activate_session(HitTarget::SelectSession(pane));
    }
}

/// One message at a time: a second Enter or click while the first is on its way, or
/// waiting behind another read, sends nothing.
fn person_message_in_flight(panel: &AgentBoard) -> bool {
    let in_flight = |request: &Option<Request>| matches!(request, Some(Request::Send { from, .. }) if from == PERSON);
    in_flight(&panel.active_request) || in_flight(&panel.deferred)
}

/// Opens or closes the agent drawer's "More actions" menu. Opening it focuses its first
/// item; closing it returns focus to the button.
fn toggle_agent_menu(panel: &mut AgentBoard, visible: bool, name: String) {
    if !visible || panel.agent_drawer.as_ref() != Some(&name) {
        return;
    }
    if panel.more_actions_open.take().is_some() {
        panel.focused = Some(Action::AgentMenu(name));
        return;
    }
    let Some(member) = panel
        .snapshot
        .as_ref()
        .and_then(|board| board.participants.iter().find(|member| member.name == name))
    else {
        return;
    };
    let lead = panel
        .snapshot
        .as_ref()
        .is_some_and(|board| board.orchestrator.as_ref() == Some(&name));
    panel.focused = Some(if member.online && !lead {
        Action::Lead(name.clone())
    } else {
        Action::SetNudges {
            name: name.clone(),
            enabled: !member.nudges,
        }
    });
    panel.confirm_leave = None;
    panel.more_actions_open = Some(name);
}

fn toggle_workspace_picker(panel: &mut AgentBoard) {
    if let Some(first) = panel.workspace_picker_return.take() {
        panel.work_offset = first;
    } else {
        panel.workspace_picker_return = Some(std::mem::take(&mut panel.work_offset));
    }
    panel.focused = Some(Action::WorkspacePicker);
}

/// Opens or closes a header popover. Closing the policy popover without saving drops the
/// choice it held; focus returns to the control that opened it.
fn toggle_popover(
    panel: &mut AgentBoard,
    visible: bool,
    popover: Option<Popover>,
    menu_first: Option<Action>,
) -> bool {
    // The control that opened a popover closes it again.
    let popover = popover.filter(|open| panel.popover != Some(*open));
    if !visible || panel.popover == popover {
        return false;
    }
    if panel.popover == Some(Popover::Policy) {
        panel.discard_approval_draft();
    }
    let opener = panel.popover.take().map(|open| match open {
        Popover::RemoveWorktree => panel.worktree_removal.take().map_or_else(
            || panel.region_focus(),
            |removal| Action::Worktree(WorktreeAction::Remove(removal.reviewed.path)),
        ),
        _ => Action::Popover(Some(open)),
    });
    panel.popover = popover;
    panel.focused = match popover {
        Some(Popover::Policy) => {
            let Some(mode) = panel.snapshot.as_ref().map(|board| board.mode) else {
                panel.popover = None;
                return false;
            };
            Some(Action::Mode(
                panel.approval_draft.map_or(mode, |draft| draft.mode),
            ))
        }
        Some(Popover::MoreActions) => Some(menu_first.unwrap_or(Action::Toggle)),
        // Stop team and a worktree removal ask from their own controls; this path only
        // closes them.
        Some(Popover::StopTeam | Popover::RemoveWorktree) => {
            panel.popover = None;
            return false;
        }
        None => opener,
    };
    true
}

fn attention_back(panel: &mut AgentBoard) {
    if panel.editor.is_none()
        && daedalus_ui::agent_board::plans::returns_to_attention(panel)
        && panel.restore_attention_focus()
    {
        panel.plans.view = None;
    }
}

/// Applies a conversation filter: a kind from the filter buttons, an agent from the open
/// picker, or an agent's thread from its card. A choice from the picker closes it and
/// returns focus to it; any other keeps focus where it was chosen. The picker's rows keep
/// the kind that is showing, so a different kind is a pick from the filter buttons.
fn select_conversation(panel: &mut AgentBoard, visible: bool, filter: ConversationFilter) {
    if !visible {
        return;
    }
    let from_picker = panel.agent_picker_open && filter.kind == panel.conversation.kind;
    panel.agent_picker_open = false;
    panel.focused = Some(if from_picker {
        Action::ConversationAgentPicker
    } else {
        Action::Conversation(filter.clone())
    });
    if from_picker || filter != panel.conversation {
        panel.conversation = filter;
        // The feed opens on its newest entry again.
        panel.conversation_offset = f32::INFINITY;
    }
}

/// Opens or closes the Agent picker. Its list heads the feed, so the feed shows its top
/// while the list is open and its newest entry again once it closes.
fn toggle_agent_picker(panel: &mut AgentBoard, visible: bool) {
    if visible {
        panel.agent_picker_open = !panel.agent_picker_open;
        panel.focused = Some(Action::ConversationAgentPicker);
        panel.conversation_offset = if panel.agent_picker_open {
            0.
        } else {
            f32::INFINITY
        };
    }
}

fn set_editor_field(panel: &mut AgentBoard, field: Field, session: Uuid, text: String) {
    if let Some(editor) = panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session)
    {
        editor.set_value(field, text);
        panel.focused = Some(Action::Field(field, session));
    }
}

fn toggle_participant_picker(panel: &mut AgentBoard, field: Field, session: Uuid) {
    if let Some(editor) = panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session && editor.kind.has_participant_picker(field))
    {
        editor.open_participant_picker =
            (editor.open_participant_picker != Some(field)).then_some(field);
        panel.focused = Some(Action::ParticipantPicker(field, session));
    }
}

fn select_participant(panel: &mut AgentBoard, field: Field, session: Uuid, name: String) {
    if let Some(editor) = panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session && editor.open_participant_picker == Some(field))
        && panel.snapshot.as_ref().is_some_and(|board| {
            editor
                .kind
                .participants(field, board)
                .any(|member| member.name == name)
        })
    {
        editor.set_value(field, name);
        editor.open_participant_picker = None;
        panel.focused = Some(Action::ParticipantPicker(field, session));
    }
}

// `filter_tasks` and `draft_mode` return false where their arm used to return early.
/// Filters the work to one agent; that agent's card again, or Show all, clears it. Focus
/// stays on, or returns to, the agent's card.
fn filter_tasks(panel: &mut AgentBoard, name: Option<String>) -> bool {
    if name.as_ref().is_some_and(|name| {
        !panel
            .snapshot
            .as_ref()
            .is_some_and(|board| board.participants.iter().any(|member| member.name == *name))
    }) {
        return false;
    }
    let card = name.clone().or_else(|| panel.work_filter.clone());
    let name = name.filter(|name| panel.work_filter.as_ref() != Some(name));
    panel.focused = Some(match card {
        Some(card) => Action::FilterWork(Some(card)),
        None => panel.region_focus(),
    });
    panel.attention_return = None;
    panel.work_filter = name;
    panel.details = None;
    panel.work_offset = 0.;
    true
}

fn draft_mode(panel: &mut AgentBoard, visible: bool, mode: ApprovalMode) -> bool {
    if !visible
        || panel.editor.is_some()
        || panel.active_request.as_ref().is_some_and(Request::is_write)
        || panel.deferred.as_ref().is_some_and(Request::is_write)
    {
        return false;
    }
    let Some(reviewed) = panel.snapshot.as_ref().map(|board| board.mode) else {
        return false;
    };
    panel.approval_draft =
        (mode != reviewed).then_some(agent_board::ApprovalDraft { mode, reviewed });
    panel.focused = Some(Action::Mode(mode));
    if !panel.needs_review {
        panel.notice = None;
    }
    true
}

fn select_editor_field(panel: &mut AgentBoard, field: Field, session: Uuid) {
    if let Some(editor) = panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session)
    {
        if panel.focused.as_ref() != Some(&Action::Field(field, session)) {
            editor.select_all(field);
        }
        panel.focused = Some(Action::Field(field, session));
    }
}

fn blocked_while_submitting(panel: &AgentBoard, action: &Action) -> bool {
    panel.editor_submitting()
        && matches!(
            action,
            Action::Field(..)
                | Action::SetField(..)
                | Action::ParticipantPicker(..)
                | Action::SelectParticipant(..)
                | Action::SetOutcome(_)
        )
}

fn close_transient_pickers(panel: &mut AgentBoard, action: &Action) {
    if !matches!(
        action,
        Action::ConfirmLeave(_) | Action::Request(Request::Leave { .. })
    ) {
        panel.confirm_leave = None;
    }
    if !matches!(
        action,
        Action::ConversationAgentPicker | Action::Conversation(_)
    ) && std::mem::take(&mut panel.agent_picker_open)
    {
        panel.conversation_offset = f32::INFINITY;
    }
    // The removal confirmation keeps its popover while the person ticks its choices.
    let removal_choice = matches!(action, Action::Worktree(choice) if *choice != WorktreeAction::Toggle)
        && panel.popover == Some(Popover::RemoveWorktree);
    if !matches!(
        action,
        Action::Popover(_) | Action::Mode(_) | Action::SaveMode
    ) && !removal_choice
    {
        match panel.popover.take() {
            Some(Popover::Policy) => panel.discard_approval_draft(),
            Some(Popover::RemoveWorktree) => panel.worktree_removal = None,
            _ => {}
        }
    }
    if !matches!(
        action,
        Action::Worktree(
            WorktreeAction::RemoveAllClean
                | WorktreeAction::ConfirmRemoveAllClean
                | WorktreeAction::Cancel
        )
    ) {
        panel.confirm_remove_clean = false;
    }
    if !matches!(action, Action::AgentMenu(_)) {
        panel.more_actions_open = None;
    }
    // One drawer at a time: another drawer, or an editor, replaces the agent's.
    if matches!(
        action,
        Action::TaskDetails(_)
            | Action::ResultDetails(_)
            | Action::Edit(_)
            | Action::FollowUp(_)
            | Action::Plan(PlanAction::Open(_) | PlanAction::NewGoal)
            | Action::OpenDrawer(
                Drawer::Task(_) | Drawer::Result(_) | Drawer::Goal(_) | Drawer::Edit(_)
            )
    ) {
        panel.close_agent_drawer();
    }
    // Another drawer replaces the Start dialog; its own New goal mode does not.
    if matches!(
        action,
        Action::TaskDetails(_)
            | Action::ResultDetails(_)
            | Action::Edit(_)
            | Action::FollowUp(_)
            | Action::Plan(PlanAction::Open(_))
            | Action::OpenDrawer(
                Drawer::Task(_)
                    | Drawer::Result(_)
                    | Drawer::Goal(_)
                    | Drawer::Edit(_)
                    | Drawer::Agent(_)
            )
    ) && !super::teams::opens_new_goal(action)
    {
        panel.team_draft = None;
    }
    if matches!(
        action,
        Action::OpenDrawer(_)
            | Action::TaskDetails(_)
            | Action::FilterWork(_)
            | Action::ResultDetails(_)
    ) {
        panel.terminal_visit = None;
    }
    close_goal_lead_picker_unless(&mut panel.editor, action);
}

impl DaedalusApp {
    /// Called only after a new Board and plan read still contains this target.
    pub(crate) fn open_inbox_decision(&mut self, target: daedalus_ui::state::inbox::Target) {
        use daedalus_ui::state::inbox::Destination;
        let id = target.workspace;
        let Some(snapshot) = self.state.inbox.panel(id) else {
            return;
        };
        let visible = &self.state.agent_board;
        if visible.editor.is_some()
            || visible.team_draft.is_some()
            || visible.plans.busy()
            || visible
                .active_request
                .as_ref()
                .is_some_and(Request::is_write)
        {
            self.state.inbox.notice = Some("Finish your Board changes first");
            return;
        }
        let board = snapshot.snapshot.clone();
        let plans = snapshot.plans.board.clone();
        self.state.action_palette.close();
        self.activate_workspace(id);
        self.open_agent_board();
        let panel = &mut self.state.agent_board;
        panel.snapshot = board;
        panel.plans.board = plans;
        // Retire any visible read started before the revalidation and
        // continue polling after the expanded history, including old results.
        panel.abandon_request();
        panel.plans.pending = None;
        panel.timeline = panel
            .snapshot
            .as_ref()
            .map(|board| board.recent.clone())
            .unwrap_or_default();
        panel.timeline_loaded = true;
        panel.timeline_loading = false;
        panel.timeline_cursor = panel.timeline.last().map_or(0, |event| event.sequence);
        panel.timeline_error = None;
        panel.terminal_visit = None;
        panel.close_agent_drawer();
        panel.plans.view = None;
        panel.details = None;
        self.state.inbox.return_from = Some(id);
        match target.destination {
            Destination::Decision(target) => {
                if let Some(action) = target.resolve(&self.state) {
                    match action {
                        // Dismiss and Focus are row buttons. Leave the choice to the person.
                        Action::DismissAsk(_) => self.focus_agent_board(action),
                        Action::Focus(_) => self.focus_agent_board(Action::Attention(target)),
                        _ => self.activate_agent_board(Action::Attention(target)),
                    }
                }
            }
            Destination::Completion(receipt) => {
                self.open_result_details(receipt.0);
                if self.state.agent_board.drawer() == Some(Drawer::Result(receipt.0))
                    && self.state.agent_board_visible()
                {
                    self.state.inbox.mark_read(id, receipt);
                    self.state.rebuild_inbox();
                }
            }
            _ => {}
        }
        self.request_redraw();
    }
}
