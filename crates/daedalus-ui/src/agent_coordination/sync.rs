use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Reply, Request};
use daedalus_ui::agent_board::reply::{
    ReplyContext, apply_board_error, apply_board_snapshot, apply_success_follow_ups, merge_events,
    take_reply_context,
};
use daedalus_ui::agent_board::{
    self, Action, BeginOutcome, ComposeBox, Details, Dispatch, ParticipantRoster, SubmittedMessage,
};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::state::ConnectionState;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How often the open agent drawer reads its agent's terminal.
const TAIL_REFRESH: Duration = Duration::from_secs(2);

impl DaedalusApp {
    pub(crate) fn sync_agent_board_workspace(&mut self) {
        let id = self.state.active_workspace_id;
        let panel = &mut self.state.agent_board;
        if self.state.workspaces.len() < 2
            && let Some(first) = panel.workspace_picker_return.take()
        {
            panel.work_offset = first;
            if matches!(
                panel.focused,
                Some(Action::WorkspacePicker | Action::ChooseWorkspace(_))
            ) {
                panel.focused = Some(Action::Toggle);
            }
        }
        if panel.workspace != id || !panel.scope.is_current() {
            panel.scope.retire();
            let initial = panel.workspace.is_none();
            let saved = id
                .map(|id| self.preferences.workspace(id))
                .unwrap_or_default();
            self.state.sidebar.override_panel = saved.sidebar.or(if initial {
                self.state.sidebar.override_panel
            } else {
                None
            });
            *panel = agent_board::AgentBoard {
                workspace: id,
                dismissed_asks: saved.dismissed_asks,
                clock: panel.clock,
                utc_offset: panel.utc_offset,
                // The conversation opens on its newest entry.
                conversation_offset: f32::INFINITY,
                supported: panel.supported,
                plans_supported: panel.plans_supported,
                visible: if initial { panel.visible } else { None },
                focused: if initial { panel.focused.take() } else { None },
                ..Default::default()
            };
        }
    }

    pub(crate) fn poll_agent_board(&mut self, now: Instant) {
        self.sync_agent_board_workspace();
        let panel = &mut self.state.agent_board;
        if panel.notice_expires.is_some_and(|at| at <= now) {
            panel.notice_expires = None;
            if panel
                .notice
                .as_ref()
                .is_some_and(|(text, failed)| !failed && text == "Board refreshed.")
            {
                panel.notice = None;
                self.request_redraw();
            }
        }
        if self.state.connection == ConnectionState::Connected
            && self.state.agent_board.supported
            && self.state.agent_board.pending.is_none()
            && agent_board::is_visible(&self.state)
            && self.state.agent_board.refresh_at.is_none_or(|at| at <= now)
        {
            let panel = &self.state.agent_board;
            if panel.refresh_queued {
                self.start_board_check();
                self.poll_agent_plan(now);
                self.poll_agent_tail(now);
                return;
            }
            // The conversation is always on screen, so polling reads the timeline once it
            // has loaded. Its reply carries the board, so a plain board read is only needed
            // before then.
            let request = if panel.terminal_visit.is_none() && panel.timeline_loaded {
                Request::Timeline {
                    after: panel.timeline_cursor,
                }
            } else {
                Request::Board
            };
            self.request_agent_board(request);
        }
        self.poll_agent_plan(now);
        self.poll_agent_tail(now);
    }

    /// Reads the open agent drawer's terminal when its refresh is due: every two seconds
    /// while the drawer is open, when its agent is online, one read at a time. A read
    /// changes nothing on the board.
    pub(super) fn poll_agent_tail(&mut self, now: Instant) {
        let panel = &self.state.agent_board;
        if self.state.connection != ConnectionState::Connected
            || !agent_board::is_visible(&self.state)
            || panel.tail_pending.is_some()
            || panel.tail_refresh_at.is_none_or(|at| at > now)
        {
            return;
        }
        let (Some(workspace_id), Some(name)) = (panel.workspace, panel.agent_drawer.as_ref())
        else {
            return;
        };
        let Some(pane_id) = panel.snapshot.as_ref().and_then(|board| {
            board
                .participants
                .iter()
                .find(|member| member.name == *name && member.online)
                .map(|member| member.pane)
        }) else {
            // Offline: look again later, so the drawer catches the agent coming back.
            self.state.agent_board.tail_refresh_at = Some(now + TAIL_REFRESH);
            return;
        };
        let ticket = Uuid::new_v4();
        let sent = self.send_command(UiCommand::AgentTerminalTail {
            workspace_id,
            ticket,
            pane_id,
        });
        let panel = &mut self.state.agent_board;
        panel.tail_refresh_at = None;
        if sent {
            panel.tail_pending = Some(ticket);
        } else {
            panel.tail_refresh_at = Some(now + TAIL_REFRESH);
        }
    }

    /// The open agent drawer's terminal rows: kept as the drawer shows them, the last rows
    /// with controls and hidden characters taken out. A failure keeps its reason.
    pub(crate) fn receive_agent_tail(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<Vec<String>, String>,
    ) {
        let panel = &mut self.state.agent_board;
        if panel.tail_pending != Some(ticket) {
            return;
        }
        panel.tail_pending = None;
        let Some(name) = panel
            .agent_drawer
            .clone()
            .filter(|_| panel.workspace == Some(workspace))
        else {
            return;
        };
        let tail = result.map(|lines| daedalus_proto::board_copy::terminal_tail(&lines));
        if panel.tail.as_ref() != Some(&(name.clone(), tail.clone())) {
            panel.tail = Some((name, tail));
            self.request_redraw();
        }
        self.state.agent_board.tail_refresh_at = Some(Instant::now() + TAIL_REFRESH);
    }

    pub(super) fn start_board_check(&mut self) {
        let panel = &mut self.state.agent_board;
        panel.refresh_queued = false;
        panel.checking = true;
        self.request_agent_board(Request::Board);
    }

    pub(crate) fn agent_board_deadline(&self) -> Option<Instant> {
        if self.state.connection != ConnectionState::Connected
            || !agent_board::is_visible(&self.state)
        {
            return None;
        }
        let panel = &self.state.agent_board;
        let standalone = panel
            .refresh_at
            .filter(|_| panel.supported && panel.pending.is_none());
        standalone
            .into_iter()
            .chain(
                panel
                    .plans
                    .refresh_at
                    .filter(|_| panel.plans_supported && panel.plans.pending.is_none()),
            )
            .chain(
                panel
                    .tail_refresh_at
                    .filter(|_| panel.tail_pending.is_none()),
            )
            .min()
    }

    pub(super) fn request_agent_board(&mut self, request: Request) {
        self.request_with_message(request, None);
    }

    pub(super) fn request_message(&mut self, request: Request, origin: ComposeBox) {
        let draft = self.state.agent_board.compose_value(origin).to_owned();
        self.request_with_message(request, Some(SubmittedMessage { origin, draft }));
    }

    fn request_with_message(&mut self, request: Request, message: Option<SubmittedMessage>) {
        let outcome = self.state.agent_board.begin_request(
            self.state.active_workspace_id,
            self.state.connection == ConnectionState::Connected,
            request,
            message,
        );
        match outcome {
            BeginOutcome::Ignored => {}
            BeginOutcome::Redraw => self.request_redraw(),
            BeginOutcome::Busy => {
                self.show_toast("Wait for the current agent board changes to finish.", false);
            }
            BeginOutcome::Send(dispatch) => {
                let Dispatch {
                    workspace_id,
                    ticket,
                    request,
                    check,
                    scope,
                    followup,
                } = *dispatch;
                let sent = self.send_command(UiCommand::AgentBoard {
                    workspace_id,
                    ticket,
                    request,
                    check,
                    scope,
                });
                self.state.agent_board.finish_request_send(followup, sent);
            }
        }
    }

    pub(crate) fn receive_agent_detail(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        reply: Reply,
    ) {
        let panel = &mut self.state.agent_board;
        if panel.workspace != Some(workspace)
            || !panel.scope.is_current()
            || self.state.active_workspace_id != Some(workspace)
            || panel.pending != Some(ticket)
        {
            return;
        }
        match reply {
            Reply::Members {
                participants,
                orchestrator,
            } if panel.active_request == Some(Request::List) => {
                let snapshot = match panel.snapshot.clone() {
                    Some(mut board) => {
                        board.participants = participants;
                        board.orchestrator = orchestrator;
                        Some(board)
                    }
                    None => {
                        panel.participant_roster = Some(ParticipantRoster {
                            participants,
                            orchestrator,
                        });
                        None
                    }
                };
                self.complete_agent_board(workspace, ticket, Ok(snapshot));
                return;
            }
            Reply::Timeline { page }
                if matches!(panel.active_request, Some(Request::Timeline { .. })) =>
            {
                panel.timeline_loading = false;
                panel.timeline_loaded = true;
                panel.timeline_error = None;
                panel.timeline_gap |= page.gap;
                panel.timeline_cursor = merge_events(&mut panel.timeline, page);
            }
            Reply::Claimed { task: Some(task) } => {
                panel.notice = Some((format!("Claimed · {}", task.goal), false));
                if panel.editor.is_none() && panel.write_view == Some(panel.details) {
                    panel.details = Some(Details::Task(task.id));
                    panel.drawer_offset = 0.;
                    panel.focused = Some(Action::CloseDetails);
                }
            }
            Reply::Inbox { messages, .. } => {
                // The agent drawer's thread: its inbox adds what the timeline page lacks.
                if let Some(Request::Inbox { name, .. }) = &panel.active_request
                    && panel.agent_drawer.as_ref() == Some(name)
                {
                    panel.agent_inbox = Some((name.clone(), messages.events));
                }
            }
            Reply::Claimed { task: None } => {
                panel.notice = Some(("No standalone task is ready to claim.".into(), false))
            }
            _ => {}
        }
        if panel.active_request.as_ref().is_some_and(Request::is_write) {
            panel.confirmed = true;
        }
    }

    pub(crate) fn receive_agent_board(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<Board, String>,
    ) {
        self.complete_agent_board(workspace, ticket, result.map(Some));
    }

    fn complete_agent_board(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<Option<Board>, String>,
    ) {
        let visible = agent_board::is_visible(&self.state);
        let panel = &mut self.state.agent_board;
        if panel.workspace != Some(workspace)
            || !panel.scope.is_current()
            || self.state.active_workspace_id != Some(workspace)
            || panel.pending != Some(ticket)
        {
            return;
        }
        // A request whose Decline asks for a reason may have gone meanwhile: its field
        // closes, and focus moves on as when it is answered.
        let declined_elsewhere = match (&result, panel.decline_draft.as_ref()) {
            (Ok(Some(board)), Some((request, _)))
                if !board
                    .agent_requests
                    .iter()
                    .any(|asked| asked.id == *request) =>
            {
                Some(*request)
            }
            _ => None,
        };
        if let Some(request) = declined_elsewhere {
            self.forget_request(request);
        }
        let panel = &mut self.state.agent_board;
        let context = take_reply_context(panel, &result);
        let snapshot = matches!(result, Ok(Some(_)));
        match result {
            Ok(Some(board)) => apply_board_snapshot(panel, board, &context, ticket, visible),
            Ok(None) => {}
            Err(error) => apply_board_error(panel, error, &context),
        }
        if context.listing_succeeded {
            panel.participant_notice =
                Some((daedalus_proto::board_copy::TEAM_REFRESHED.into(), false));
        }
        if context.succeeded {
            apply_success_follow_ups(panel, &context, workspace);
        }
        if visible
            && panel
                .terminal_visit
                .as_ref()
                .is_some_and(|visit| visit.refresh.is_none())
        {
            panel.refresh_at = None;
        }
        self.dispatch_follow_up(context, visible);
        // The Worktrees section follows every board refresh.
        if snapshot && visible {
            self.read_team_worktrees();
        }
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    fn dispatch_follow_up(&mut self, context: ReplyContext, visible: bool) {
        let ReplyContext {
            next,
            next_message,
            queued_policy,
            roster_ready,
            failed_refresh,
            ..
        } = context;
        let panel = &mut self.state.agent_board;
        let queued_refresh = visible && panel.refresh_queued;
        let next = next
            .filter(|_| !queued_policy || visible && panel.approval_draft.is_some())
            .or_else(|| {
                (!queued_refresh && visible && roster_ready && panel.activity_refresh_pending)
                    .then_some(Request::Timeline {
                        after: panel.timeline_cursor,
                    })
            });
        if let Some(request) = next {
            if !panel.needs_review || !request.is_write() {
                self.request_with_message(request, next_message);
            } else {
                self.show_toast(
                    "The waiting agent action was not sent. Try again after refreshing.",
                    true,
                );
            }
        } else if queued_refresh {
            self.start_board_check();
        } else if failed_refresh {
            self.show_toast(
                "Operation succeeded. Refresh the Agent Board to see the latest state.",
                true,
            );
        }
    }
}
