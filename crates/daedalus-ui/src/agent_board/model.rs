//! Agent board state types that `AppState` owns. A leaf module: it imports nothing that
//! depends on `crate::state`, so `state` can hold an `AgentBoard` without importing the
//! board's rendering and input code.

use super::editor::{Editor, EditorKind, Field};
use super::team_draft::{StartResult, TeamAction, TeamDraft, TeamShapes};
use crate::state::line_cursor::LineCursor;
use crate::ui_commands::WorkspaceScope;
use daedalus_proto::agent_bus::TaskStage as Stage;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Event, Outcome, Participant, Request, Task};
use daedalus_proto::agent_plan;
use daedalus_proto::agent_team::WorktreeStatus;
use daedalus_proto::{PaneId, WorkspaceId};
use std::path::PathBuf;
use std::{collections::HashSet, time::Instant};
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

/// What a check of header focus looked at: the focused header action, the window, and the
/// header's buttons. The same inputs give the same answer, so they are not looked at twice.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFocusCheck {
    pub(crate) focused: Action,
    pub(crate) viewport: (u32, u32, u32),
    pub(crate) buttons: Vec<(String, Option<Action>)>,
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
    /// The Start dialog in one of its team modes; its New goal mode is `Edit(NewGoal)`.
    Team,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popover {
    Policy,
    MoreActions,
    /// "Stop team?", before the team stops.
    StopTeam,
    /// "Remove the worktree for {agent}?", under the row's Remove.
    RemoveWorktree,
}

/// Answers to a lead's request for another agent, on its Needs you row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestAction {
    /// Starts the agent the lead asked for.
    Start(Uuid),
    /// Opens the row's reason field before declining.
    Decline(Uuid),
    /// The reason field, for the request `AgentBoard::decline_draft` names.
    ReasonField,
    /// Replaces the reason, as assistive technology sets it.
    SetReason(String),
    /// Declines with the reason the field holds.
    SendDecline,
    CancelDecline,
}

/// The Worktrees section and its removal confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeAction {
    /// Opens or closes the section.
    Toggle,
    /// Asks before removing the worktree at this path.
    Remove(PathBuf),
    /// Removes it, with what the confirmation showed: the changes it names and whether the
    /// agent's terminal closes first. The daemon refuses a removal whose worktree changed
    /// since.
    ConfirmRemove {
        path: PathBuf,
        confirmed_changes: Vec<String>,
        close_agent: bool,
        delete_branch: bool,
        confirm_unmerged: bool,
    },
    /// Ticks or clears "Also delete the branch".
    DeleteBranch,
    /// Ticks or clears deleting a branch that is not merged.
    ConfirmUnmerged,
    /// Closes the removal confirmation, or Remove all clean's second step.
    Cancel,
    /// Asks before removing every clean worktree whose agent left the board.
    RemoveAllClean,
    ConfirmRemoveAllClean,
    CopyPath(PathBuf),
}

/// The worktree removal the confirmation shows, with its choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRemoval {
    pub reviewed: daedalus_proto::agent_team::ReviewedWorktree,
    pub delete_branch: bool,
    pub confirm_unmerged: bool,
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
    RefreshActivity,
    Conversation(ConversationFilter),
    /// Opens or closes the conversation's Agent picker.
    ConversationAgentPicker,
    /// The conversation box, always under the feed.
    ComposeField,
    /// Replaces what the box holds, as assistive technology sets it.
    SetCompose(String),
    /// Sends what the box holds, as the person: to the team, or to the agent a leading
    /// `@name` names.
    SendConversation,
    /// Opens or folds a run of routine events, by the run's first event sequence.
    ToggleFold(u64),
    CheckBoard,
    /// Shows one agent's work, or everyone's with `None`. A card's own filter toggles.
    FilterWork(Option<String>),
    /// Shows every Needs you item rather than the first few.
    ExpandNeedsYou,
    /// Hides a question to the person, by its event sequence, on this device.
    DismissAsk(u64),
    /// Opens or closes the agent drawer's "More actions" menu.
    AgentMenu(String),
    /// The agent drawer's message box.
    ThreadField,
    /// Replaces what the agent drawer's box holds, as assistive technology sets it.
    SetThread(String),
    /// Sends what the agent drawer's box holds, as the person, to that agent.
    SendThread,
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
    /// The Start dialog's team modes, and stopping the team.
    Team(TeamAction),
    /// A lead's request for another agent.
    AgentRequest(RequestAction),
    Worktree(WorktreeAction),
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

/// Where the caret and selection sit in the conversation box.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ComposeCursor(pub(crate) LineCursor);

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
    /// The openers of the drawers beneath the open one, innermost last.
    pub drawer_return_below: Vec<Action>,
    /// What the last check of header focus looked at; see [`header_focus_check_due`].
    ///
    /// [`header_focus_check_due`]: crate::agent_board::header_focus_check_due
    pub header_focus_check: Option<HeaderFocusCheck>,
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
    pub deferred_message: Option<super::SubmittedMessage>,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub notice: Option<(String, bool)>,
    /// When a routine confirmation such as "Board refreshed." stops taking a row.
    pub notice_expires: Option<Instant>,
    pub editor: Option<Editor>,
    pub suspended_goal: Option<Editor>,
    /// The Start dialog's team draft. While its mode is New goal, `editor` holds the goal.
    pub team_draft: Option<TeamDraft>,
    /// The shapes the daemon offers, once read.
    pub team_shapes: Option<TeamShapes>,
    /// The shape read, save or delete on its way, by ticket.
    pub team_shapes_pending: Option<Uuid>,
    /// The team stop on its way, by ticket.
    pub team_stop: Option<Uuid>,
    /// The start or retry on its way, by ticket. It outlives the dialog, so closing and
    /// reopening cannot send a second start.
    pub team_start: Option<Uuid>,
    /// A start that answered while the dialog was closed, shown when it opens again.
    pub team_result: Option<StartResult>,
    /// The answer to a lead's request on its way from its row: its ticket, then the request.
    pub request_answer: Option<(Uuid, Uuid)>,
    /// The request the Start dialog's start or retry on its way answers. With
    /// `request_answer` it keeps a request from being answered twice.
    pub team_start_request: Option<Uuid>,
    /// The request whose Decline asks for a reason, and the reason so far.
    pub decline_draft: Option<(Uuid, String)>,
    pub decline_cursor: ComposeCursor,
    pub decline_error: Option<String>,
    /// The team's worktrees as last read; none before the first read answers.
    pub worktrees: Option<Vec<WorktreeStatus>>,
    /// Why the last worktrees read failed, until one succeeds.
    pub worktrees_error: Option<String>,
    /// The Worktrees section is open. It opens by itself when a worktree has changes.
    pub worktrees_open: bool,
    /// The worktrees read on its way, by ticket.
    pub worktrees_pending: Option<Uuid>,
    /// The removal the confirmation asks about.
    pub worktree_removal: Option<WorktreeRemoval>,
    /// Remove all clean waits for its second click.
    pub confirm_remove_clean: bool,
    /// A removal, or Remove all clean, on its way, by ticket.
    pub worktree_write: Option<Uuid>,
    pub timeline: Vec<Event>,
    pub timeline_cursor: u64,
    pub timeline_gap: bool,
    pub timeline_loaded: bool,
    pub timeline_loading: bool,
    pub timeline_error: Option<String>,
    /// The conversation's Agent picker is open.
    pub agent_picker_open: bool,
    /// The agent the agent drawer shows.
    pub agent_drawer: Option<String>,
    /// The agent whose drawer has its "More actions" menu open.
    pub more_actions_open: Option<String>,
    /// The agent drawer's terminal tail: the agent, then its last rows or why the read
    /// failed.
    pub tail: Option<(String, Result<Vec<String>, String>)>,
    /// When the agent drawer reads its terminal again.
    pub tail_refresh_at: Option<Instant>,
    /// The terminal read on its way, by ticket.
    pub tail_pending: Option<Uuid>,
    /// The agent drawer's inbox read: the agent and its messages.
    pub agent_inbox: Option<(String, Vec<Event>)>,
    /// What the person is writing in the agent drawer's box, and where its caret is.
    pub thread_draft: String,
    pub thread_cursor: ComposeCursor,
    /// Why the agent drawer's box refused to send, until the draft changes.
    pub thread_error: Option<String>,
    /// Folded runs of routine events the person opened, by the run's first sequence.
    pub folded_open: HashSet<u64>,
    /// What the person is writing in the conversation box, and where its caret is.
    pub conversation_draft: String,
    pub conversation_cursor: ComposeCursor,
    /// Why the box refused to send, until the draft changes.
    pub conversation_error: Option<String>,
    pub active_request: Option<Request>,
    pub active_message: Option<super::SubmittedMessage>,
    pub write_view: Option<Option<Details>>,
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
    pub drawer_offset: f32,
    pub work_filter: Option<String>,
    /// Needs you shows every item, not only the first few.
    pub needs_you_expanded: bool,
    /// Questions to the person hidden on this device, by event sequence.
    pub dismissed_asks: Vec<u64>,
    /// A fixed now, in Unix milliseconds, for the board's ages. `None` reads the wall
    /// clock; tests set it so ages do not drift.
    pub clock: Option<u64>,
    /// A fixed UTC offset, in minutes, for the conversation's times. `None` reads the
    /// local time zone; tests set it so times do not depend on the machine.
    pub utc_offset: Option<i32>,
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttentionTarget {
    pub(super) workspace: WorkspaceId,
    pub(super) kind: Target,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    /// A lead's request for another agent.
    AgentRequest(Uuid),
}
