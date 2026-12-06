use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Event, EventPage, Outcome, Reply, Request};
use daedalus_ui::agent_board::plans::back_action;
use daedalus_ui::agent_board::{
    self, Action, BoardLayout, Details, Editor, EditorKind, Field, InboxReceipt, ParticipantRoster,
    PlanAction, Tab,
};
use daedalus_ui::bridge::{AgentBoardCheck, UiCommand};
use daedalus_ui::input::SearchMove;
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::ConnectionState;
use std::time::{Duration, Instant};
use uuid::Uuid;
use winit::keyboard::{Key, NamedKey};

mod plans;
mod task_details;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum BoardScrollRegion {
    List,
    Inspector,
}

impl DaedalusApp {
    pub(super) fn open_agent_board(&mut self) {
        if !daedalus_ui::agent_board::is_visible(&self.state) {
            self.state.advance_terminal_navigation();
        }
        self.sync_agent_board_workspace();
        let terminal = self.state.focused_pane_id();
        let panel = &mut self.state.agent_board;
        if panel.visible != Some(true) {
            panel.return_to = terminal;
            panel.attention_return = None;
        }
        panel.visible = Some(true);
        panel.workspace_picker_return = None;
        panel.focused = Some(Action::Toggle);
        if panel.terminal_visit.is_none() {
            panel.list_offset = 0.;
        }
        panel.refresh_at = None;
        self.request_redraw();
    }

    fn sync_agent_board_workspace(&mut self) {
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

    pub(super) fn poll_agent_board(&mut self, now: Instant) {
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

    fn start_board_check(&mut self) {
        let panel = &mut self.state.agent_board;
        panel.refresh_queued = false;
        panel.checking = true;
        self.request_agent_board(Request::Board);
    }

    pub(super) fn agent_board_deadline(&self) -> Option<Instant> {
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

    fn request_agent_board(&mut self, request: Request) {
        let panel = &mut self.state.agent_board;
        let Some(workspace_id) = self.state.active_workspace_id else {
            return;
        };
        if panel.workspace != Some(workspace_id) || !panel.scope.is_current() || !panel.supported {
            return;
        }
        let current_inbox = match &request {
            Request::Inbox { name, .. }
                if panel.tab == Tab::Inbox && panel.inbox_member.as_ref() == Some(name) =>
            {
                Some(name.clone())
            }
            _ => None,
        };
        if self.state.connection != ConnectionState::Connected {
            if let Some(name) = current_inbox {
                panel.fail_inbox(&name, "The connection is unavailable.");
                self.request_redraw();
            }
            return;
        }
        if let Request::Leave { name } = &request
            && let Some(blocker) = panel.participant_removal_blocker(name)
        {
            panel.error = Some(blocker.message().into());
            if panel.tab == Tab::Participants
                && panel.editor.is_none()
                && panel.plans.view.is_none()
            {
                panel.focused = Some(Action::Tab(Tab::Participants));
            }
            self.request_redraw();
            return;
        }
        let timeline = matches!(request, Request::Timeline { .. });
        if timeline
            && (matches!(panel.active_request, Some(Request::Timeline { .. }))
                || matches!(panel.deferred, Some(Request::Timeline { .. })))
        {
            return;
        }
        if request == Request::List && panel.participant_refresh_pending() {
            return;
        }
        if panel.pending.is_some() {
            if request != Request::Board {
                if panel.deferred.is_none() {
                    panel.deferred = Some(request);
                } else {
                    self.show_toast("Wait for the current agent board changes to finish.", false);
                }
            }
            return;
        }
        if panel.needs_review && agent_board::is_write(&request) {
            panel.error = Some("Refresh the board to check the previous operation.".into());
            return;
        }
        let ticket = Uuid::new_v4();
        let current_activity = panel.tab == Tab::Activity && timeline;
        panel.pending = Some(ticket);
        panel.active_request = Some(request.clone());
        if request == Request::Board
            && panel.visible == Some(true)
            && let Some(visit) = panel.terminal_visit.as_mut()
        {
            visit.refresh = Some(ticket);
        }
        panel.inbox_receipt = None;
        panel.confirmed = false;
        if agent_board::is_write(&request) {
            panel.refresh_queued = false;
            panel.notice = None;
            panel.write_view = Some((panel.tab, panel.details));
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
            mode: expected_mode,
            reconnect: panel
                .editor
                .as_ref()
                .is_some_and(|editor| matches!(editor.kind, EditorKind::Rebind { .. })),
            offline_task: panel.redispatch.is_some(),
            cancel_stage: panel.cancel_stage,
        };
        if !self.send_command(UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request,
            check,
            scope,
        }) {
            self.state.agent_board.pending = None;
            self.state.agent_board.active_request = None;
            self.state.agent_board.write_view = None;
            self.state.agent_board.checking = false;
            self.state.agent_board.submitted_editor = None;
            self.state.agent_board.redispatch = None;
            self.state.agent_board.cancel_stage = None;
            if timeline {
                self.state.agent_board.activity_refresh_pending = false;
                self.state.agent_board.timeline_error =
                    Some("Could not check for new events.".into());
            }
            if let Some(name) = current_inbox {
                self.state
                    .agent_board
                    .fail_inbox(&name, "The connection is unavailable.");
            }
        } else {
            self.state.agent_board.timeline_loading = timeline;
            if current_inbox.is_some() {
                self.state.agent_board.inbox_load_pending = false;
            }
            if current_activity {
                self.state.agent_board.activity_refresh_pending = false;
            }
        }
    }

    pub(super) fn receive_agent_detail(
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
        if panel
            .active_request
            .as_ref()
            .is_some_and(agent_board::is_write)
        {
            panel.confirmed = true;
        }
    }

    pub(super) fn receive_agent_board(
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
        panel.pending = None;
        let active = panel.active_request.take();
        let inbox_receipt = panel.inbox_receipt.take();
        let active_inbox = match &active {
            Some(Request::Inbox { name, .. }) => Some(name),
            _ => None,
        };
        let listing = active == Some(Request::List);
        let listing_succeeded = listing && result.is_ok();
        // A timeline reply arrives before its accompanying board snapshot.
        let timeline_missing = matches!(active, Some(Request::Timeline { .. }))
            && std::mem::take(&mut panel.timeline_loading);
        let checked = std::mem::take(&mut panel.checking);
        let same_selection = panel.write_view.take() == Some((panel.tab, panel.details));
        let submitted_editor = panel.submitted_editor.take();
        let redispatch = panel.redispatch.take();
        panel.cancel_stage = None;
        let confirmed = std::mem::take(&mut panel.confirmed);
        panel.refresh_at = Some(Instant::now() + Duration::from_secs(2));
        let next = panel.deferred.take();
        let queued_policy =
            panel.approval_draft.is_some() && matches!(next, Some(Request::SetApprovalMode { .. }));
        let mut removed_inbox = None;
        let roster_ready = matches!(&result, Ok(Some(_)));
        let failed_refresh = confirmed && result.is_err();
        let succeeded =
            confirmed || result.is_ok() && active.as_ref().is_some_and(agent_board::is_write);
        match result {
            Ok(Some(board)) => {
                panel.participant_roster = None;
                panel.inbox_roster_refresh = false;
                let policy_matches = panel
                    .approval_draft
                    .is_some_and(|draft| draft.mode == board.mode);
                if policy_matches {
                    panel.approval_draft = None;
                    if panel.focused == Some(Action::SaveMode) {
                        panel.focused = Some(Action::Mode(board.mode));
                    }
                }
                if timeline_missing {
                    panel.timeline_error = Some("Unexpected Activity response.".into());
                }
                let inbox_focus_removed = matches!(&panel.focused, Some(Action::Inbox(name) | Action::RefreshInbox(name))
                    if !board.participants.iter().any(|member| member.name == *name))
                    || (panel.focused == Some(Action::InboxPicker)
                        && board.participants.is_empty());
                if board.participants.is_empty() {
                    panel.inbox_picker_open = false;
                }
                if let Some(editor) = &mut panel.editor
                    && let Err(error) = editor.refresh_policy(&board)
                {
                    editor.error = Some(error);
                }
                if let Some(name) = &panel.inbox_member
                    && !board.participants.iter().any(|member| member.name == *name)
                {
                    panel.inboxes.remove(name);
                    removed_inbox = panel.inbox_member.take();
                    panel.inbox_selections.remove(&workspace);
                }
                if panel.filter.as_ref().is_some_and(|name| {
                    !board.participants.iter().any(|member| member.name == *name)
                }) {
                    panel.filter = None;
                }
                let orchestrator_online = board
                    .orchestrator
                    .as_deref()
                    .is_some_and(|name| agent_board::online(&board, name));
                let missing_action = match panel.focused {
                    Some(Action::SetupNext) if panel.supported && panel.plans.view.is_none() => {
                        orchestrator_online
                    }
                    Some(Action::Edit(EditorKind::Dispatch)) => !orchestrator_online,
                    _ => false,
                };
                if missing_action {
                    panel.focused = Some(Action::Tab(panel.tab));
                }
                if board.participants.is_empty() {
                    if matches!(panel.focused, Some(Action::TaskFilter | Action::Filter(_))) {
                        panel.focused = Some(Action::Tab(Tab::Tasks));
                        panel.list_offset = 0.;
                    }
                    panel.task_filter_open = false;
                } else if let Some(Action::Filter(Some(name))) = &panel.focused
                    && !board.participants.iter().any(|member| member.name == *name)
                {
                    panel.focused = Some(Action::TaskFilter);
                }
                if panel.details.is_none()
                    && let Some(Action::TaskDetails(id)) = panel.focused
                    && agent_board::task(&board, id).is_none_or(|task| {
                        panel.filter.as_ref().is_some_and(|name| task.to != *name)
                    })
                {
                    panel.focused = Some(if board.participants.is_empty() {
                        Action::Tab(Tab::Tasks)
                    } else {
                        Action::TaskFilter
                    });
                    panel.list_offset = 0.;
                }
                let latest = board.recent.last().map_or(0, |event| event.sequence);
                let more_history = match &active {
                    Some(Request::Timeline { after }) if panel.tab == Tab::Activity => {
                        *after < panel.timeline_cursor && panel.timeline_cursor < latest
                    }
                    Some(Request::Inbox { name, after })
                        if inbox_receipt == Some(InboxReceipt::Applied)
                            && panel.tab == Tab::Inbox
                            && panel.inbox_member.as_ref() == Some(name) =>
                    {
                        panel
                            .inboxes
                            .get(name)
                            .is_some_and(|inbox| *after < inbox.cursor && inbox.cursor < latest)
                    }
                    _ => false,
                };
                if more_history {
                    panel.refresh_at = Some(Instant::now());
                }
                let first_snapshot = panel.snapshot.is_none();
                panel.snapshot = Some(board);
                if inbox_receipt.is_none()
                    && let Some(name) = active_inbox
                    && panel.tab == Tab::Inbox
                    && panel.inbox_member.as_ref() == Some(name)
                {
                    panel.fail_inbox(name, "Unexpected inbox response.");
                }
                panel.sync_participant_removal_focus();
                if panel.select_default_inbox() || first_snapshot && panel.tab == Tab::Inbox {
                    panel.inbox_load_pending = panel.inbox_member.is_some();
                }
                if inbox_focus_removed {
                    panel.focused = Some(match (&panel.focused, &panel.inbox_member) {
                        (Some(Action::Inbox(_)), Some(name)) => Action::Inbox(name.clone()),
                        (Some(Action::RefreshInbox(_)), Some(name)) => {
                            Action::RefreshInbox(name.clone())
                        }
                        _ => Action::Tab(panel.tab),
                    });
                    panel.list_offset = 0.;
                }
                if visible
                    && panel
                        .terminal_visit
                        .as_ref()
                        .is_some_and(|visit| visit.refresh == Some(ticket))
                    && let Some(visit) = panel.terminal_visit.take()
                {
                    panel.list_offset = visit.list_offset;
                    panel.inspector_offset = visit.inspector_offset;
                    if let Some(agent_board::Details::Task(task)) = visit.details
                        && let Some(board) = &panel.snapshot
                        && let Some(selected) = agent_board::task(board, task)
                        && (board.proposals.iter().any(|proposal| proposal.id == task)
                            || panel
                                .filter
                                .as_ref()
                                .is_none_or(|name| selected.to == *name))
                    {
                        panel.details = Some(agent_board::Details::Task(task));
                        panel.attention_return = visit.attention.filter(|target| {
                            target.opens_task(task)
                                && board.proposals.iter().any(|proposal| proposal.id == task)
                        });
                        panel.reveal_inspected_entry = true;
                        panel.focused = Some(Action::CloseDetails);
                    } else if visit.details.is_some() && panel.tab == Tab::Tasks {
                        panel.focused = Some(if panel.filter.is_some() {
                            Action::TaskFilter
                        } else {
                            Action::Tab(Tab::Tasks)
                        });
                    } else {
                        panel.focused = Some(Action::Tab(panel.tab));
                    }
                }
                if checked {
                    let message = if panel.needs_review {
                        "Board refreshed. Check the current assignments before taking another action."
                    } else {
                        "Board refreshed."
                    };
                    if !panel.notice.as_ref().is_some_and(|(_, failed)| *failed) {
                        panel.notice = Some((message.into(), false));
                    }
                    if panel.tab == Tab::Inbox {
                        panel.inbox_load_pending = panel.inbox_member.is_some();
                    } else if panel.tab == Tab::Activity {
                        panel.activity_refresh_pending = true;
                    }
                }
                if visible && queued_policy && policy_matches {
                    panel.notice = Some(("Approval mode is already current.".into(), false));
                }
                if !listing && (checked || !panel.needs_review) {
                    panel.error = None;
                    panel.needs_review = false;
                }
            }
            Ok(None) => {}
            Err(error) if listing => {
                panel.participant_notice =
                    Some((format!("Could not refresh participants. {error}"), true));
            }
            Err(error) if timeline_missing => {
                panel.timeline_error = Some(error);
            }
            Err(error) if active_inbox.is_some() => {
                if let Some(name) = active_inbox
                    && panel.tab == Tab::Inbox
                    && panel.inbox_member.as_ref() == Some(name)
                {
                    match inbox_receipt {
                        Some(InboxReceipt::Applied) => {
                            panel.error =
                                Some(format!("Inbox refreshed. Could not refresh board. {error}"));
                        }
                        Some(InboxReceipt::Discarded) => {
                            panel.error = Some(format!("Could not refresh board. {error}"));
                        }
                        None => {
                            // The participant may have left since the last roster read.
                            panel.fail_inbox(name, &error);
                            panel.refresh_at = Some(Instant::now());
                        }
                    }
                }
            }
            Err(error) => {
                panel.error = Some(if confirmed {
                    format!(
                        "Operation succeeded. Refresh the board to see the latest state. {error}"
                    )
                } else if checked {
                    format!("Could not refresh board. {error}")
                } else {
                    error
                });
                panel.needs_review |=
                    confirmed || active.as_ref().is_some_and(agent_board::is_write);
            }
        }
        if listing_succeeded {
            panel.participant_notice = Some(("Participants refreshed.".into(), false));
        }
        if succeeded {
            if !failed_refresh {
                let notice = match active {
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
            if matches!(active, Some(Request::Join { .. })) && panel.plans_supported {
                panel.plans.refresh_at = Some(Instant::now());
            }
            if submitted_editor.is_some()
                && panel.editor.as_ref().map(|editor| editor.session) == submitted_editor
                && !panel.restore_goal_draft(Some(workspace))
            {
                panel.editor = None;
                if matches!(active, Some(Request::Finish { .. })) {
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
            if same_selection
                && matches!(
                    active,
                    Some(Request::Cancel { .. } | Request::Approve { .. } | Request::Reject { .. })
                )
            {
                if panel.editor.is_none() {
                    panel.dismiss_details(roster_ready);
                } else {
                    panel.details = None;
                    panel.attention_return = None;
                }
            }
            if same_selection
                && let Some(task) = redispatch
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
            if !panel.needs_review || !agent_board::is_write(&request) {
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

    pub(super) fn activate_agent_board(&mut self, action: Action) {
        let visible = agent_board::is_visible(&self.state);
        if let Action::Focus(pane) = &action
            && (!visible
                || !self
                    .state
                    .active_workspace()
                    .is_some_and(|workspace| workspace.panes.contains(pane)))
        {
            return;
        }
        let workspace = self.state.active_workspace_id;
        if matches!(action, Action::SetupNext | Action::FocusApprovals) {
            let panel = &self.state.agent_board;
            if !visible || workspace != panel.workspace || panel.workspace_picker_return.is_some() {
                return;
            }
            if action == Action::FocusApprovals {
                if let Some(Action::Attention(target)) = panel.first_task_approval()
                    && target.resolve(&self.state).is_some()
                {
                    self.focus_agent_board(Action::Attention(target));
                }
                return;
            }
            let goal = panel.plans.view == Some(agent_board::PlanView::Overview)
                || (!panel.supported && panel.plans.view.is_none());
            if panel.editor.is_some()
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
                    panel.tab == Tab::Participants
                        || panel.plans.view.is_some()
                        || panel.snapshot.as_ref().is_none_or(|board| {
                            board
                                .orchestrator
                                .as_deref()
                                .is_some_and(|name| agent_board::online(board, name))
                        })
                }
            {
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
                agent_board::SetupStep::Reconnect(name) => {
                    Action::Edit(EditorKind::Reconnect(name))
                }
            };
            self.activate_agent_board(Action::Tab(Tab::Participants));
            if matches!(focus, Action::Edit(EditorKind::Join(_))) {
                self.activate_agent_board(focus);
            } else {
                self.focus_agent_board(focus);
            }
            return;
        }
        let panel = &mut self.state.agent_board;
        let choosing_workspace =
            matches!(action, Action::WorkspacePicker | Action::ChooseWorkspace(_));
        if choosing_workspace && (!visible || self.state.workspaces.len() < 2) {
            return;
        }
        if panel.editor_submitting()
            && matches!(
                action,
                Action::Field(..)
                    | Action::SetField(..)
                    | Action::ParticipantPicker(..)
                    | Action::SelectParticipant(..)
                    | Action::SetOutcome(_)
            )
        {
            return;
        }
        if !choosing_workspace {
            if !matches!(action, Action::TaskFilter | Action::Filter(_)) {
                panel.task_filter_open = false;
            }
            if !matches!(
                action,
                Action::ActivityParticipantPicker | Action::ActivityParticipant(_)
            ) {
                panel.activity_participant_open = false;
            }
            if !matches!(action, Action::InboxPicker | Action::Inbox(_)) {
                panel.inbox_picker_open = false;
            }
            if matches!(
                action,
                Action::Tab(_)
                    | Action::TaskDetails(_)
                    | Action::Filter(_)
                    | Action::ResultDetails(_)
                    | Action::Inbox(_)
            ) {
                panel.terminal_visit = None;
            }
            close_goal_lead_picker_unless(&mut panel.editor, &action);
        }
        match action {
            Action::WorkspacePicker => {
                if let Some(first) = panel.workspace_picker_return.take() {
                    panel.list_offset = first;
                } else {
                    panel.workspace_picker_return = Some(std::mem::take(&mut panel.list_offset));
                }
                panel.focused = Some(Action::WorkspacePicker);
            }
            Action::ChooseWorkspace(id) => {
                if panel.workspace_picker_return.is_none()
                    || !self
                        .state
                        .workspaces
                        .iter()
                        .any(|workspace| workspace.id == id)
                {
                    return;
                }
                if workspace == Some(id) {
                    self.activate_agent_board(Action::WorkspacePicker);
                } else {
                    self.activate_workspace(id);
                }
            }
            Action::Toggle if visible => {
                let restore = panel.return_to.take();
                panel.visible = Some(false);
                panel.terminal_visit = None;
                panel.workspace_picker_return = None;
                panel.refresh_queued = false;
                panel.activity_refresh_pending = false;
                panel.focused = None;
                panel.details = None;
                panel.attention_return = None;
                panel.plans.view = None;
                panel.editor = None;
                panel.suspended_goal = None;
                panel.discard_approval_draft();
                if let Some(pane) =
                    restore.filter(|pane| Some(*pane) != self.state.focused_pane_id())
                {
                    self.activate_session(HitTarget::SelectSession(pane));
                }
                if let Some(id) = workspace {
                    self.resume_setup_installer_review(id);
                }
                self.schedule_resize_flush();
            }
            Action::Toggle => self.open_agent_board(),
            Action::Tab(tab)
                if tab == panel.tab
                    && panel
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.kind == EditorKind::NewGoal) => {}
            Action::SetupNext | Action::FocusApprovals => unreachable!(),
            Action::Tab(_) | Action::ParticipantTasks(_) => {
                let (tab, focus) = match action {
                    Action::Tab(tab) => (tab, Action::Tab(tab)),
                    Action::ParticipantTasks(name)
                        if panel.tab == Tab::Participants
                            && panel.snapshot.as_ref().is_some_and(|board| {
                                board.participants.iter().any(|member| member.name == name)
                            }) =>
                    {
                        panel.filter = Some(name);
                        (Tab::Tasks, Action::TaskFilter)
                    }
                    _ => return,
                };
                panel.attention_return = None;
                panel.tab = tab;
                panel.list_offset = 0.;
                panel.details = None;
                panel.plans.view = None;
                panel.editor = None;
                panel.suspended_goal = None;
                panel.inbox_load_pending = false;
                panel.focused = Some(focus);
                let request = match tab {
                    Tab::Activity => Some(Request::Timeline {
                        after: panel.timeline_cursor,
                    }),
                    Tab::Inbox => {
                        panel.select_default_inbox();
                        if panel.snapshot.is_none() {
                            Some(Request::Board)
                        } else {
                            panel.schedule_inbox_read()
                        }
                    }
                    _ => None,
                };
                if let Some(request) = request {
                    self.request_agent_board(request);
                }
                self.save_workspace_view(|view| view.board_tab = tab);
            }
            Action::InboxPicker => {
                if visible && panel.tab == Tab::Inbox && panel.inbox_member.is_some() {
                    panel.inbox_picker_open = !panel.inbox_picker_open;
                    panel.focused = Some(Action::InboxPicker);
                    panel.list_offset = 0.;
                }
            }
            Action::Inbox(name) => {
                if !panel.snapshot.as_ref().is_some_and(|board| {
                    board.participants.iter().any(|member| member.name == name)
                }) {
                    return;
                }
                panel.attention_return = None;
                if panel.tab != Tab::Inbox || panel.inbox_picker_open {
                    panel.list_offset = 0.;
                }
                panel.inbox_picker_open = false;
                panel.tab = Tab::Inbox;
                panel.focused = Some(Action::RefreshInbox(name.clone()));
                panel.inspector_offset = 0.;
                panel.details = None;
                panel.plans.view = None;
                panel.inbox_member = Some(name.clone());
                if let Some(workspace) = panel.workspace {
                    panel.inbox_selections.insert(workspace, name.clone());
                }
                if let Some(request) = panel.schedule_inbox_read() {
                    self.request_agent_board(request);
                }
                let selection = self.state.agent_board.inbox_member.clone();
                self.save_workspace_view(|view| {
                    view.board_tab = Tab::Inbox;
                    view.board_inbox = selection;
                });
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
            Action::AttentionBack => {
                if panel.editor.is_none()
                    && back_action(panel) == Action::AttentionBack
                    && panel.restore_attention_focus()
                {
                    panel.plans.view = None;
                }
            }
            Action::Plan(action) => self.activate_plan(action),
            Action::Edit(kind) if kind.is_plan() => self.open_plan_editor(kind),
            Action::RefreshInbox(name) => {
                if panel.tab == Tab::Inbox
                    && panel.inbox_member.as_ref() == Some(&name)
                    && let Some(request) = panel.schedule_inbox_read()
                {
                    self.request_agent_board(request);
                }
            }
            Action::ActivityType(kind) => {
                if visible && panel.tab == Tab::Activity {
                    panel.activity_type = kind;
                    panel.focused = Some(Action::ActivityType(kind));
                    panel.list_offset = 0.;
                }
            }
            Action::ActivityParticipantPicker => {
                if visible && panel.tab == Tab::Activity {
                    panel.activity_participant_open = !panel.activity_participant_open;
                    panel.focused = Some(Action::ActivityParticipantPicker);
                    panel.list_offset = 0.;
                }
            }
            Action::ActivityParticipant(name) => {
                if visible
                    && panel.tab == Tab::Activity
                    && panel.activity_participant_open
                    && name
                        .as_deref()
                        .is_none_or(|name| agent_board::has_activity_participant(panel, name))
                {
                    panel.activity_participant_open = false;
                    panel.activity_participant = name;
                    panel.focused = Some(Action::ActivityParticipantPicker);
                    panel.list_offset = 0.;
                }
            }
            Action::RefreshActivity => {
                let after = panel.timeline_cursor;
                self.request_agent_board(Request::Timeline { after });
            }
            Action::CheckBoard => {
                if !visible
                    || self.state.connection != ConnectionState::Connected
                    || !panel.can_refresh_board()
                {
                    return;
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
            }
            Action::Edit(kind) => {
                if let Some(snapshot) = panel.snapshot.as_ref() {
                    let mut editor = Editor::new(kind, snapshot);
                    if editor.kind == EditorKind::Message
                        && let Some(name) = panel.inbox_member.as_ref()
                        && editor
                            .kind
                            .participants(Field::To, snapshot)
                            .any(|member| &member.name == name)
                    {
                        editor.set_value(Field::To, name.clone());
                        editor.select_all(Field::To);
                    }
                    panel.focused = match editor.kind {
                        EditorKind::Dispatch => {
                            Some(Action::ParticipantPicker(Field::To, editor.session))
                        }
                        EditorKind::Message => {
                            Some(Action::ParticipantPicker(Field::From, editor.session))
                        }
                        _ => editor
                            .fields()
                            .first()
                            .map(|field| Action::Field(*field, editor.session)),
                    };
                    panel.editor = Some(editor);
                    panel.list_offset = 0.;
                    if !panel.needs_review {
                        panel.error = None;
                    }
                }
            }
            Action::Field(field, session) => {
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
            Action::SetField(field, session, text) => {
                if let Some(editor) = panel
                    .editor
                    .as_mut()
                    .filter(|editor| editor.session == session)
                {
                    editor.set_value(field, text);
                    panel.focused = Some(Action::Field(field, session));
                }
            }
            Action::SetOutcome(outcome) => {
                if let Some(editor) = panel.editor.as_mut() {
                    editor.outcome = outcome;
                }
            }
            Action::CancelEdit => {
                if panel.restore_goal_draft(workspace) {
                    self.request_redraw();
                    return;
                }
                let closed_editor = panel.editor.take();
                let plan_editor = closed_editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind.is_plan());
                let goal_editor =
                    closed_editor.is_some_and(|editor| editor.kind == EditorKind::NewGoal);
                if !goal_editor {
                    panel.list_offset = 0.;
                }
                if plan_editor && panel.plans.view.is_some() {
                    panel.focused = Some(back_action(panel));
                } else if !panel.restore_attention_focus() {
                    panel.focused = Some(if plan_editor && !goal_editor {
                        back_action(panel)
                    } else if panel.details.is_some() {
                        Action::CloseDetails
                    } else {
                        Action::Tab(panel.tab)
                    });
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
                if let Some(editor) = panel.editor.as_mut().filter(|editor| {
                    editor.session == session && editor.kind.has_participant_picker(field)
                }) {
                    editor.open_participant_picker =
                        (editor.open_participant_picker != Some(field)).then_some(field);
                    panel.focused = Some(Action::ParticipantPicker(field, session));
                }
            }
            Action::SelectParticipant(field, session, name) => {
                if let Some(editor) = panel.editor.as_mut().filter(|editor| {
                    editor.session == session && editor.open_participant_picker == Some(field)
                }) && panel.snapshot.as_ref().is_some_and(|board| {
                    editor
                        .kind
                        .participants(field, board)
                        .any(|member| member.name == name)
                }) {
                    editor.set_value(field, name);
                    editor.open_participant_picker = None;
                    panel.focused = Some(Action::ParticipantPicker(field, session));
                }
            }
            Action::Submit => {
                if panel.needs_review || panel.pending.is_some() {
                    return;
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
                                panel.list_offset = 0.;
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
                            panel.list_offset = f32::MAX;
                        }
                    }
                }
            }
            Action::TaskFilter => {
                if panel.tab == Tab::Tasks
                    && panel
                        .snapshot
                        .as_ref()
                        .is_some_and(|board| !board.participants.is_empty())
                {
                    panel.task_filter_open = !panel.task_filter_open;
                    panel.focused = Some(Action::TaskFilter);
                }
            }
            Action::Filter(name) => {
                if name.as_ref().is_some_and(|name| {
                    !panel.snapshot.as_ref().is_some_and(|board| {
                        board.participants.iter().any(|member| member.name == *name)
                    })
                }) {
                    return;
                }
                panel.task_filter_open = false;
                panel.focused = Some(Action::TaskFilter);
                panel.attention_return = None;
                panel.filter = name;
                panel.details = None;
                panel.list_offset = 0.;
            }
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
            Action::Mode(mode) => {
                if !visible
                    || panel.tab != Tab::Participants
                    || panel.editor.is_some()
                    || panel
                        .active_request
                        .as_ref()
                        .is_some_and(agent_board::is_write)
                    || panel.deferred.as_ref().is_some_and(agent_board::is_write)
                {
                    return;
                }
                let Some(reviewed) = panel.snapshot.as_ref().map(|board| board.mode) else {
                    return;
                };
                panel.approval_draft =
                    (mode != reviewed).then_some(agent_board::ApprovalDraft { mode, reviewed });
                panel.focused = Some(Action::Mode(mode));
                if !panel.needs_review {
                    panel.notice = None;
                }
            }
            Action::SaveMode => {
                if !visible || panel.tab != Tab::Participants || panel.editor.is_some() {
                    return;
                }
                let Some(draft) = panel.approval_draft else {
                    return;
                };
                if panel
                    .active_request
                    .as_ref()
                    .is_some_and(agent_board::is_write)
                    || panel.deferred.as_ref().is_some_and(agent_board::is_write)
                {
                    return;
                }
                if panel
                    .snapshot
                    .as_ref()
                    .is_none_or(|board| board.mode != draft.reviewed)
                {
                    panel.error = Some(
                        "The approval policy changed. Review the current policy before saving."
                            .into(),
                    );
                } else {
                    panel.focused = Some(Action::SaveMode);
                    self.request_agent_board(Request::SetApprovalMode { mode: draft.mode });
                }
            }
            Action::Focus(pane) => {
                let context = panel.snapshot.as_ref().and_then(|board| {
                    let member = board
                        .participants
                        .iter()
                        .find(|member| member.pane == pane)?;
                    let task = match panel.details {
                        Some(agent_board::Details::Task(id)) => {
                            agent_board::task(board, id).filter(|task| task.to == member.name)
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
                    list_offset: panel.list_offset,
                    inspector_offset: panel.inspector_offset,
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
            request => {
                let request = match request {
                    Action::Lead(name) => Request::SelectOrchestrator { name },
                    Action::Approve(task) => Request::Approve { task },
                    Action::Reject(task) => Request::Reject { task },
                    Action::Request(request) => request,
                    _ => unreachable!(),
                };
                self.request_agent_board(request);
            }
        }
        self.state.sync_agent_board_attention_focus();
        self.request_redraw();
    }

    pub(super) fn agent_board_key(&mut self, key: &Key, text: Option<&str>, repeat: bool) -> bool {
        let shortcut = (self.modifiers.control_key() || self.modifiers.super_key())
            && self.modifiers.shift_key()
            && matches!(key, Key::Character(letter) if letter.eq_ignore_ascii_case("g"));
        if shortcut && self.state.active_workspace_id.is_some() {
            if !repeat {
                self.activate_agent_board(Action::Toggle);
            }
            return true;
        }
        if !agent_board::is_visible(&self.state) {
            self.state.agent_board.focused = None;
            return false;
        }
        if *key == Key::Named(NamedKey::Tab)
            && self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            return false;
        }
        if *key == Key::Named(NamedKey::Escape) {
            let panel = &self.state.agent_board;
            self.activate_agent_board(
                if self.state.workspaces.len() > 1 && panel.workspace_picker_return.is_some() {
                    Action::WorkspacePicker
                } else if panel.activity_participant_open {
                    Action::ActivityParticipantPicker
                } else if panel.inbox_picker_open {
                    Action::InboxPicker
                } else if panel.task_filter_open {
                    Action::TaskFilter
                } else if let Some(editor) = panel.editor.as_ref() {
                    if editor.plan_lead_open {
                        Action::Plan(PlanAction::GoalLeadPicker(editor.session))
                    } else if let Some(field) = editor.open_participant_picker
                        && !panel.editor_submitting()
                    {
                        Action::ParticipantPicker(field, editor.session)
                    } else {
                        Action::CancelEdit
                    }
                } else if panel.plans.view.is_some() {
                    back_action(panel)
                } else if panel.details.is_some() {
                    Action::CloseDetails
                } else {
                    Action::Toggle
                },
            );
            return true;
        }
        let requested = self
            .state
            .agent_board
            .focused
            .clone()
            .unwrap_or(Action::Toggle);
        let board = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board);
        let current = board
            .as_ref()
            .and_then(|board| {
                let mut actions = board.items.iter().filter_map(|item| item.action.as_ref());
                let first = actions.next()?;
                let still_visible =
                    first == &requested || actions.any(|action| action == &requested);
                Some(if still_visible {
                    requested.clone()
                } else {
                    first.clone()
                })
            })
            .unwrap_or(requested);
        if let Some(board) = &board
            && !matches!(current, Action::Field(..))
            && let Key::Named(
                direction
                @ (NamedKey::PageUp | NamedKey::PageDown | NamedKey::Home | NamedKey::End),
            ) = key
            && self.scroll_agent_board_by_key(board, &current, *direction)
        {
            return true;
        }
        if let Action::Field(field, session) = current
            && let Some(editor) = self
                .state
                .agent_board
                .editor
                .as_mut()
                .filter(|editor| editor.session == session)
        {
            let primary = (self.modifiers.control_key() || self.modifiers.super_key())
                && !self.modifiers.alt_key();
            match key {
                Key::Character(ch) if primary && ch.eq_ignore_ascii_case("a") => {
                    editor.select_all(field)
                }
                Key::Character(ch) if primary && ch.eq_ignore_ascii_case("v") => {
                    if let Some(text) = self.form_clipboard() {
                        self.agent_board_text(&text);
                    }
                }
                Key::Character(ch)
                    if primary
                        && (ch.eq_ignore_ascii_case("c") || ch.eq_ignore_ascii_case("x")) =>
                {
                    self.copy_agent_board_selection(field, ch.eq_ignore_ascii_case("x"));
                }
                Key::Named(NamedKey::Backspace) if !primary => editor.backspace(field),
                Key::Named(NamedKey::Delete) if !primary => editor.delete(field),
                Key::Named(
                    direction @ (NamedKey::ArrowLeft
                    | NamedKey::ArrowRight
                    | NamedKey::Home
                    | NamedKey::End),
                ) if !self.modifiers.alt_key() => {
                    let movement = match direction {
                        NamedKey::ArrowLeft => SearchMove::Left,
                        NamedKey::ArrowRight => SearchMove::Right,
                        NamedKey::Home => SearchMove::Home,
                        _ => SearchMove::End,
                    };
                    editor.move_cursor(field, movement, self.modifiers.shift_key(), primary);
                }
                Key::Named(NamedKey::Enter) if repeat => {}
                Key::Named(NamedKey::Enter)
                    if field.is_multiline()
                        && self.modifiers.shift_key()
                        && !primary
                        && !self.modifiers.alt_key() =>
                {
                    editor.insert_text(field, "\n");
                }
                Key::Named(NamedKey::Enter) => self.activate_agent_board(Action::Submit),
                Key::Named(direction @ (NamedKey::PageUp | NamedKey::PageDown))
                    if field.is_multiline() =>
                {
                    editor.scroll_lines(field, *direction == NamedKey::PageUp);
                }
                Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                    self.move_agent_board_focus(
                        board.as_ref(),
                        current,
                        self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp),
                    );
                }
                _ if !primary && !self.modifiers.alt_key() => {
                    if let Some(text) = text.or_else(|| key.to_text()) {
                        self.agent_board_text(text);
                    }
                }
                _ => {}
            }
            self.request_redraw();
            return true;
        }
        if let (
            Action::SetOutcome(outcome),
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight),
        ) = (&current, key)
        {
            let next = Action::SetOutcome(match outcome {
                Outcome::Completed => Outcome::Blocked,
                Outcome::Blocked => Outcome::Completed,
            });
            self.state.agent_board.focused = Some(next.clone());
            self.activate_agent_board(next);
            return true;
        }
        if let Key::Named(direction @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) = key
            && (self.move_task_filter_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_inbox_picker_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_participant_focus(&current, *direction == NamedKey::ArrowDown)
                || self.move_goal_lead_focus(&current, *direction == NamedKey::ArrowDown))
        {
            return true;
        }
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Space) if !repeat => {
                self.activate_agent_board(current)
            }
            Key::Named(NamedKey::Tab | NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let reverse = self.modifiers.shift_key() || *key == Key::Named(NamedKey::ArrowUp);
                self.move_agent_board_focus(board.as_ref(), current, reverse);
            }
            _ => {}
        }
        true
    }

    fn move_inbox_picker_focus(&mut self, current: &Action, forward: bool) -> bool {
        let panel = &self.state.agent_board;
        if !matches!(current, Action::InboxPicker | Action::Inbox(_)) {
            return false;
        }
        if !panel.inbox_picker_open {
            if forward && *current == Action::InboxPicker {
                self.activate_agent_board(Action::InboxPicker);
                return true;
            }
            return false;
        }
        let Some(board) = &panel.snapshot else {
            return false;
        };
        let choices = std::iter::once(Action::InboxPicker)
            .chain(
                board
                    .participants
                    .iter()
                    .map(|member| Action::Inbox(member.name.clone())),
            )
            .collect::<Vec<_>>();
        let current = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (current + 1).min(choices.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_task_filter_focus(&mut self, current: &Action, forward: bool) -> bool {
        let panel = &self.state.agent_board;
        if !matches!(current, Action::TaskFilter | Action::Filter(_)) {
            return false;
        }
        if !panel.task_filter_open {
            if forward && *current == Action::TaskFilter {
                self.activate_agent_board(Action::TaskFilter);
                return true;
            }
            return false;
        }
        let Some(board) = &panel.snapshot else {
            return false;
        };
        let choices = [Action::TaskFilter, Action::Filter(None)]
            .into_iter()
            .chain(
                board
                    .participants
                    .iter()
                    .map(|member| Action::Filter(Some(member.name.clone()))),
            )
            .collect::<Vec<_>>();
        let index = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(choices.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_participant_focus(&mut self, current: &Action, forward: bool) -> bool {
        let (field, session) = match current {
            Action::ParticipantPicker(field, session)
            | Action::SelectParticipant(field, session, _) => (*field, *session),
            _ => return false,
        };
        let panel = &self.state.agent_board;
        let (Some(editor), Some(snapshot)) = (&panel.editor, &panel.snapshot) else {
            return false;
        };
        if editor.session != session {
            return false;
        }
        let picker = Action::ParticipantPicker(field, session);
        if editor.open_participant_picker != Some(field) {
            if !forward || current != &picker {
                return false;
            }
            self.activate_agent_board(picker);
            return true;
        }
        let choices: Vec<_> = std::iter::once(picker)
            .chain(
                editor
                    .kind
                    .participants(field, snapshot)
                    .map(|member| Action::SelectParticipant(field, session, member.name.clone())),
            )
            .collect();
        let index = choices
            .iter()
            .position(|choice| choice == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(choices.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(choices[next].clone());
        true
    }

    fn move_goal_lead_focus(&mut self, current: &Action, forward: bool) -> bool {
        let session = match current {
            Action::Plan(
                PlanAction::GoalLeadPicker(session) | PlanAction::SelectLead(session, _),
            ) => *session,
            _ => return false,
        };
        let panel = &self.state.agent_board;
        let (Some(editor), Some(board)) = (&panel.editor, &panel.plans.board) else {
            return false;
        };
        if editor.session != session {
            return false;
        }
        let picker = Action::Plan(PlanAction::GoalLeadPicker(session));
        if !editor.plan_lead_open {
            if forward && current == &picker {
                self.activate_agent_board(picker);
                return true;
            }
            return false;
        }
        let options: Vec<_> = std::iter::once(picker)
            .chain(
                board
                    .participants
                    .iter()
                    .filter(|member| member.online)
                    .map(|member| {
                        Action::Plan(PlanAction::SelectLead(session, member.name.clone()))
                    }),
            )
            .collect();
        let index = options
            .iter()
            .position(|option| option == current)
            .unwrap_or_default();
        let next = if forward {
            (index + 1).min(options.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.focus_agent_board(options[next].clone());
        true
    }

    fn move_agent_board_focus(
        &mut self,
        board: Option<&BoardLayout>,
        current: Action,
        reverse: bool,
    ) {
        let Some(board) = board else { return };
        let mut choices = Vec::new();
        let mut list = board.list_scroll.as_ref();
        for item in &board.items {
            let visible = item.visible_rect();
            let position = (visible.x, visible.y);
            let inspector_back =
                matches!(item.action, Some(Action::CloseDetails | Action::CancelEdit))
                    && board
                        .inspector
                        .is_some_and(|bounds| bounds.contains(position.0, position.1));
            if list.is_some_and(|scroll| {
                scroll.viewport.contains(position.0, position.1)
                    || inspector_back
                    || board
                        .editor_footer
                        .is_some_and(|footer| footer.contains(position.0, position.1))
            }) && let Some(scroll) = list.take()
            {
                choices.extend(scroll.actions.iter());
            }
            let Some(action) = &item.action else { continue };
            if board
                .list_scroll
                .as_ref()
                .is_some_and(|scroll| scroll.actions.contains(action))
                || board
                    .inspector_scroll
                    .as_ref()
                    .is_some_and(|scroll| scroll.actions.contains(action))
            {
                continue;
            }
            choices.push(action);
            if inspector_back && let Some(scroll) = &board.inspector_scroll {
                choices.extend(scroll.actions.iter());
            }
        }
        if let Some(scroll) = list {
            choices.extend(scroll.actions.iter());
        }
        choices.retain(|action| !matches!(action, Action::Plan(PlanAction::SelectLead(..))));
        if choices.is_empty() {
            return;
        }
        let current = match current {
            Action::Plan(PlanAction::SelectLead(session, _)) => {
                Action::Plan(PlanAction::GoalLeadPicker(session))
            }
            action => action,
        };
        let index = choices
            .iter()
            .position(|action| *action == &current)
            .unwrap_or(0);
        let next = if reverse {
            (index + choices.len() - 1) % choices.len()
        } else {
            (index + 1) % choices.len()
        };
        if let Some(scroll) = &board.inspector_scroll {
            self.state.agent_board.inspector_offset = scroll.offset;
        }
        let anchor = board.list_scroll.as_ref().map(|scroll| scroll.offset);
        self.focus_agent_board_with_anchor(choices[next].clone(), anchor);
    }

    pub(super) fn scroll_agent_board_by_key(
        &mut self,
        board: &BoardLayout,
        current: &Action,
        direction: NamedKey,
    ) -> bool {
        let inspector = board.inspector_scroll.as_ref().filter(|scroll| {
            board.list_scroll.is_none()
                || matches!(
                    current,
                    Action::CloseDetails
                        | Action::CancelEdit
                        | Action::Submit
                        | Action::RefreshInbox(_)
                        | Action::Edit(EditorKind::Message)
                )
                || scroll.actions.contains(current)
        });
        let (region, scroll) = if let Some(scroll) = inspector {
            (BoardScrollRegion::Inspector, Some(scroll))
        } else {
            (BoardScrollRegion::List, board.list_scroll.as_ref())
        };
        let Some(scroll) = scroll else {
            return false;
        };
        let next = match direction {
            NamedKey::Home => 0.,
            NamedKey::End => scroll.max_offset,
            NamedKey::PageUp => scroll.offset - scroll.page_step(),
            NamedKey::PageDown => scroll.offset + scroll.page_step(),
            _ => return false,
        };
        self.scroll_agent_board(region, scroll, next);
        true
    }

    pub(super) fn scroll_agent_board(
        &mut self,
        region: BoardScrollRegion,
        scroll: &agent_board::BoardScroll,
        requested: f32,
    ) {
        let offset = requested.clamp(0., scroll.max_offset);
        if offset == scroll.offset {
            return;
        }
        let panel = &mut self.state.agent_board;
        let fallback = match region {
            BoardScrollRegion::Inspector => {
                panel.inspector_offset = offset;
                if panel
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.kind == EditorKind::NewGoal)
                {
                    Action::CancelEdit
                } else {
                    Action::CloseDetails
                }
            }
            BoardScrollRegion::List => {
                panel.list_offset = offset;
                panel.reveal_inspected_entry = false;
                if panel.workspace_picker_return.is_some() {
                    Action::WorkspacePicker
                } else if panel.editor.as_ref().is_some_and(|editor| {
                    editor.kind.is_plan() && editor.kind != EditorKind::NewGoal
                }) {
                    Action::CancelEdit
                } else if panel.plans.view.is_some() {
                    back_action(panel)
                } else {
                    Action::Toggle
                }
            }
        };
        if panel.focused.as_ref().is_some_and(|action| {
            scroll.actions.contains(action) && !scroll.keeps_focus(action, offset)
        }) {
            panel.focused = Some(if scroll.actions.contains(&fallback) {
                Action::Toggle
            } else {
                fallback
            });
        }
        self.request_redraw();
    }

    pub(super) fn handle_agent_board_accessibility(
        &mut self,
        layout: &daedalus_ui::layout::WorkspaceLayout,
        request: &accesskit::ActionRequest,
    ) -> bool {
        if self.state.active_overlay().is_some() {
            return false;
        }
        if let Some((region, scroll, offset)) =
            crate::accessibility::agent_board_scroll_request(&self.state, layout, request)
        {
            self.scroll_agent_board(region, scroll, offset);
        } else if let Some(action) =
            crate::accessibility::agent_board_action(&self.state, layout, request)
        {
            if request.action == accesskit::Action::Focus {
                self.focus_agent_board(action);
            } else {
                self.activate_agent_board(action);
            }
        } else {
            return false;
        }
        true
    }

    pub(super) fn focus_agent_board(&mut self, action: Action) {
        let board = self
            .compute_current_layout()
            .and_then(|layout| layout.agent_board);
        if let Some(scroll) = board
            .as_ref()
            .and_then(|board| board.inspector_scroll.as_ref())
        {
            self.state.agent_board.inspector_offset = scroll.offset;
        }
        let anchor = board
            .as_ref()
            .and_then(|board| board.list_scroll.as_ref())
            .map(|scroll| scroll.offset);
        self.focus_agent_board_with_anchor(action, anchor);
    }

    fn focus_agent_board_with_anchor(&mut self, action: Action, anchor: Option<f32>) {
        close_goal_lead_picker_unless(&mut self.state.agent_board.editor, &action);
        if let Some(first) = anchor {
            self.state.agent_board.list_offset = first;
            self.state.agent_board.reveal_inspected_entry = false;
        }
        if !matches!(action, Action::TaskFilter | Action::Filter(_))
            && std::mem::take(&mut self.state.agent_board.task_filter_open)
        {
            self.state.agent_board.list_offset = 0.;
        }
        if !matches!(action, Action::InboxPicker | Action::Inbox(_))
            && std::mem::take(&mut self.state.agent_board.inbox_picker_open)
        {
            self.state.agent_board.list_offset = 0.;
        }
        if matches!(action, Action::Field(..)) {
            self.activate_agent_board(action);
        } else {
            self.state.agent_board.focused = Some(action);
            self.request_redraw();
        }
    }

    fn copy_agent_board_selection(&mut self, field: Field, cut: bool) {
        let Some(editor) = self.state.agent_board.editor.as_ref() else {
            return;
        };
        let selection = editor.selection(field);
        if selection.is_empty() {
            return;
        }
        let text = editor.value(field)[selection].to_owned();
        let copied = self.write_clipboard_text(text);
        if let Some(editor) = self.state.agent_board.editor.as_mut() {
            match copied {
                Ok(()) if cut => editor.delete(field),
                Ok(()) => {}
                Err(error) => editor.error = Some(error),
            }
        }
    }

    pub(super) fn agent_board_text(&mut self, text: &str) -> bool {
        if !agent_board::is_visible(&self.state) {
            return false;
        }
        let panel = &mut self.state.agent_board;
        if panel.editor_submitting() {
            return true;
        }
        let (Some(Action::Field(field, session)), Some(editor)) =
            (&panel.focused, &mut panel.editor)
        else {
            return panel.visible == Some(true);
        };
        if editor.session != *session {
            return false;
        }
        if let Some(text) = field.filter_input(text) {
            editor.insert_text(*field, &text);
            self.request_redraw();
        }
        true
    }

    pub(super) fn agent_board_action_at(&self, metrics: ViewportMetrics) -> Option<Action> {
        let layout = self.layout_for(metrics);
        let (x, y) = self.pointer.position;
        let board = layout.agent_board?;
        let painted = self.pointer.painted_agent_board.as_ref()?;
        if Some(painted.0) != self.state.active_workspace_id
            || painted.1.editor_session != board.editor_session
        {
            return None;
        }
        let button = painted.1.action_at(x, y)?;
        let current = board.action_at(x, y)?;
        if current.rect != button.rect
            || current.visible_rect() != button.visible_rect()
            || current.action != button.action
        {
            return None;
        }
        button.action.clone()
    }
}

fn merge_events(events: &mut Vec<Event>, page: EventPage) -> u64 {
    if page.gap {
        events.clear();
    }
    let last = events.last().map_or(0, |event| event.sequence);
    events.extend(
        page.events
            .into_iter()
            .filter(|event| event.sequence > last),
    );
    const RETAINED_EVENTS: usize = 512;
    if events.len() > RETAINED_EVENTS {
        events.drain(..events.len() - RETAINED_EVENTS);
    }
    page.cursor
}

fn close_goal_lead_picker_unless(editor: &mut Option<Editor>, action: &Action) {
    if let Some(editor) = editor
        && !matches!(
            action,
            Action::Plan(PlanAction::GoalLeadPicker(session) | PlanAction::SelectLead(session, _))
                if *session == editor.session
        )
    {
        editor.plan_lead_open = false;
    }
}
