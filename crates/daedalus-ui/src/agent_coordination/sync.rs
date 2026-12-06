use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{Board, Event, EventPage, Reply, Request, Task};
use daedalus_ui::agent_board::{
    self, Action, AgentBoard, Details, Editor, EditorKind, Field, InboxReceipt, ParticipantRoster,
    Tab,
};
use daedalus_ui::bridge::{AgentBoardCheck, UiCommand};
use daedalus_ui::state::ConnectionState;
use std::time::{Duration, Instant};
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
        if panel.needs_review && request.is_write() {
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
        if request.is_write() {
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

/// What `complete_agent_board` reads and clears from the panel before applying a reply.
struct ReplyContext {
    active: Option<Request>,
    inbox_receipt: Option<InboxReceipt>,
    listing: bool,
    listing_succeeded: bool,
    timeline_missing: bool,
    checked: bool,
    same_selection: bool,
    submitted_editor: Option<Uuid>,
    redispatch: Option<Task>,
    confirmed: bool,
    next: Option<Request>,
    queued_policy: bool,
    roster_ready: bool,
    failed_refresh: bool,
    succeeded: bool,
}

impl ReplyContext {
    fn active_inbox(&self) -> Option<&String> {
        match &self.active {
            Some(Request::Inbox { name, .. }) => Some(name),
            _ => None,
        }
    }
}

fn take_reply_context(
    panel: &mut AgentBoard,
    result: &Result<Option<Board>, String>,
) -> ReplyContext {
    panel.pending = None;
    let active = panel.active_request.take();
    let inbox_receipt = panel.inbox_receipt.take();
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
    let roster_ready = matches!(result, Ok(Some(_)));
    let failed_refresh = confirmed && result.is_err();
    let succeeded = confirmed || result.is_ok() && active.as_ref().is_some_and(Request::is_write);
    ReplyContext {
        active,
        inbox_receipt,
        listing,
        listing_succeeded,
        timeline_missing,
        checked,
        same_selection,
        submitted_editor,
        redispatch,
        confirmed,
        next,
        queued_policy,
        roster_ready,
        failed_refresh,
        succeeded,
    }
}

/// Applies a fresh board snapshot and returns the inbox it removed, if any.
fn apply_board_snapshot(
    panel: &mut AgentBoard,
    board: Board,
    context: &ReplyContext,
    workspace: WorkspaceId,
    ticket: Uuid,
    visible: bool,
) -> Option<String> {
    let mut removed_inbox = None;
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
    if context.timeline_missing {
        panel.timeline_error = Some("Unexpected Activity response.".into());
    }
    let inbox_focus_removed = matches!(&panel.focused, Some(Action::Inbox(name) | Action::RefreshInbox(name))
        if !board.participants.iter().any(|member| member.name == *name))
        || (panel.focused == Some(Action::InboxPicker) && board.participants.is_empty());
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
    if panel
        .filter
        .as_ref()
        .is_some_and(|name| !board.participants.iter().any(|member| member.name == *name))
    {
        panel.filter = None;
    }
    repair_focus_after_snapshot(panel, &board);
    let latest = board.recent.last().map_or(0, |event| event.sequence);
    let more_history = match &context.active {
        Some(Request::Timeline { after }) if panel.tab == Tab::Activity => {
            *after < panel.timeline_cursor && panel.timeline_cursor < latest
        }
        Some(Request::Inbox { name, after })
            if context.inbox_receipt == Some(InboxReceipt::Applied)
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
    if context.inbox_receipt.is_none()
        && let Some(name) = context.active_inbox()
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
            (Some(Action::RefreshInbox(_)), Some(name)) => Action::RefreshInbox(name.clone()),
            _ => Action::Tab(panel.tab),
        });
        panel.list_offset = 0.;
    }
    restore_terminal_visit(panel, visible, ticket);
    if context.checked {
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
    if visible && context.queued_policy && policy_matches {
        panel.notice = Some(("Approval mode is already current.".into(), false));
    }
    if !context.listing && (context.checked || !panel.needs_review) {
        panel.error = None;
        panel.needs_review = false;
    }
    removed_inbox
}

/// Moves focus off actions that the incoming snapshot no longer offers.
fn repair_focus_after_snapshot(panel: &mut AgentBoard, board: &Board) {
    let orchestrator_online = board
        .orchestrator
        .as_deref()
        .is_some_and(|name| board.participant_online(name));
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
        && board
            .task(id)
            .is_none_or(|task| panel.filter.as_ref().is_some_and(|name| task.to != *name))
    {
        panel.focused = Some(if board.participants.is_empty() {
            Action::Tab(Tab::Tasks)
        } else {
            Action::TaskFilter
        });
        panel.list_offset = 0.;
    }
}

/// Returns to the view saved before visiting a terminal, once its board refresh lands.
fn restore_terminal_visit(panel: &mut AgentBoard, visible: bool, ticket: Uuid) {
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
            && let Some(selected) = board.task(task)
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
}

fn apply_board_error(panel: &mut AgentBoard, error: String, context: &ReplyContext) {
    if context.listing {
        panel.participant_notice = Some((format!("Could not refresh participants. {error}"), true));
    } else if context.timeline_missing {
        panel.timeline_error = Some(error);
    } else if let Some(name) = context.active_inbox() {
        if panel.tab == Tab::Inbox && panel.inbox_member.as_ref() == Some(name) {
            match context.inbox_receipt {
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
    } else {
        panel.error = Some(if context.confirmed {
            format!("Operation succeeded. Refresh the board to see the latest state. {error}")
        } else if context.checked {
            format!("Could not refresh board. {error}")
        } else {
            error
        });
        panel.needs_review |=
            context.confirmed || context.active.as_ref().is_some_and(Request::is_write);
    }
}
