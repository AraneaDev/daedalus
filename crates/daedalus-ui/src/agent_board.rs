use crate::state::AppState;
pub use crate::ui_commands::WorkspaceScope;
pub use daedalus_proto::agent_bus::TaskStage as Stage;
use daedalus_proto::agent_bus::{
    ApprovalMode, Board, Event, EventKind, Outcome, Participant, Request, Task,
};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use std::{collections::HashMap, time::Instant};
use uuid::Uuid;

mod attention;
mod editor;
mod geometry;
mod label_layout;
pub mod plan_queries;
pub(crate) use label_layout::BoardLabelCaches;
pub mod plans;
mod rows;
#[cfg(test)]
mod tests;
pub use attention::AttentionTarget;
pub use editor::{Editor, EditorKind, Field};
pub use geometry::{BoardLayout, BoardScroll, Item, layout};
pub use plans::{PlanAction, PlanView};
use rows::{
    activity_rows, append_wrapped, details_header, details_rows, editor_rows, event_participants,
    inbox_compose, inbox_header, inbox_openers, inbox_rows, participant_heading,
    participant_refresh_rows, participants_rows, task_rows,
};

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Tasks,
    #[serde(rename = "agents", alias = "participants")]
    Participants,
    Inbox,
    Activity,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ActivityType {
    #[default]
    All,
    Results,
    Messages,
}

impl ActivityType {
    fn accepts(self, event: &EventKind) -> bool {
        match self {
            Self::All => true,
            Self::Results => matches!(event, EventKind::TaskFinished { .. }),
            Self::Messages => matches!(event, EventKind::Message { .. }),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Results => "Results",
            Self::Messages => "Messages",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle,
    WorkspacePicker,
    ChooseWorkspace(WorkspaceId),
    SetupNext,
    Tab(Tab),
    Focus(PaneId),
    Lead(String),
    Approve(Uuid),
    Reject(Uuid),
    Mode(ApprovalMode),
    SaveMode,
    Request(Request),
    Edit(EditorKind),
    Field(Field, Uuid),
    SetField(Field, Uuid, String),
    SetOutcome(Outcome),
    ParticipantPicker(Field, Uuid),
    SelectParticipant(Field, Uuid, String),
    Submit,
    CancelEdit,
    InboxPicker,
    Inbox(String),
    RefreshInbox(String),
    RefreshActivity,
    ActivityType(ActivityType),
    ActivityParticipantPicker,
    ActivityParticipant(Option<String>),
    CheckBoard,
    TaskFilter,
    FocusApprovals,
    Filter(Option<String>),
    ParticipantTasks(String),
    TaskDetails(Uuid),
    ResultDetails(u64),
    CloseDetails,
    ConfirmCancel { task: Uuid, redispatch: bool },
    CancelTask { task: Uuid, redispatch: bool },
    FollowUp(u64),
    Plan(PlanAction),
    Attention(AttentionTarget),
    AttentionBack,
}

#[derive(Debug)]
pub struct TerminalVisit {
    pub pane: PaneId,
    pub context: Option<String>,
    pub details: Option<Details>,
    pub attention: Option<AttentionTarget>,
    pub list_offset: f32,
    pub inspector_offset: f32,
    pub refresh: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Details {
    Task(Uuid),
    Result(u64),
    Cancel {
        task: Uuid,
        redispatch: bool,
        stage: Stage,
    },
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
        Some("Select an online orchestrator in Participants before canceling.")
    } else {
        None
    }
}

#[derive(Debug, Default)]
pub struct Inbox {
    pub tasks: Vec<Task>,
    pub events: Vec<Event>,
    pub cursor: u64,
    pub gap: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxReceipt {
    Applied,
    Discarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalDraft {
    pub mode: ApprovalMode,
    pub reviewed: ApprovalMode,
}

#[derive(Debug)]
pub struct ParticipantRoster {
    pub orchestrator: Option<String>,
    pub participants: Vec<Participant>,
}

#[derive(Debug, Default)]
pub struct AgentBoard {
    pub scope: WorkspaceScope,
    pub supported: bool,
    pub plans_supported: bool,
    pub plans: plans::Plans,
    pub workspace: Option<WorkspaceId>,
    pub visible: Option<bool>,
    pub return_to: Option<PaneId>,
    pub terminal_visit: Option<TerminalVisit>,
    pub workspace_picker_return: Option<f32>,
    pub tab: Tab,
    pub list_offset: f32,
    pub focused: Option<Action>,
    pub hovered_action: Option<Action>,
    pub attention_return: Option<AttentionTarget>,
    pub snapshot: Option<Board>,
    pub participant_roster: Option<ParticipantRoster>,
    pub participant_notice: Option<(String, bool)>,
    pub approval_draft: Option<ApprovalDraft>,
    pub pending: Option<Uuid>,
    pub deferred: Option<Request>,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub notice: Option<(String, bool)>,
    pub editor: Option<Editor>,
    pub suspended_goal: Option<Editor>,
    pub inbox_picker_open: bool,
    pub inbox_member: Option<String>,
    pub inbox_load_pending: bool,
    pub inbox_receipt: Option<InboxReceipt>,
    pub inbox_roster_refresh: bool,
    pub inbox_selections: HashMap<WorkspaceId, String>,
    pub inboxes: HashMap<String, Inbox>,
    pub timeline: Vec<Event>,
    pub timeline_cursor: u64,
    pub timeline_gap: bool,
    pub timeline_loaded: bool,
    pub timeline_loading: bool,
    pub timeline_error: Option<String>,
    pub activity_type: ActivityType,
    pub activity_participant: Option<String>,
    pub activity_participant_open: bool,
    pub active_request: Option<Request>,
    pub write_view: Option<(Tab, Option<Details>)>,
    pub submitted_editor: Option<Uuid>,
    pub redispatch: Option<Task>,
    pub cancel_stage: Option<Stage>,
    pub confirmed: bool,
    pub needs_review: bool,
    pub checking: bool,
    pub refresh_queued: bool,
    pub activity_refresh_pending: bool,
    pub details: Option<Details>,
    pub reveal_inspected_entry: bool,
    pub inspector_offset: f32,
    pub filter: Option<String>,
    pub task_filter_open: bool,
}

impl AgentBoard {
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

    pub fn select_default_inbox(&mut self) -> bool {
        if self.tab != Tab::Inbox || self.inbox_member.is_some() {
            return false;
        }
        self.inbox_member = self
            .snapshot
            .as_ref()
            .and_then(|board| board.participants.first())
            .map(|member| member.name.clone());
        self.inbox_member.is_some()
    }

    pub fn inbox_request(&self) -> Option<Request> {
        let name = self.inbox_member.as_ref()?;
        Some(Request::Inbox {
            name: name.clone(),
            after: self.inboxes.get(name).map_or(0, |inbox| inbox.cursor),
        })
    }

    pub fn schedule_inbox_read(&mut self) -> Option<Request> {
        let request = self.inbox_request()?;
        if self
            .inbox_member
            .as_ref()
            .is_some_and(|name| self.reading_inbox(name))
        {
            self.inbox_load_pending = false;
            return None;
        }
        self.inbox_load_pending = true;
        self.pending.is_none().then_some(request)
    }

    fn reading_inbox(&self, name: &str) -> bool {
        self.inbox_receipt.is_none()
            && matches!(&self.active_request, Some(Request::Inbox { name: pending, .. }) if pending == name)
    }

    pub fn fail_inbox(&mut self, name: &str, error: &str) {
        self.inbox_load_pending = false;
        self.inbox_roster_refresh = true;
        self.inboxes.entry(name.into()).or_default().error =
            Some(format!("Could not refresh inbox. {error}"));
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
        if self.tab != Tab::Participants || self.editor.is_some() || self.plans.view.is_some() {
            return;
        }
        if let Some(Action::Request(Request::Leave { name })) = &self.focused
            && (self.participant_removal_blocker(name).is_some()
                || self.snapshot.as_ref().is_some_and(|board| {
                    !board.participants.iter().any(|member| member.name == *name)
                }))
        {
            self.focused = Some(Action::Tab(Tab::Participants));
        }
    }

    pub fn dismiss_details(&mut self, restore_entry: bool) {
        let details = self.details.take();
        self.reveal_inspected_entry = false;
        if restore_entry && self.restore_attention_focus() {
            return;
        }
        self.attention_return = None;
        self.focused = Some(if restore_entry {
            match details {
                Some(Details::Task(id) | Details::Cancel { task: id, .. })
                    if self.tab == Tab::Tasks
                        && self
                            .snapshot
                            .as_ref()
                            .and_then(|board| board.task(id))
                            .is_some_and(|task| {
                                self.filter.as_ref().is_none_or(|name| task.to == *name)
                            }) =>
                {
                    Action::TaskDetails(id)
                }
                Some(Details::Result(sequence))
                    if self.tab == Tab::Activity && result_event(self, sequence).is_some() =>
                {
                    Action::ResultDetails(sequence)
                }
                _ => Action::Tab(self.tab),
            }
        } else {
            Action::Tab(self.tab)
        });
    }

    pub fn editor_submitting(&self) -> bool {
        self.pending.is_some()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| self.submitted_editor == Some(editor.session))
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
        self.list_offset = 0.;
        self.inspector_offset = 0.;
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
    ParticipantHeading { name_len: usize, separated: bool },
    Context,
    ContextPolicy,
    Explanation,
    SectionStatus { failed: bool },
    BoardFeedback { failed: bool },
    DisabledRemove(ParticipantRemovalBlocker),
    BoardMeta,
    BriefLine,
    ResultBody,
    MessageBody,
    Card,
    AttentionSurface,
    AttentionTitle,
    AttentionReason,
    DisabledAttention,
    DisabledPicker,
    Task { selected: bool },
    Button,
    Selected,
    PendingChoice,
    Primary,
    Approval,
    Checkbox { checked: bool },
    Input,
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
    state.active_workspace_id.is_some()
        && state.agent_board.workspace == state.active_workspace_id
        && state.agent_board.scope.is_current()
        && state.agent_board.visible == Some(true)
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

fn policy_label(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::RequireApproval => "Require approval",
        ApprovalMode::AutoStart => "Direct dispatch",
    }
}

fn submit_label(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::RequireApproval => "Propose task",
        ApprovalMode::AutoStart => "Dispatch task",
    }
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
    pub fn label(&self) -> &'static str {
        match self {
            Self::ChooseOrchestrator(_) => "Choose an orchestrator",
            Self::Register(_) => "Register a terminal",
            Self::Reconnect(_) => "Reconnect a participant",
            Self::OpenAgent => "Open an Agent",
        }
    }

    fn detail(&self) -> &'static str {
        match self {
            Self::ChooseOrchestrator(_) => "Select an online orchestrator in Participants.",
            Self::Register(_) => "Register an open Agent terminal in Participants.",
            Self::Reconnect(_) => "Reconnect a participant or open an Agent terminal.",
            Self::OpenAgent => "Open an Agent terminal, then register it in Participants.",
        }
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

const PARTICIPANT_ACTION_SPAN: f32 = 152.;

fn navigation_row(tab: Tab) -> Vec<Cell> {
    [
        (Tab::Tasks, "Tasks"),
        (Tab::Participants, "Participants"),
        (Tab::Inbox, "Inbox"),
        (Tab::Activity, "Activity"),
    ]
    .into_iter()
    .map(|(destination, text)| {
        control(
            text,
            Action::Tab(destination),
            if tab == destination {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        )
    })
    .collect()
}

pub fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "Completed",
        Outcome::Blocked => "Blocked",
    }
}

pub(crate) const BOARD_TEXT_INSET: f32 = 9.;
pub(crate) const ACTIVITY_REFRESH_LABEL: &str = "Check for new events";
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
pub(crate) const INBOX_MESSAGE_SIZE: f32 = 13.;
pub(crate) const INBOX_MESSAGE_LINE_HEIGHT: f32 = 18.;
const BOARD_ITEM_GAP: f32 = 4.;

pub fn has_activity_participant(panel: &AgentBoard, name: &str) -> bool {
    panel
        .timeline
        .iter()
        .chain(panel.snapshot.iter().flat_map(|board| &board.recent))
        .any(|event| event_participants(&event.kind).contains(&Some(name)))
        || panel
            .snapshot
            .as_ref()
            .is_some_and(|board| board.participants.iter().any(|member| member.name == name))
}

pub(crate) const COMPACT_NAVIGATION_WIDTH: f32 = 400.;
pub(crate) const COMPACT_CONTEXT_WIDTH: f32 = 630.;
// Keep the tab strip’s compact layout in step with the browser’s 460 px breakpoint.
pub(crate) const COMPACT_TAB_STRIP_WIDTH: f32 = 460.;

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
