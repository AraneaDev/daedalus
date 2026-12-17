//! Pure reducers that apply an agent board reply to the panel state.

use crate::agent_board::{
    self, Action, AgentBoard, ComposeBox, Editor, EditorKind, Field, SubmittedMessage,
};
use daedalus_proto::WorkspaceId;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Event, EventPage, PERSON, Request, Task};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub fn merge_events(events: &mut Vec<Event>, page: EventPage) -> u64 {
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
pub struct ReplyContext {
    pub active: Option<Request>,
    active_message: Option<SubmittedMessage>,
    pub listing: bool,
    pub listing_succeeded: bool,
    pub timeline_missing: bool,
    pub checked: bool,
    pub same_selection: bool,
    pub submitted_editor: Option<Uuid>,
    pub redispatch: Option<Task>,
    pub confirmed: bool,
    pub next: Option<Request>,
    pub next_message: Option<SubmittedMessage>,
    pub queued_policy: bool,
    pub roster_ready: bool,
    pub failed_refresh: bool,
    pub succeeded: bool,
}

pub fn take_reply_context(
    panel: &mut AgentBoard,
    result: &Result<Option<Board>, String>,
) -> ReplyContext {
    panel.pending = None;
    let active = panel.active_request.take();
    let listing = active == Some(Request::List);
    let listing_succeeded = listing && result.is_ok();
    // A timeline reply arrives before its accompanying board snapshot.
    let timeline_missing = matches!(active, Some(Request::Timeline { .. }))
        && std::mem::take(&mut panel.timeline_loading);
    let checked = std::mem::take(&mut panel.checking);
    let same_selection = panel.write_view.take() == Some(panel.details);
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
        active_message: panel.active_message.take(),
        listing,
        listing_succeeded,
        timeline_missing,
        checked,
        same_selection,
        submitted_editor,
        redispatch,
        confirmed,
        next,
        next_message: panel.deferred_message.take(),
        queued_policy,
        roster_ready,
        failed_refresh,
        succeeded,
    }
}

/// Applies a fresh board snapshot.
pub fn apply_board_snapshot(
    panel: &mut AgentBoard,
    board: Board,
    context: &ReplyContext,
    ticket: Uuid,
    visible: bool,
) {
    panel.participant_roster = None;
    let policy_matches = panel
        .approval_draft
        .is_some_and(|draft| draft.mode == board.mode);
    if policy_matches {
        panel.approval_draft = None;
        // The saved policy closes its popover and returns focus to the chip.
        if panel.popover == Some(agent_board::Popover::Policy) {
            panel.popover = None;
            if matches!(panel.focused, Some(Action::SaveMode | Action::Mode(_))) {
                panel.focused = Some(Action::Popover(Some(agent_board::Popover::Policy)));
            }
        } else if panel.focused == Some(Action::SaveMode) {
            panel.focused = Some(Action::Mode(board.mode));
        }
    }
    if context.timeline_missing {
        panel.timeline_error = Some("Unexpected Activity response.".into());
    }
    if let Some(editor) = &mut panel.editor
        && let Err(error) = editor.refresh_policy(&board)
    {
        editor.error = Some(error);
    }
    if panel
        .work_filter
        .as_ref()
        .is_some_and(|name| !board.participants.iter().any(|member| member.name == *name))
    {
        panel.work_filter = None;
    }
    repair_focus_after_snapshot(panel, &board);
    let latest = board.recent.last().map_or(0, |event| event.sequence);
    let more_history = match &context.active {
        Some(Request::Timeline { after }) => {
            *after < panel.timeline_cursor && panel.timeline_cursor < latest
        }
        _ => false,
    };
    if more_history {
        panel.refresh_at = Some(Instant::now());
    }
    let first_snapshot = panel.snapshot.is_none();
    panel.snapshot = Some(board);
    panel.sync_participant_removal_focus();
    // The conversation is on screen from the start, so its events follow the first board.
    if first_snapshot && !panel.timeline_loaded && !panel.timeline_loading {
        panel.activity_refresh_pending = true;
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
            // A plain confirmation fades; one that asks for a check stays until acted on.
            panel.notice_expires =
                (!panel.needs_review).then(|| Instant::now() + agent_board::ROUTINE_NOTICE_TTL);
        }
        // The conversation is on screen, so a refresh reads it too.
        panel.activity_refresh_pending |= panel.timeline_loaded;
    }
    if visible && context.queued_policy && policy_matches {
        panel.notice = Some(("Approval mode is already current.".into(), false));
    }
    if !context.listing && (context.checked || !panel.needs_review) {
        panel.error = None;
        panel.needs_review = false;
    }
}

/// Moves focus off actions that the incoming snapshot no longer offers.
pub fn repair_focus_after_snapshot(panel: &mut AgentBoard, board: &Board) {
    let orchestrator_online = board
        .orchestrator
        .as_deref()
        .is_some_and(|name| board.participant_online(name));
    let missing_action = match panel.focused {
        Some(Action::SetupNext) if panel.supported && panel.plans.view.is_none() => {
            orchestrator_online
        }
        Some(Action::Edit(EditorKind::Dispatch)) => !orchestrator_online,
        // "Add an open terminal" goes once its terminal is on the board.
        Some(Action::Edit(EditorKind::Join(pane))) if panel.editor.is_none() => {
            board.participants.iter().any(|member| member.pane == pane)
        }
        _ => false,
    };
    if missing_action {
        panel.focused = Some(panel.region_focus());
    }
    // A filter on an agent that left the board goes with it.
    if panel
        .work_filter
        .as_ref()
        .is_some_and(|name| !board.participants.iter().any(|member| member.name == *name))
    {
        panel.work_filter = None;
    }
    if let Some(Action::FilterWork(name)) = &panel.focused
        && (name.is_none() && panel.work_filter.is_none()
            || name
                .as_ref()
                .is_some_and(|name| !board.participants.iter().any(|member| member.name == *name)))
    {
        panel.focused = Some(panel.region_focus());
        panel.work_offset = 0.;
    }
    // The drawer of an agent that left the board closes, and focus returns to the board.
    if let Some(name) = panel.agent_drawer.clone()
        && !board.participants.iter().any(|member| member.name == name)
    {
        panel.close_agent_drawer();
        panel.clear_drawer_openers();
        panel.focused = Some(panel.region_focus());
    }
    if panel.details.is_none()
        && let Some(Action::TaskDetails(id)) = panel.focused
        && board.task(id).is_none_or(|task| {
            panel
                .work_filter
                .as_ref()
                .is_some_and(|name| task.to != *name)
        })
    {
        panel.focused = Some(match &panel.work_filter {
            Some(name) => Action::FilterWork(Some(name.clone())),
            None => panel.region_focus(),
        });
        panel.work_offset = 0.;
    }
}

/// Returns to the view saved before visiting a terminal, once its board refresh lands.
pub fn restore_terminal_visit(panel: &mut AgentBoard, visible: bool, ticket: Uuid) {
    if visible
        && panel
            .terminal_visit
            .as_ref()
            .is_some_and(|visit| visit.refresh == Some(ticket))
        && let Some(visit) = panel.terminal_visit.take()
    {
        panel.team_offset = visit.team_offset;
        panel.work_offset = visit.work_offset;
        panel.conversation_offset = visit.conversation_offset;
        panel.drawer_offset = visit.drawer_offset;
        if let Some(agent_board::Details::Task(task)) = visit.details
            && let Some(board) = &panel.snapshot
            && let Some(selected) = board.task(task)
            && (board.proposals.iter().any(|proposal| proposal.id == task)
                || panel
                    .work_filter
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
        } else if visit.details.is_some()
            && let Some(name) = &panel.work_filter
        {
            panel.focused = Some(Action::FilterWork(Some(name.clone())));
        } else {
            panel.focused = Some(panel.region_focus());
        }
    }
}

/// The notice a successful write shows, by the request that made it. `auto_start` says
/// whether a new task went straight to its recipient.
fn completion_notice(request: &Request, auto_start: bool) -> Option<String> {
    Some(match request {
        Request::Approve { .. } => "Task approved.".into(),
        Request::Reject { .. } => "Task rejected.".into(),
        Request::Cancel { .. } => "Task canceled.".into(),
        Request::Finish { .. } => "Task finished.".into(),
        Request::SetApprovalMode { .. } => "Approval mode updated.".into(),
        Request::Dispatch { to, .. } if auto_start => format!("Task dispatched to {to}."),
        Request::Dispatch { .. } => "Task proposed. It waits for approval.".into(),
        Request::Send { to, .. } => daedalus_proto::board_copy::message_sent(to),
        Request::Join { name, .. } => format!("{name} registered."),
        Request::Leave { name } => format!("{name} removed from the board."),
        Request::SelectOrchestrator { name } => format!("{name} is now the orchestrator."),
        Request::Claim { name } => format!("{name} claimed the next task."),
        _ => return None,
    })
}

impl ReplyContext {
    fn unchanged_message_box(&self, panel: &AgentBoard) -> Option<ComposeBox> {
        let message = self.active_message.as_ref()?;
        let Request::Send { from, to, .. } = self.active.as_ref()? else {
            return None;
        };
        if from != PERSON || panel.compose_value(message.origin) != message.draft {
            return None;
        }
        match message.origin {
            ComposeBox::Conversation => Some(ComposeBox::Conversation),
            ComposeBox::Thread if panel.agent_drawer.as_ref() == Some(to) => {
                Some(ComposeBox::Thread)
            }
            _ => None,
        }
    }
}

/// Applies what a successful write changes besides the snapshot: its notice, the
/// editor it closes, the details it dismisses and the follow-up editor it opens.
pub fn apply_success_follow_ups(
    panel: &mut AgentBoard,
    context: &ReplyContext,
    workspace: WorkspaceId,
) {
    if !context.failed_refresh {
        let auto_start = panel
            .snapshot
            .as_ref()
            .is_some_and(|board| board.mode == ApprovalMode::AutoStart);
        let notice = context
            .active
            .as_ref()
            .and_then(|request| completion_notice(request, auto_start));
        if let Some(notice) = notice {
            panel.notice = Some((notice, false));
        }
    }
    // A sent message leaves the box empty, unless the person already wrote something else.
    if let Some(origin) = context.unchanged_message_box(panel) {
        panel.set_box(origin, String::new());
        if origin == ComposeBox::Conversation
            && let Some(Request::Send { to, .. }) = &context.active
        {
            // A message the Agent filter would hide shows under Everyone instead.
            if panel
                .conversation
                .agent
                .as_ref()
                .is_some_and(|agent| agent != to)
            {
                panel.conversation.agent = None;
                panel.conversation_offset = f32::INFINITY;
            }
            if panel.focused.is_none() {
                panel.focused = Some(Action::ComposeField);
            }
        }
    }
    if matches!(context.active, Some(Request::Join { .. })) && panel.plans_supported {
        panel.plans.refresh_at = Some(Instant::now());
    }
    if context.submitted_editor.is_some()
        && panel.editor.as_ref().map(|editor| editor.session) == context.submitted_editor
        && !panel.restore_goal_draft(Some(workspace))
    {
        let closed = panel.editor.take();
        if matches!(context.active, Some(Request::Finish { .. })) {
            panel.details = None;
        }
        panel.clear_drawer_openers();
        if !panel.restore_attention_focus() {
            panel.focused = Some(if panel.details.is_some() {
                Action::CloseDetails
            } else {
                closed.map_or_else(
                    || panel.region_focus(),
                    |editor| match editor.kind {
                        // The new agent's card.
                        EditorKind::Join(_) => {
                            Action::FilterWork(Some(editor.value(Field::Name).trim().to_string()))
                        }
                        _ => panel.editor_region_focus(&editor.kind),
                    },
                )
            });
        }
        panel.drawer_offset = 0.;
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
        && let Some(task) = &context.redispatch
        && panel.editor.is_none()
        && let Some(board) = &panel.snapshot
    {
        let editor = Editor::follow_up(board, Some(task), None);
        panel.focused = Some(Action::ParticipantPicker(Field::To, editor.session));
        panel.editor = Some(editor);
        panel.drawer_offset = 0.;
    }
}

pub fn apply_board_error(panel: &mut AgentBoard, error: String, context: &ReplyContext) {
    if context.listing {
        panel.participant_notice = Some((
            daedalus_proto::board_copy::team_refresh_failed(&error),
            true,
        ));
    } else if context.timeline_missing {
        panel.timeline_error = Some(error);
    } else {
        panel.error = Some(if context.confirmed {
            format!("Operation succeeded. Refresh the board to see the latest state. {error}")
        } else if context.checked {
            daedalus_proto::board_copy::board_refresh_failed(&error)
        } else {
            error
        });
        panel.needs_review |=
            context.confirmed || context.active.as_ref().is_some_and(Request::is_write);
    }
    // A message from the agent drawer that did not go keeps its text and says why there.
    if !context.confirmed && context.unchanged_message_box(panel) == Some(ComposeBox::Thread) {
        // The text shows once, beside the box, not also in the header.
        panel.thread_error = panel.error.take();
    }
}
