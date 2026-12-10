use crate::state::AppState;
pub use crate::ui_commands::WorkspaceScope;
pub use daedalus_proto::agent_bus::TaskStage as Stage;
use daedalus_proto::agent_bus::{Board, EventKind, Request, Task};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use std::time::Instant;
use uuid::Uuid;

mod attention;
mod editor;
mod geometry;
mod label_layout;
mod local_time;
mod mission;
pub(crate) mod model;
mod plan_editor;
pub mod plan_queries;
pub mod reply;
mod requests;
pub(crate) use label_layout::BoardLabelCaches;
pub mod plans;
mod rows;
#[cfg(test)]
mod tests;
pub use attention::AttentionTarget;
pub use editor::{Editor, EditorKind, Field};
pub use geometry::{
    BoardLayout, BoardScroll, Item, layout, needs_you_first_hidden, needs_you_neighbour,
};
pub use mission::{FrameMode, Region, Regions, regions};
pub use model::{
    Action, ActivityType, AgentBoard, ApprovalDraft, ComposeCursor, ConversationFilter, Details,
    Drawer, GoalView, ParticipantRoster, Popover, TerminalVisit,
};
pub use plans::{PlanAction, PlanView};
pub use requests::{BeginOutcome, Dispatch, RequestFollowup};
use rows::{
    active_plan, append_wrapped, board_events, compose_rows, conversation_feed_rows,
    details_header, details_rows, editor_rows, roster_rows, team_heading_row, team_rows,
    wall_clock_ms, work_rows,
};

impl ActivityType {
    fn accepts(self, event: &EventKind) -> bool {
        match self {
            Self::All => true,
            Self::Results => matches!(event, EventKind::TaskFinished { .. }),
            Self::Messages => matches!(event, EventKind::Message { .. }),
        }
    }

    fn label(self) -> &'static str {
        use daedalus_proto::board_copy::{FILTER_ALL, FILTER_MESSAGES, FILTER_RESULTS};
        match self {
            Self::All => FILTER_ALL,
            Self::Results => FILTER_RESULTS,
            Self::Messages => FILTER_MESSAGES,
        }
    }
}

pub fn cancellation_blocker(
    board: &Board,
    id: Uuid,
    expected: Stage,
    redispatch: bool,
) -> Option<&'static str> {
    if board.stage(id) != Some(expected) {
        Some("The task changed. Return to review its current state.")
    } else if redispatch
        && board
            .task(id)
            .is_some_and(|task| board.participant_online(&task.to))
    {
        Some("The participant reconnected. Review the current assignment.")
    } else if !board
        .orchestrator
        .as_ref()
        .is_some_and(|name| board.participant_online(name))
    {
        Some("Select an online orchestrator in Team before canceling.")
    } else {
        None
    }
}

impl AgentBoard {
    /// Now, for the board's ages: the fixed clock when one is set, else the wall clock.
    pub fn now_ms(&self) -> u64 {
        self.clock.unwrap_or_else(wall_clock_ms)
    }

    pub fn participant_refresh_pending(&self) -> bool {
        self.active_request == Some(Request::List) || self.deferred == Some(Request::List)
    }

    pub fn discard_approval_draft(&mut self) {
        if self.approval_draft.take().is_some()
            && matches!(self.deferred, Some(Request::SetApprovalMode { .. }))
        {
            self.deferred = None;
        }
    }

    pub fn can_refresh_board(&self) -> bool {
        (self.supported || self.plans_supported)
            && !self.checking
            && !self.refresh_queued
            && !self.plans.checking
            && !self.active_request.as_ref().is_some_and(Request::is_write)
            && !self.deferred.as_ref().is_some_and(Request::is_write)
            && !self.plans.busy()
            && (self.supported || self.plans.pending.is_none())
    }

    /// The UTC offset, in minutes, the conversation shows `at_ms` in.
    pub fn utc_offset_at(&self, at_ms: u64) -> i32 {
        self.utc_offset
            .unwrap_or_else(|| local_time::utc_offset_minutes(at_ms))
    }

    /// Where the conversation box's selection runs, in bytes of the draft.
    pub fn compose_selection(&self) -> std::ops::Range<usize> {
        self.conversation_cursor
            .0
            .selection_endpoints(&self.conversation_draft)
    }

    /// Replaces the draft, with the caret at its end.
    pub fn set_compose(&mut self, text: String) {
        self.conversation_cursor =
            model::ComposeCursor(crate::state::line_cursor::LineCursor::at_end(&text));
        self.conversation_draft = text;
        self.conversation_error = None;
    }

    /// Types into the conversation box, replacing its selection. The box holds one line.
    pub fn compose_insert(&mut self, text: &str) {
        // Pasted lines join with a space rather than running together.
        let text = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
        if let Some(text) = crate::text_edit::filter_modal_text(&text, true) {
            self.conversation_cursor
                .0
                .push_text(&mut self.conversation_draft, &text);
            self.conversation_error = None;
        }
    }

    pub fn compose_backspace(&mut self) {
        if self
            .conversation_cursor
            .0
            .pop_char(&mut self.conversation_draft)
        {
            self.conversation_error = None;
        }
    }

    pub fn compose_delete(&mut self) {
        if self
            .conversation_cursor
            .0
            .delete_char(&mut self.conversation_draft)
        {
            self.conversation_error = None;
        }
    }

    pub fn compose_move(&mut self, movement: crate::text_edit::SearchMove, select: bool) {
        self.conversation_cursor
            .0
            .move_cursor(&self.conversation_draft, movement, select);
    }

    pub fn compose_select_all(&mut self) {
        self.conversation_cursor
            .0
            .select_all(&self.conversation_draft);
    }

    /// The selected text of the conversation box.
    pub fn compose_selected(&self) -> &str {
        &self.conversation_draft[self
            .conversation_cursor
            .0
            .selection(&self.conversation_draft)]
    }

    /// The message the box would send: from the person, to the agent a leading `@name`
    /// names or to the team. An unknown name is refused with the reason.
    pub fn compose_request(&self) -> Option<Result<Request, String>> {
        let (to, text) = daedalus_proto::board_copy::compose_address(&self.conversation_draft)?;
        if to != daedalus_proto::agent_bus::TEAM
            && !self
                .snapshot
                .as_ref()
                .is_some_and(|board| board.participants.iter().any(|member| member.name == to))
        {
            return Some(Err(daedalus_proto::board_copy::unknown_agent(to)));
        }
        Some(Ok(Request::Send {
            from: daedalus_proto::agent_bus::PERSON.into(),
            to: to.into(),
            text: text.into(),
        }))
    }

    pub fn participant_removal_blocker(&self, name: &str) -> Option<ParticipantRemovalBlocker> {
        if self
            .plans
            .board
            .as_ref()
            .and_then(|board| board.active.as_ref())
            .is_some_and(|plan| plan.lead == name || plan.team.iter().any(|member| member == name))
        {
            Some(ParticipantRemovalBlocker::ActiveGoal)
        } else if self.snapshot.as_ref().is_some_and(|board| {
            board
                .tasks
                .iter()
                .chain(&board.proposals)
                .any(|task| task.to == name)
        }) {
            Some(ParticipantRemovalBlocker::Assignments)
        } else {
            None
        }
    }

    pub fn sync_participant_removal_focus(&mut self) {
        if self.editor.is_some() || self.plans.view.is_some() {
            return;
        }
        // The open question belongs to one participant; a blocker or departure closes it.
        let asking = match &self.focused {
            Some(Action::Request(Request::Leave { name }) | Action::ConfirmLeave(Some(name))) => {
                Some(name.clone())
            }
            Some(Action::ConfirmLeave(None)) => self.confirm_leave.clone(),
            _ => None,
        }
        .or_else(|| self.confirm_leave.clone());
        if let Some(name) = asking
            && (self.participant_removal_blocker(&name).is_some()
                || self.snapshot.as_ref().is_some_and(|board| {
                    !board.participants.iter().any(|member| member.name == name)
                }))
        {
            if matches!(
                self.focused,
                Some(Action::Request(Request::Leave { .. }) | Action::ConfirmLeave(_))
            ) {
                self.focused = Some(Action::Request(Request::List));
            }
            self.confirm_leave = None;
        }
    }

    pub fn dismiss_details(&mut self, restore_entry: bool) {
        let details = self.details.take();
        self.reveal_inspected_entry = false;
        let opener = self.drawer_return.take();
        if restore_entry && self.restore_attention_focus() {
            return;
        }
        self.attention_return = None;
        let workspace = self.workspace;
        let board = self.snapshot.as_ref();
        let work_row = |id: Uuid| {
            board
                .and_then(|board| board.tasks.iter().find(|task| task.id == id))
                .is_some_and(|task| {
                    self.work_filter
                        .as_ref()
                        .is_none_or(|name| task.to == *name)
                })
        };
        let proposal = |id: Uuid| {
            board.is_some_and(|board| board.proposals.iter().any(|proposal| proposal.id == id))
        };
        self.focused = Some(if restore_entry {
            match (details, workspace) {
                (Some(Details::Task(id) | Details::Cancel { task: id, .. }), _) if work_row(id) => {
                    Action::TaskDetails(id)
                }
                // A proposal is not a Work row; its decision card in Needs you is.
                (Some(Details::Task(id) | Details::Cancel { task: id, .. }), Some(workspace))
                    if proposal(id) =>
                {
                    Action::Attention(AttentionTarget {
                        workspace,
                        kind: model::Target::Task(id),
                    })
                }
                (Some(Details::Result(sequence)), _) if result_event(self, sequence).is_some() => {
                    Action::ResultDetails(sequence)
                }
                _ => opener.unwrap_or_else(|| self.region_focus()),
            }
        } else {
            self.region_focus()
        });
    }

    /// What the drawer shows, if one is open. The drawer's content lives in `details`,
    /// `plans.view` and `editor`; this names it.
    pub fn drawer(&self) -> Option<Drawer> {
        if let Some(editor) = &self.editor {
            return Some(Drawer::Edit(editor.kind.clone()));
        }
        match &self.plans.view {
            Some(PlanView::Overview) => return Some(Drawer::Goal(GoalView::History)),
            Some(PlanView::Plan(id) | PlanView::Task(id, _)) => {
                return Some(Drawer::Goal(GoalView::Plan(*id)));
            }
            None => {}
        }
        Some(match self.details? {
            Details::Task(id) | Details::Cancel { task: id, .. } => Drawer::Task(id),
            Details::Result(sequence) => Drawer::Result(sequence),
        })
    }

    /// The header control focus falls back to when what held it goes away: the goal line
    /// when the board has goals, otherwise the board refresh.
    pub fn region_focus(&self) -> Action {
        if self.plans_supported {
            self.goal_line_action()
        } else {
            Action::CheckBoard
        }
    }

    /// Where focus goes once an editor of `kind` has done its work: the region the editor
    /// changed.
    pub fn editor_region_focus(&self, kind: &EditorKind) -> Action {
        match kind {
            // The agent's card.
            EditorKind::Reconnect(name) => Action::FilterWork(Some(name.clone())),
            EditorKind::Rebind { name, .. } => Action::FilterWork(Some(name.clone())),
            EditorKind::Join(_) => Action::CheckBoard,
            _ => self.region_focus(),
        }
    }

    /// The goal line's action: the active goal's plan, or the goal history.
    pub fn goal_line_action(&self) -> Action {
        let view = self
            .plans
            .board
            .as_ref()
            .and_then(|board| board.active.as_ref())
            .map_or(GoalView::History, |plan| GoalView::Plan(plan.id));
        Action::OpenDrawer(Drawer::Goal(view))
    }

    pub fn editor_submitting(&self) -> bool {
        self.pending.is_some()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| self.submitted_editor == Some(editor.session))
    }

    /// The action Escape triggers: the innermost open layer closes first.
    pub fn escape_action(&self, multiple_workspaces: bool) -> Action {
        if multiple_workspaces && self.workspace_picker_return.is_some() {
            Action::WorkspacePicker
        } else if self.popover.is_some() {
            Action::Popover(None)
        } else if self.agent_picker_open {
            Action::ConversationAgentPicker
        } else if let Some(editor) = self.editor.as_ref() {
            if editor.plan_lead_open {
                Action::Plan(PlanAction::GoalLeadPicker(editor.session))
            } else if let Some(field) = editor.open_participant_picker
                && !self.editor_submitting()
            {
                Action::ParticipantPicker(field, editor.session)
            } else {
                Action::CancelEdit
            }
        } else if matches!(self.plans.view, Some(PlanView::Plan(_)))
            && matches!(
                self.drawer_return,
                Some(Action::OpenDrawer(Drawer::Goal(GoalView::Plan(_))))
            )
        {
            // The goal line opened this plan; Escape closes the drawer rather than paging
            // back through the history.
            Action::CloseDrawer
        } else if self.plans.view.is_some() {
            plans::back_action(self)
        } else if self.details.is_some() {
            Action::CloseDetails
        } else {
            Action::Toggle
        }
    }

    pub fn editor_feedback(&self) -> Option<(&str, bool)> {
        let editor = self
            .editor
            .as_ref()
            .filter(|editor| !editor.kind.is_plan())?;
        if self.editor_submitting() {
            Some(("Submitting changes…", false))
        } else {
            editor.error.as_deref().map(|message| (message, true))
        }
    }

    pub fn restore_goal_draft(&mut self, workspace: Option<WorkspaceId>) -> bool {
        if self.workspace != workspace || !self.scope.is_current() || !self.plans_supported {
            return false;
        }
        let (Some(join), Some(goal)) = (&self.editor, &self.suspended_goal) else {
            return false;
        };
        if !matches!(join.kind, EditorKind::Join(_)) || join.goal_parent != Some(goal.session) {
            return false;
        }
        if goal.goal_submitted {
            self.plans.refresh_at = Some(Instant::now());
        }
        self.focused = Some(Action::Field(Field::Goal, goal.session));
        self.editor = self.suspended_goal.take();
        self.work_offset = 0.;
        self.drawer_offset = 0.;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticipantRemovalBlocker {
    ActiveGoal,
    Assignments,
}

impl ParticipantRemovalBlocker {
    pub fn message(self) -> &'static str {
        match self {
            Self::ActiveGoal => "Close the active goal before removing this participant.",
            Self::Assignments => {
                "Finish or cancel this participant’s assignments before removing them."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Title,
    EditorTitle,
    Muted,
    EditorFeedback,
    Section,
    Context,
    ContextPolicy,
    Explanation,
    SectionStatus {
        failed: bool,
    },
    BoardFeedback {
        failed: bool,
    },
    DisabledRemove(ParticipantRemovalBlocker),
    BoardMeta,
    BriefLine,
    ResultBody,
    MessageBody,
    /// A message's "{HH:MM} · {from} → {to}" line over its text.
    MessageMeta,
    /// A result in the conversation: a card edged in its outcome's tone.
    ResultCard {
        tone: daedalus_proto::board_copy::Tone,
    },
    /// The quiet line a run of routine events folds into.
    FoldLine,
    Card,
    AttentionSurface,
    AttentionTitle,
    AttentionReason,
    DisabledAttention,
    DisabledPicker,
    Task {
        selected: bool,
    },
    Button,
    Selected,
    PendingChoice,
    Primary,
    /// A control that removes something; drawn in the error colour.
    Danger,
    Approval,
    Checkbox {
        checked: bool,
    },
    Input,
    /// An agent card's surface; pressing it filters the work to that agent.
    AgentCard {
        selected: bool,
    },
    /// The client's letter on a coloured square; the label names the client.
    ClientMark(char),
    /// An agent's state, or a result's outcome, coloured by its tone.
    StatePill(daedalus_proto::board_copy::Tone),
    /// A quiet badge such as "Nudges off" or "Goal".
    Pill,
    /// The heading of a work column.
    ColumnHeading,
    /// A pane's last line, in the terminal font.
    LastLine,
    /// Splits a row into equal columns; each column's cells follow it.
    ColumnBreak,
}

impl Appearance {
    /// Text painted straight on the board, with no control or card behind it. It starts at
    /// the column edge so headings line up with the buttons and cards around them.
    pub(crate) fn is_bare_text(self) -> bool {
        matches!(
            self,
            Self::Title
                | Self::EditorTitle
                | Self::Muted
                | Self::EditorFeedback
                | Self::Section
                | Self::Context
                | Self::Explanation
                | Self::SectionStatus { .. }
                | Self::BoardMeta
                | Self::BriefLine
                | Self::ResultBody
                | Self::MessageBody
                | Self::MessageMeta
                | Self::FoldLine
                | Self::ColumnHeading
                | Self::LastLine
        )
    }
}

pub fn agent_panes(state: &AppState) -> impl Iterator<Item = PaneId> + '_ {
    state.active_workspace().into_iter().flat_map(|workspace| {
        workspace.panes.iter().copied().filter(|id| {
            state.panes.get(id).is_some_and(|pane| {
                pane.summary.role == PaneRole::Agent
                    && !matches!(
                        pane.summary.status,
                        daedalus_proto::PaneStatus::Exited { .. }
                    )
            })
        })
    })
}

pub fn terminal_context(state: &AppState, pane: PaneId) -> Option<String> {
    let board = &state.agent_board;
    let visit = board.terminal_visit.as_ref()?;
    if visit.pane != pane
        || board.workspace != state.active_workspace_id
        || !board.scope.is_current()
        || is_visible(state)
        || state.panes.get(&pane)?.summary.role != PaneRole::Agent
    {
        return None;
    }
    visit.context.clone()
}

pub fn is_visible(state: &AppState) -> bool {
    state.agent_board_visible()
}

type Cell = (String, Appearance, Option<Action>);
type Rows = Vec<Vec<Cell>>;

fn label(text: impl Into<String>, appearance: Appearance) -> Cell {
    (text.into(), appearance, None)
}

fn control(text: impl Into<String>, action: Action, appearance: Appearance) -> Cell {
    (text.into(), appearance, Some(action))
}

fn button(text: impl Into<String>, action: Action) -> Cell {
    control(text, action, Appearance::Button)
}

pub fn result_event(panel: &AgentBoard, sequence: u64) -> Option<&EventKind> {
    panel
        .timeline
        .iter()
        .chain(panel.snapshot.iter().flat_map(|board| &board.recent))
        .find(|event| event.sequence == sequence)
        .map(|event| &event.kind)
}

pub fn retained_brief(panel: &AgentBoard, id: Uuid) -> Option<&Task> {
    panel
        .timeline
        .iter()
        .chain(panel.snapshot.iter().flat_map(|board| &board.recent))
        .rev()
        .find_map(|event| match &event.kind {
            EventKind::TaskProposed { task } | EventKind::TaskDispatched { task }
                if task.id == id =>
            {
                Some(task)
            }
            _ => None,
        })
}

pub fn eligible_panes<'a>(
    state: &'a AppState,
    board: &'a Board,
    returning_owner: Option<&'a str>,
) -> impl Iterator<Item = PaneId> + 'a {
    agent_panes(state).filter(move |pane| board.can_bind_pane(*pane, returning_owner))
}

pub enum SetupStep {
    ChooseOrchestrator(String),
    Register(PaneId),
    Reconnect(String),
    OpenAgent,
}

impl SetupStep {
    fn copy(&self) -> daedalus_proto::board_copy::SetupStep {
        use daedalus_proto::board_copy::SetupStep as Copy;
        match self {
            Self::ChooseOrchestrator(_) => Copy::Choose,
            Self::Register(_) => Copy::Register,
            Self::Reconnect(_) => Copy::Reconnect,
            Self::OpenAgent => Copy::Open,
        }
    }

    pub fn label(&self) -> &'static str {
        self.copy().label()
    }

    fn detail(&self) -> &'static str {
        self.copy().detail()
    }
}

pub fn setup_step(state: &AppState, board: &Board, goal: bool) -> SetupStep {
    if !goal && let Some(member) = board.participants.iter().find(|member| member.online) {
        SetupStep::ChooseOrchestrator(member.name.clone())
    } else if let Some(pane) = eligible_panes(state, board, None).next() {
        SetupStep::Register(pane)
    } else if let Some(member) = board.participants.first() {
        SetupStep::Reconnect(member.name.clone())
    } else {
        SetupStep::OpenAgent
    }
}

pub fn pane_name(state: &AppState, pane: PaneId) -> String {
    state
        .active_workspace()
        .and_then(|workspace| {
            state
                .terminal_tabs(workspace)
                .into_iter()
                .find(|(id, _)| *id == pane)
        })
        .map(|(_, label)| label)
        .unwrap_or_else(|| pane.to_string())
}

pub(crate) const BOARD_TEXT_INSET: f32 = 9.;
/// How long "Board refreshed." stays before it gives its row back.
pub const ROUTINE_NOTICE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
/// Extra space above a section heading in the board body, so sections read as groups.
const BOARD_SECTION_SPACE: f32 = 10.;
/// Room for a list scrollbar, which sits in the margin when there is one.
pub(crate) const BOARD_SCROLLBAR_GUTTER: f32 = 10.;
pub(crate) const ACTIVITY_REFRESH_LABEL: &str = daedalus_proto::board_copy::CHECK_FOR_NEW_EVENTS;
pub(crate) const BOARD_CONTEXT_FONT_SIZE: f32 = 14.;
pub(crate) const BOARD_CONTEXT_LINE_HEIGHT: f32 = 19.6;
pub(crate) const BOARD_CONTEXT_POLICY_FONT_SIZE: f32 = 13.;
pub(crate) const BOARD_CONTEXT_POLICY_LINE_HEIGHT: f32 = 18.2;
pub(crate) const BOARD_EXPLANATION_FONT_SIZE: f32 = 12.;
pub(crate) const BOARD_EXPLANATION_LINE_HEIGHT: f32 = 16.;
pub(crate) const BOARD_META_SIZE: f32 = 12.;
pub(crate) const BOARD_META_LINE_HEIGHT: f32 = 16.;
pub(crate) const BOARD_RESULT_SIZE: f32 = 13.;
pub(crate) const BOARD_RESULT_LINE_HEIGHT: f32 = 18.;
pub(crate) const MESSAGE_BODY_SIZE: f32 = 13.;
pub(crate) const MESSAGE_BODY_LINE_HEIGHT: f32 = 18.;
const BOARD_ITEM_GAP: f32 = 4.;

pub fn feedback(state: &AppState) -> Option<(&str, bool)> {
    let panel = &state.agent_board;
    if panel.workspace != state.active_workspace_id {
        return None;
    }
    if panel.checking || panel.refresh_queued || panel.plans.checking {
        return Some(("Refreshing board…", false));
    }
    if let Some(error) = &panel.error {
        return Some((error, true));
    }
    if matches!(panel.active_request, Some(Request::Cancel { .. })) {
        return Some(("Canceling task…", false));
    }
    if let Some((message, failed)) = &panel.notice {
        return Some((message, *failed));
    }
    if panel.snapshot.is_none() && panel.supported {
        Some(("Loading workspace participants…", false))
    } else if !panel.supported && !panel.plans_supported {
        Some(("Update the daemon to use the Agent Board.", false))
    } else {
        None
    }
}
