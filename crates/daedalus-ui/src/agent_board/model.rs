//! Agent board state types that `AppState` owns. A leaf module: it imports nothing that
//! depends on `crate::state`, so `state` can hold an `AgentBoard` without importing the
//! board's rendering and input code.

use super::editor::{Editor, EditorKind, Field};
use crate::ui_commands::WorkspaceScope;
use daedalus_proto::agent_bus::TaskStage as Stage;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Event, Outcome, Participant, Request, Task};
use daedalus_proto::agent_plan;
use daedalus_proto::{PaneId, WorkspaceId};
use std::{collections::HashMap, time::Instant};
use uuid::Uuid;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ActivityType {
    #[default]
    All,
    Results,
    Messages,
}

/// What the conversation shows: every event, results or messages, for everyone or for one
/// agent.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ConversationFilter {
    pub kind: ActivityType,
    pub agent: Option<String>,
}

/// Which goal page the goal drawer shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalView {
    Plan(Uuid),
    History,
}

/// What the drawer over the work and the conversation shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drawer {
    Task(Uuid),
    Result(u64),
    Goal(GoalView),
    Agent(String),
    Edit(EditorKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popover {
    Policy,
    MoreActions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle,
    WorkspacePicker,
    ChooseWorkspace(WorkspaceId),
    SetupNext,
    OpenDrawer(Drawer),
    CloseDrawer,
    Popover(Option<Popover>),
    Focus(PaneId),
    Lead(String),
    /// Turns idle nudges on or off for a participant.
    SetNudges {
        name: String,
        enabled: bool,
    },
    /// Copies the brief the daemon could not type into a pane.
    CopyBrief(String),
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
    Conversation(ConversationFilter),
    ActivityParticipantPicker,
    CheckBoard,
    /// Shows one agent's work, or everyone's with `None`. A card's own filter toggles.
    FilterWork(Option<String>),
    /// Shows every Needs you item rather than the first few.
    ExpandNeedsYou,
    /// Hides a question to the person, by its event sequence, on this device.
    DismissAsk(u64),
    /// Opens a message from the person to the agent that asked.
    ReplyTo(String),
    TaskDetails(Uuid),
    ResultDetails(u64),
    CloseDetails,
    ConfirmCancel {
        task: Uuid,
        redispatch: bool,
    },
    /// Asks before removing a participant; `None` keeps it.
    ConfirmLeave(Option<String>),
    CancelTask {
        task: Uuid,
        redispatch: bool,
    },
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
    pub team_offset: f32,
    pub work_offset: f32,
    pub conversation_offset: f32,
    pub drawer_offset: f32,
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
    pub plans: Plans,
    pub workspace: Option<WorkspaceId>,
    pub visible: Option<bool>,
    pub return_to: Option<PaneId>,
    pub terminal_visit: Option<TerminalVisit>,
    pub workspace_picker_return: Option<f32>,
    /// The open popover over the header.
    pub popover: Option<Popover>,
    /// Where focus returns when the drawer or the popover closes.
    pub drawer_return: Option<Action>,
    pub conversation: ConversationFilter,
    /// Scroll offsets of the Needs you band and the regions, in logical pixels.
    pub needs_you_offset: f32,
    pub team_offset: f32,
    pub work_offset: f32,
    pub conversation_offset: f32,
    pub focused: Option<Action>,
    pub hovered_action: Option<Action>,
    pub attention_return: Option<AttentionTarget>,
    pub snapshot: Option<Board>,
    pub participant_roster: Option<ParticipantRoster>,
    pub participant_notice: Option<(String, bool)>,
    /// The participant whose removal waits for a second click.
    pub confirm_leave: Option<String>,
    pub approval_draft: Option<ApprovalDraft>,
    pub pending: Option<Uuid>,
    pub deferred: Option<Request>,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub notice: Option<(String, bool)>,
    /// When a routine confirmation such as "Board refreshed." stops taking a row.
    pub notice_expires: Option<Instant>,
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
    pub activity_participant_open: bool,
    pub active_request: Option<Request>,
    pub write_view: Option<Option<Details>>,
    pub submitted_editor: Option<Uuid>,
    pub redispatch: Option<Task>,
    pub cancel_stage: Option<Stage>,
    pub confirmed: bool,
    pub needs_review: bool,
    pub checking: bool,
    pub refresh_queued: bool,
    /// Which read the next poll makes, in turn.
    pub poll_turn: usize,
    pub activity_refresh_pending: bool,
    pub details: Option<Details>,
    pub reveal_inspected_entry: bool,
    pub drawer_offset: f32,
    pub work_filter: Option<String>,
    /// Needs you shows every item, not only the first few.
    pub needs_you_expanded: bool,
    /// Questions to the person hidden on this device, by event sequence.
    pub dismissed_asks: Vec<u64>,
    /// A fixed now, in Unix milliseconds, for the board's ages. `None` reads the wall
    /// clock; tests set it so ages do not drift.
    pub clock: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlanView {
    Overview,
    Plan(Uuid),
    Task(Uuid, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    Open(PlanView),
    Close,
    NewGoal,
    RegisterTerminal(Uuid, PaneId),
    GoalLeadPicker(Uuid),
    SelectLead(Uuid, String),
    ToggleTeammate(Uuid, String),
    SelectAssignee(Uuid, Option<String>),
    ConfirmStopped(Uuid),
    Approve { plan_id: Uuid, revision: u64 },
    CopyLeadCommand,
    OpenLeadTerminal(Uuid),
    CopyLeadBrief(Uuid),
}

#[derive(Debug, Default)]
pub struct Plans {
    pub board: Option<agent_plan::Board>,
    pub view: Option<PlanView>,
    pub created_goal: Option<Uuid>,
    pub feedback_draft: Option<(Uuid, String)>,
    pub pending: Option<Pending>,
    pub checking: bool,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub write_error: bool,
}

impl Plans {
    pub fn disconnected(&mut self) {
        self.board = None;
        self.pending = None;
        self.checking = false;
        self.refresh_at = None;
        self.error = Some("Reconnect to review workspace plans.".into());
        self.write_error = false;
    }

    pub fn busy(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.write)
    }
}

#[derive(Debug)]
pub struct Pending {
    pub ticket: Uuid,
    pub editor_session: Option<Uuid>,
    pub write: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionTarget {
    pub(super) workspace: WorkspaceId,
    pub(super) kind: Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    Task(Uuid),
    Revision(Uuid, u64),
    Recovery(Uuid, String, Uuid),
    Reconnect(String),
    Writer(PaneId),
    /// An agent waiting for approval in its own terminal.
    Waiting(String),
    /// A blocked result, by its event sequence.
    Blocked(u64),
    /// A question to the person, by its event sequence.
    Asks(u64),
}
