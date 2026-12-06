use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Reply, Request};
use daedalus_ui::agent_board::reply::{
    apply_board_error, apply_board_snapshot, merge_events, take_reply_context,
};
use daedalus_ui::agent_board::{
    self, Action, BeginOutcome, Details, Dispatch, Editor, Field, InboxReceipt, ParticipantRoster,
    Tab,
};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::state::ConnectionState;
use std::time::Instant;
use uuid::Uuid;

impl DaedalusApp {
    pub(super) fn sync_agent_board_workspace(&mut self) {
        let id = self.state.active_workspace_id;
        let panel = &mut self.state.agent_board;
        if self.state.workspaces.len() < 2
            && let Some(first) = panel.workspace_picker_return.take()
        {
            panel.list_offset = first;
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
            let inbox_selections = std::mem::take(&mut panel.inbox_selections);
            let inbox_member = id
                .and_then(|id| inbox_selections.get(&id).cloned())
                .or(saved.board_inbox);
            *panel = agent_board::AgentBoard {
                workspace: id,
                inbox_member,
                inbox_selections,
                supported: panel.supported,
                plans_supported: panel.plans_supported,
                visible: if initial { panel.visible } else { None },
                focused: if initial { panel.focused.take() } else { None },
                tab: saved.board_tab,
                ..Default::default()
            };
        }
    }

    pub(crate) fn poll_agent_board(&mut self, now: Instant) {
        self.sync_agent_board_workspace();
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
                return;
            }
            let request = match panel.tab {
                _ if panel.terminal_visit.is_some() => Request::Board,
                Tab::Activity => Request::Timeline {
                    after: panel.timeline_cursor,
                },
                Tab::Inbox
                    if panel.snapshot.is_some()
                        && panel.error.is_none()
                        && !panel.inbox_roster_refresh =>
                {
                    panel.inbox_request().unwrap_or(Request::Board)
                }
                _ => Request::Board,
            };
            self.request_agent_board(request);
        }
        self.poll_agent_plan(now);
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
            .min()
    }

    pub(super) fn request_agent_board(&mut self, request: Request) {
        let outcome = self.state.agent_board.begin_request(
            self.state.active_workspace_id,
            self.state.connection == ConnectionState::Connected,
            request,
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
                } = dispatch;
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
            Reply::Inbox { tasks, messages } => {
                if let Some(Request::Inbox { name, .. }) = &panel.active_request {
                    panel.inbox_receipt = Some(if panel.inbox_member.as_ref() == Some(name) {
                        let inbox = panel.inboxes.entry(name.clone()).or_default();
                        inbox.tasks = tasks;
                        inbox.gap |= messages.gap;
                        inbox.cursor = merge_events(&mut inbox.events, messages);
                        inbox.error = None;
                        InboxReceipt::Applied
                    } else {
                        InboxReceipt::Discarded
                    });
                }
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
                if panel.tab == Tab::Tasks
                    && panel.editor.is_none()
                    && panel.write_view == Some((panel.tab, panel.details))
                {
                    panel.details = Some(Details::Task(task.id));
                    panel.inspector_offset = 0.;
                    panel.list_offset = 0.;
                    panel.focused = Some(Action::CloseDetails);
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
        let context = take_reply_context(panel, &result);
        let mut removed_inbox = None;
        match result {
            Ok(Some(board)) => {
                removed_inbox =
                    apply_board_snapshot(panel, board, &context, workspace, ticket, visible);
            }
            Ok(None) => {}
            Err(error) => apply_board_error(panel, error, &context),
        }
        if context.listing_succeeded {
            panel.participant_notice = Some(("Participants refreshed.".into(), false));
        }
        if context.succeeded {
            if !context.failed_refresh {
                let notice = match context.active {
                    Some(Request::Approve { .. }) => Some("Task approved."),
                    Some(Request::Reject { .. }) => Some("Task rejected."),
                    Some(Request::Cancel { .. }) => Some("Task canceled."),
                    Some(Request::Finish { .. }) => Some("Task finished."),
                    Some(Request::SetApprovalMode { .. }) => Some("Approval mode updated."),
                    _ => None,
                };
                if let Some(notice) = notice {
                    panel.notice = Some((notice.into(), false));
                }
            }
            if matches!(context.active, Some(Request::Join { .. })) && panel.plans_supported {
                panel.plans.refresh_at = Some(Instant::now());
            }
            if context.submitted_editor.is_some()
                && panel.editor.as_ref().map(|editor| editor.session) == context.submitted_editor
                && !panel.restore_goal_draft(Some(workspace))
            {
                panel.editor = None;
                if matches!(context.active, Some(Request::Finish { .. })) {
                    panel.details = None;
                }
                if !panel.restore_attention_focus() {
                    panel.focused = Some(if panel.details.is_some() {
                        Action::CloseDetails
                    } else {
                        Action::Tab(panel.tab)
                    });
                }
                panel.list_offset = 0.;
            }
            if context.same_selection
                && matches!(
                    context.active,
                    Some(Request::Cancel { .. } | Request::Approve { .. } | Request::Reject { .. })
                )
            {
                if panel.editor.is_none() {
                    panel.dismiss_details(context.roster_ready);
                } else {
                    panel.details = None;
                    panel.attention_return = None;
                }
            }
            if context.same_selection
                && let Some(task) = context.redispatch
                && panel.editor.is_none()
                && let Some(board) = &panel.snapshot
            {
                let editor = Editor::follow_up(board, Some(&task), None);
                panel.focused = Some(Action::ParticipantPicker(Field::To, editor.session));
                panel.editor = Some(editor);
                panel.list_offset = 0.;
            }
        }
        if visible
            && panel
                .terminal_visit
                .as_ref()
                .is_some_and(|visit| visit.refresh.is_none())
        {
            panel.refresh_at = None;
        }
        self.dispatch_follow_up(
            context.next,
            context.queued_policy,
            visible,
            context.roster_ready,
            context.failed_refresh,
        );
        if let Some(name) = removed_inbox {
            self.save_workspace_view(|view| {
                if view.board_inbox.as_ref() == Some(&name) {
                    view.board_inbox = None;
                }
            });
        }
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    fn dispatch_follow_up(
        &mut self,
        next: Option<Request>,
        queued_policy: bool,
        visible: bool,
        roster_ready: bool,
        failed_refresh: bool,
    ) {
        let panel = &mut self.state.agent_board;
        let queued_refresh = visible && panel.refresh_queued;
        let next = next
            .filter(|_| !queued_policy || visible && panel.approval_draft.is_some())
            .filter(|request| {
                !matches!(request, Request::Inbox { name, .. }
                if panel.tab != Tab::Inbox || panel.inbox_member.as_ref() != Some(name))
            })
            .or_else(|| {
                if queued_refresh || !visible || !roster_ready {
                    None
                } else if panel.inbox_load_pending && panel.tab == Tab::Inbox {
                    panel.inbox_request()
                } else if panel.activity_refresh_pending && panel.tab == Tab::Activity {
                    Some(Request::Timeline {
                        after: panel.timeline_cursor,
                    })
                } else {
                    None
                }
            });
        if let Some(request) = next {
            if !panel.needs_review || !request.is_write() {
                self.request_agent_board(request);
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
