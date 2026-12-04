use crate::state::AppState;
use daedalus_proto::agent_bus::{
    ApprovalMode, Board, Event, EventKind, Outcome, Participant, Request, Task,
};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use std::cell::RefCell;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

mod attention;
mod editor;
mod geometry;
pub mod plans;
pub use attention::AttentionTarget;
pub use editor::{Editor, EditorKind, Field};
pub use geometry::{BoardLayout, BoardScroll, Item, layout};
pub use plans::{PlanAction, PlanView};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Proposal,
    Queued,
    Claimed,
}

pub fn stage(board: &Board, id: Uuid) -> Option<Stage> {
    if board.proposals.iter().any(|proposal| proposal.id == id) {
        Some(Stage::Proposal)
    } else {
        board.tasks.iter().find(|task| task.id == id).map(|task| {
            if task.claimed {
                Stage::Claimed
            } else {
                Stage::Queued
            }
        })
    }
}

pub fn cancellation_blocker(
    board: &Board,
    id: Uuid,
    expected: Stage,
    redispatch: bool,
) -> Option<&'static str> {
    if stage(board, id) != Some(expected) {
        Some("The task changed. Return to review its current state.")
    } else if redispatch && task(board, id).is_some_and(|task| online(board, &task.to)) {
        Some("The participant reconnected. Review the current assignment.")
    } else if !board
        .orchestrator
        .as_ref()
        .is_some_and(|name| online(board, name))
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

#[derive(Debug, Default, Clone)]
pub struct WorkspaceScope(Arc<AtomicBool>);

impl WorkspaceScope {
    pub fn retire(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_current(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }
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
            && !self.active_request.as_ref().is_some_and(is_write)
            && !self.deferred.as_ref().is_some_and(is_write)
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
                            .and_then(|board| task(board, id))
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

pub fn is_write(request: &Request) -> bool {
    !matches!(
        request,
        Request::List | Request::Board | Request::Inbox { .. } | Request::Timeline { .. }
    )
}

pub fn online(board: &Board, name: &str) -> bool {
    board
        .participants
        .iter()
        .any(|member| member.name == name && member.online)
}

pub fn task(board: &Board, id: Uuid) -> Option<&Task> {
    board
        .proposals
        .iter()
        .chain(&board.tasks)
        .find(|task| task.id == id)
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

fn append_wrapped(rows: &mut Rows, text: &str, width: usize) {
    append_wrapped_as(rows, text, width, Appearance::Muted);
}

fn append_wrapped_as(rows: &mut Rows, text: &str, width: usize, appearance: Appearance) {
    let mut line = String::new();
    let mut columns = 0;
    for part in text.graphemes(true) {
        let part_width = part.width();
        if part.contains('\n') || columns + part_width > width && !line.is_empty() {
            rows.push(vec![label(std::mem::take(&mut line), appearance)]);
            columns = 0;
        }
        if !part.contains('\n') {
            line.push_str(part);
            columns += part_width;
        }
    }
    if !line.is_empty() {
        rows.push(vec![label(line, appearance)]);
    }
}

fn brief_fields(task: &Task) -> [String; 4] {
    let artifacts = if task.artifacts.is_empty() {
        "None".into()
    } else {
        task.artifacts.join(", ")
    };
    [
        format!("Goal · {}", task.goal),
        format!("Done when · {}", task.done_when),
        format!("Artifacts · {artifacts}"),
        format!("From {} to {}", task.from, task.to),
    ]
}

fn task_groups(board: &Board, filter: Option<&str>, selected: Option<Uuid>) -> [Rows; 2] {
    let matches_recipient = |task: &&Task| filter.is_none_or(|name| task.to == name);
    let stages: [(_, Vec<&Task>); 2] = [
        (
            "Queued",
            board
                .tasks
                .iter()
                .filter(|task| !task.claimed)
                .filter(matches_recipient)
                .collect(),
        ),
        (
            "In progress",
            board
                .tasks
                .iter()
                .filter(|task| task.claimed)
                .filter(matches_recipient)
                .collect(),
        ),
    ];
    stages.map(|(name, tasks)| {
        let mut rows = vec![vec![label(
            format!("{name} · {}", tasks.len()),
            Appearance::Section,
        )]];
        rows.extend(tasks.into_iter().map(|task| {
            vec![control(
                task.goal.lines().next().unwrap_or(&task.goal),
                Action::TaskDetails(task.id),
                Appearance::Task {
                    selected: selected == Some(task.id),
                },
            )]
        }));
        rows
    })
}

fn columns(lists: &[&Rows]) -> Rows {
    let length = lists.iter().map(|list| list.len()).max().unwrap_or(0);
    (0..length)
        .map(|index| {
            lists
                .iter()
                .flat_map(|list| {
                    list.get(index)
                        .cloned()
                        .unwrap_or_else(|| vec![label("", Appearance::Muted)])
                })
                .collect()
        })
        .collect()
}

fn task_rows(panel: &AgentBoard, board: &Board, wide: bool) -> Rows {
    let mut rows = Vec::new();
    if panel.filter.is_none()
        && board.proposals.is_empty()
        && board.tasks.is_empty()
        && !board
            .orchestrator
            .as_deref()
            .is_some_and(|name| online(board, name))
    {
        return rows;
    }
    rows.push(vec![label("Standalone tasks", Appearance::Section)]);
    if !board.proposals.is_empty() {
        rows.push(vec![button(
            format!("Needs approval · {}", board.proposals.len()),
            Action::FocusApprovals,
        )]);
    }
    if !board.participants.is_empty() {
        let current = panel.filter.as_deref().unwrap_or("All participants");
        rows.push(vec![control(
            format!("Standalone tasks for · {current}"),
            Action::TaskFilter,
            Appearance::Input,
        )]);
        if panel.task_filter_open {
            for name in std::iter::once(None)
                .chain(board.participants.iter().map(|member| Some(&member.name)))
            {
                let text = name.map(String::as_str).unwrap_or("All participants");
                let appearance = if panel.filter.as_ref() == name {
                    Appearance::Selected
                } else {
                    Appearance::Button
                };
                rows.push(vec![control(
                    text,
                    Action::Filter(name.cloned()),
                    appearance,
                )]);
            }
        }
    }
    for member in &board.participants {
        let queued = board
            .tasks
            .iter()
            .any(|task| task.to == member.name && !task.claimed);
        let occupied = board
            .tasks
            .iter()
            .any(|task| task.to == member.name && task.claimed);
        if member.online
            && queued
            && !occupied
            && panel
                .filter
                .as_ref()
                .is_none_or(|filter| *filter == member.name)
        {
            if board.managed_busy.contains(&member.name) {
                rows.push(vec![label(
                    format!("{} has a managed task to finish or recover.", member.name),
                    Appearance::Muted,
                )]);
                continue;
            }
            rows.push(vec![
                label(&member.name, Appearance::Muted),
                button(
                    "Claim next",
                    Action::Request(Request::Claim {
                        name: member.name.clone(),
                    }),
                ),
            ]);
        }
    }
    let selected = match panel.details {
        Some(Details::Task(id) | Details::Cancel { task: id, .. }) => Some(id),
        _ => None,
    };
    let groups = task_groups(board, panel.filter.as_deref(), selected);
    if groups.iter().all(|group| group.len() == 1) {
        rows.push(vec![label(
            panel.filter.as_ref().map_or_else(
                || "No standalone tasks yet.".to_string(),
                |name| format!("No standalone tasks for {name}."),
            ),
            Appearance::Muted,
        )]);
    } else if wide {
        rows.extend(columns(&[&groups[0], &groups[1]]));
    } else {
        rows.extend(groups.into_iter().flatten());
    }
    rows
}

pub(crate) fn can_bind_pane(board: &Board, pane: PaneId, returning_owner: Option<&str>) -> bool {
    board.participants.iter().all(|member| {
        member.pane != pane || !member.online && returning_owner == Some(member.name.as_str())
    })
}

pub fn eligible_panes<'a>(
    state: &'a AppState,
    board: &'a Board,
    returning_owner: Option<&'a str>,
) -> impl Iterator<Item = PaneId> + 'a {
    agent_panes(state).filter(move |pane| can_bind_pane(board, *pane, returning_owner))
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

fn participant_refresh_rows(panel: &AgentBoard) -> Rows {
    let mut rows = vec![vec![button(
        "Refresh participants",
        Action::Request(Request::List),
    )]];
    let feedback = if panel.participant_refresh_pending() {
        Some(("Refreshing participants…", false))
    } else {
        panel
            .participant_notice
            .as_ref()
            .map(|(text, failed)| (text.as_str(), *failed))
    };
    if let Some((text, failed)) = feedback {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
    }
    rows
}

fn participant_heading(
    member: &Participant,
    orchestrator: Option<&str>,
    separated: bool,
    workload: Option<&str>,
) -> Vec<Cell> {
    let presence = if member.online { "Online" } else { "Offline" };
    let role = if orchestrator == Some(member.name.as_str()) {
        "Orchestrator"
    } else {
        "Participant"
    };
    let mut heading = format!("{} · {role} · {presence}", member.name);
    if let Some(workload) = workload {
        heading.push_str(" · ");
        heading.push_str(workload);
    }
    vec![label(
        heading,
        Appearance::ParticipantHeading {
            name_len: member.name.len(),
            separated,
        },
    )]
}

fn participants_rows(state: &AppState, board: &Board, columns: usize) -> Rows {
    let draft = state.agent_board.approval_draft;
    let mut rows = vec![
        vec![label("Approval policy", Appearance::Section)],
        [ApprovalMode::RequireApproval, ApprovalMode::AutoStart]
            .into_iter()
            .map(|mode| {
                control(
                    policy_label(mode),
                    Action::Mode(mode),
                    if board.mode == mode {
                        Appearance::Selected
                    } else if draft.is_some_and(|draft| draft.mode == mode) {
                        Appearance::PendingChoice
                    } else {
                        Appearance::Button
                    },
                )
            })
            .collect(),
    ];
    if let Some(draft) = draft {
        rows.push(vec![label(
            format!("Unsaved: {}", policy_label(draft.mode)),
            Appearance::Explanation,
        )]);
        rows.push(vec![button("Save approval mode", Action::SaveMode)]);
    }
    rows.extend(participant_refresh_rows(&state.agent_board));
    let mut unregistered = eligible_panes(state, board, None).peekable();
    let has_unregistered = unregistered.peek().is_some();
    for pane in unregistered {
        rows.push(vec![
            label(pane_name(state, pane), Appearance::Section),
            button("Register participant", Action::Edit(EditorKind::Join(pane))),
        ]);
    }
    if board.participants.is_empty() {
        let notice = if has_unregistered {
            "No participants are registered."
        } else {
            "Start an Agent terminal to register a participant."
        };
        rows.push(vec![label(notice, Appearance::Muted)]);
    }
    for (index, member) in board.participants.iter().enumerate() {
        let queued = board
            .tasks
            .iter()
            .filter(|task| task.to == member.name && !task.claimed)
            .count();
        let working = board
            .tasks
            .iter()
            .filter(|task| task.to == member.name && task.claimed)
            .count();
        let proposed = board
            .proposals
            .iter()
            .filter(|task| task.to == member.name)
            .count();
        let mut workload = [
            (queued, "queued"),
            (working, "in progress"),
            (proposed, "awaiting approval"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, state)| format!("{count} {state}"))
        .collect::<Vec<_>>()
        .join(" · ");
        if workload.is_empty() {
            workload = "No assigned tasks".into();
        }
        rows.push(participant_heading(
            member,
            board.orchestrator.as_deref(),
            index > 0,
            Some(&workload),
        ));
        let primary = if member.online {
            control(
                "Open terminal",
                Action::Focus(member.pane),
                Appearance::Primary,
            )
        } else {
            control(
                "Reconnect participant",
                Action::Edit(EditorKind::Reconnect(member.name.clone())),
                Appearance::Primary,
            )
        };
        let mut actions = vec![
            primary,
            button(
                format!("Tasks · {}", queued + working),
                Action::ParticipantTasks(member.name.clone()),
            ),
            button("Open inbox", Action::Inbox(member.name.clone())),
        ];
        if member.online && board.orchestrator.as_ref() != Some(&member.name) {
            actions.push(button(
                "Set orchestrator",
                Action::Lead(member.name.clone()),
            ));
        }
        let removal_blocker = state.agent_board.participant_removal_blocker(&member.name);
        actions.push(if let Some(blocker) = removal_blocker {
            label(
                format!("Remove participant {}", member.name),
                Appearance::DisabledRemove(blocker),
            )
        } else {
            button(
                "Leave participant",
                Action::Request(Request::Leave {
                    name: member.name.clone(),
                }),
            )
        });
        while !actions.is_empty() {
            rows.push(actions.drain(..actions.len().min(columns)).collect());
        }
        if let Some(blocker) = removal_blocker {
            rows.push(vec![label(blocker.message(), Appearance::Explanation)]);
        }
    }
    rows
}

#[cfg(test)]
#[test]
fn activity_rows_use_the_shared_event_labels() {
    #[derive(serde::Deserialize)]
    struct Case {
        event: Event,
        label: String,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../scripts/tests/fixtures/agent-board-activity.json"
    ))
    .unwrap();
    let panel = AgentBoard {
        timeline: cases.iter().map(|case| case.event.clone()).collect(),
        ..AgentBoard::default()
    };
    let rows = activity_rows(&panel, &Board::default(), 900., 1.);
    for case in cases {
        assert!(
            rows.iter().flatten().any(|(label, _, action)| {
                label == &case.label
                    && if matches!(case.event.kind, EventKind::TaskFinished { .. }) {
                        *action == Some(Action::ResultDetails(case.event.sequence))
                    } else {
                        action.is_none()
                    }
            }),
            "missing Activity row: {}",
            case.label
        );
    }
    assert!(
        rows.iter()
            .flatten()
            .any(|(label, _, _)| label == "Suite failed")
    );
}

#[cfg(test)]
#[test]
fn board_activity_filters_keep_retained_results_and_resolve_captured_task_titles() {
    let events: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../scripts/tests/fixtures/agent-board-activity.json"
    ))
    .unwrap();
    let mut panel = AgentBoard {
        timeline: events
            .iter()
            .map(|case| serde_json::from_value(case["event"].clone()).unwrap())
            .collect(),
        ..AgentBoard::default()
    };
    let expired = Uuid::parse_str("abcdef12-0000-4000-8000-000000000002").unwrap();
    panel.timeline.push(Event {
        sequence: 13,
        kind: EventKind::TaskFinished {
            name: "observer".into(),
            task: expired,
            outcome: Outcome::Blocked,
            result: "Older blocked result".into(),
        },
    });
    let board = Board::default();
    let rows = activity_rows(&panel, &board, 900., 1.);
    for expected in [
        "All",
        "Results",
        "Messages",
        "Activity participant · Everyone",
    ] {
        assert!(
            rows.iter()
                .flatten()
                .any(|(label, _, action)| label == expected && action.is_some()),
            "missing Activity control: {expected}"
        );
    }
    let has =
        |rows: &Rows, expected: &str| rows.iter().flatten().any(|(label, _, _)| label == expected);
    panel.activity_type = ActivityType::Messages;
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, "reviewer → lead · Build log attached"));
    assert!(!has(&rows, "Suite failed"));

    panel.activity_type = ActivityType::Results;
    panel.activity_participant = Some("reviewer".into());
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(rows.iter().flatten().any(|(label, _, action)| {
        label == "Blocked · reviewer · Check release notes"
            && *action == Some(Action::ResultDetails(12))
    }));
    assert!(!has(&rows, "Older blocked result"));

    panel.activity_participant = Some("observer".into());
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, &format!("Blocked · observer · Task {expired}")));
    assert!(!has(&rows, "Suite failed"));
    assert!(result_event(&panel, 13).is_some());
    assert!(retained_brief(&panel, expired).is_none());
}

pub fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "Completed",
        Outcome::Blocked => "Blocked",
    }
}

fn activity_label(event: &EventKind) -> String {
    match event {
        EventKind::Message { from, to, text } => format!("{from} → {to} · {text}"),
        EventKind::TaskProposed { task } => format!("Task proposed · {} → {}", task.goal, task.to),
        EventKind::TaskDispatched { task } => format!("Task queued · {} → {}", task.goal, task.to),
        EventKind::TaskRejected { to, .. } => format!("Proposal rejected · {to}"),
        EventKind::TaskClaimed { name, task } => {
            format!("Task claimed · {name} · {}", &task.to_string()[..8])
        }
        EventKind::TaskCancelled { by, to, .. } => format!("Task cancelled · {by} → {to}"),
        EventKind::Joined { name, .. } => format!("Participant joined · {name}"),
        EventKind::ParticipantLeft { name } => format!("Participant left · {name}"),
        EventKind::OrchestratorSelected { name } => format!("Orchestrator selected · {name}"),
        EventKind::ApprovalModeChanged { mode } => {
            format!("Approval policy · {}", policy_label(*mode))
        }
        EventKind::TaskFinished {
            name,
            outcome,
            result,
            ..
        } => {
            format!("{} · {name} · {result}", outcome_label(*outcome))
        }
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

struct BoardLabelLayout {
    fonts: FontSystem,
    geometry: Option<(f32, f32)>,
    labels: HashMap<String, BoardLabelLines>,
    messages: HashMap<String, BoardLabelLines>,
    results: HashMap<String, BoardLabelLines>,
    context: Option<WrappedLabel>,
    context_policy: Option<WrappedLabel>,
    section_status: Option<WrappedLabel>,
    explanations: HashMap<String, Option<WrappedLabel>>,
}

struct WrappedLabel {
    text: String,
    width: f32,
    scale: f32,
    font: f32,
    lines: usize,
    line_width: f32,
}

struct BoardLabelLines {
    lines: Vec<String>,
    seen: bool,
}

thread_local! {
    static BOARD_LABEL_LAYOUT: RefCell<BoardLabelLayout> = RefCell::new(BoardLabelLayout {
        fonts: FontSystem::new(),
        geometry: None,
        labels: HashMap::new(),
        messages: HashMap::new(),
        results: HashMap::new(),
        context: None,
        context_policy: None,
        section_status: None,
        explanations: HashMap::new(),
    });
}

fn wrapped_label_lines(text: &str, width: f32, scale: f32, appearance: Appearance) -> usize {
    measure_board_label(text, width, scale, appearance).0
}

fn measure_board_label(text: &str, width: f32, scale: f32, appearance: Appearance) -> (usize, f32) {
    use glyphon::cosmic_text::Wrap;

    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        let BoardLabelLayout {
            fonts,
            context,
            context_policy,
            section_status,
            explanations,
            ..
        } = layout;
        let (cached, font, line_height) = match appearance {
            Appearance::Context => (context, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT),
            Appearance::ContextPolicy => (
                context_policy,
                BOARD_CONTEXT_POLICY_FONT_SIZE,
                BOARD_CONTEXT_POLICY_LINE_HEIGHT,
            ),
            Appearance::AttentionTitle | Appearance::ParticipantHeading { .. } => (
                explanations.entry(text.into()).or_default(),
                BOARD_CONTEXT_FONT_SIZE,
                BOARD_CONTEXT_LINE_HEIGHT,
            ),
            Appearance::SectionStatus { .. } | Appearance::BoardFeedback { .. } => (
                section_status,
                BOARD_EXPLANATION_FONT_SIZE,
                BOARD_EXPLANATION_LINE_HEIGHT,
            ),
            _ => (
                explanations.entry(text.into()).or_default(),
                BOARD_EXPLANATION_FONT_SIZE,
                BOARD_EXPLANATION_LINE_HEIGHT,
            ),
        };
        if let Some(label) = cached
            && label.text == text
            && label.width == width
            && label.scale == scale
            && label.font == font
        {
            return (label.lines, label.line_width);
        }
        let mut buffer = Buffer::new(fonts, Metrics::new(font * scale, line_height * scale));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(width.is_finite().then_some(width.max(1.)), None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts, false);
        let (lines, line_width) = buffer
            .layout_runs()
            .fold((0, 0_f32), |(lines, width), run| {
                (lines + 1, width.max(run.line_w))
            });
        let lines = lines.max(1);
        *cached = Some(WrappedLabel {
            text: text.into(),
            width,
            scale,
            font,
            lines,
            line_width,
        });
        (lines, line_width)
    })
}

fn board_label_lines(
    fonts: &mut FontSystem,
    text: &str,
    width: f32,
    scale: f32,
    appearance: Appearance,
) -> Vec<String> {
    use glyphon::cosmic_text::{LineIter, Wrap};

    let (size, line, family) = match appearance {
        Appearance::MessageBody => (
            INBOX_MESSAGE_SIZE,
            INBOX_MESSAGE_LINE_HEIGHT,
            Family::Monospace,
        ),
        Appearance::ResultBody => (
            BOARD_RESULT_SIZE,
            BOARD_RESULT_LINE_HEIGHT,
            Family::SansSerif,
        ),
        _ => (BOARD_META_SIZE, BOARD_META_LINE_HEIGHT, Family::SansSerif),
    };
    let mut buffer = Buffer::new(fonts, Metrics::new(size * scale, line * scale));
    let attrs = Attrs::new().family(family);
    buffer.set_wrap(Wrap::None);
    let mut fits = |candidate: &str| {
        buffer.set_text(candidate, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        buffer.layout_runs().all(|run| run.line_w <= width)
    };

    let mut lines = Vec::new();
    for (range, _) in LineIter::new(text) {
        let authored = &text[range];
        if authored.is_empty() {
            lines.push(String::new());
            continue;
        }
        let ends: Vec<_> = authored
            .grapheme_indices(true)
            .skip(1)
            .map(|(index, _)| index)
            .chain(std::iter::once(authored.len()))
            .collect();
        let mut start = 0;
        let mut remaining = ends.as_slice();
        while !remaining.is_empty() {
            // Search near the visible line before probing longer prefixes.
            let mut probe = 32.min(remaining.len());
            let mut known_fit = 0;
            while fits(&authored[start..remaining[probe - 1]]) {
                known_fit = probe;
                if probe == remaining.len() {
                    break;
                }
                probe = (probe * 2).min(remaining.len());
            }
            let fitting = known_fit
                + remaining[known_fit..probe].partition_point(|end| fits(&authored[start..*end]));
            let last = remaining[fitting.saturating_sub(1)];
            let word_end = (last < authored.len())
                .then(|| {
                    authored[start..last]
                        .grapheme_indices(true)
                        .rev()
                        .find(|(_, grapheme)| grapheme.chars().all(char::is_whitespace))
                        .map(|(index, grapheme)| start + index + grapheme.len())
                        .filter(|&end| {
                            !authored[start..end].trim().is_empty() && fits(&authored[start..end])
                        })
                })
                .flatten();
            let end = word_end.unwrap_or(last);
            lines.push(authored[start..end].to_owned());
            remaining = &remaining[remaining.partition_point(|offset| *offset <= end)..];
            start = end;
        }
    }
    if text.is_empty() || text.ends_with(['\r', '\n']) {
        lines.push(String::new());
    }
    lines
}

impl BoardLabelLayout {
    fn prepare(&mut self, width: f32, scale: f32) {
        let geometry = Some((width, scale));
        if self.geometry != geometry {
            self.geometry = geometry;
            self.labels.clear();
            self.messages.clear();
            self.results.clear();
        }
    }

    fn append(
        &mut self,
        rows: &mut Rows,
        text: &str,
        width: f32,
        scale: f32,
        appearance: Appearance,
    ) {
        let labels = match appearance {
            Appearance::MessageBody => &mut self.messages,
            Appearance::ResultBody => &mut self.results,
            _ => &mut self.labels,
        };
        let cached = if let Some(cached) = labels.get_mut(text) {
            cached
        } else {
            let lines = board_label_lines(&mut self.fonts, text, width, scale, appearance);
            labels
                .entry(text.into())
                .or_insert(BoardLabelLines { lines, seen: false })
        };
        cached.seen = true;
        rows.extend(
            cached
                .lines
                .iter()
                .map(|line| vec![label(line, appearance)]),
        );
    }

    fn append_activity_event(
        &mut self,
        rows: &mut Rows,
        event: &Event,
        briefs: &HashMap<Uuid, &Task>,
        width: f32,
        scale: f32,
        details: Option<Details>,
    ) {
        if let EventKind::TaskFinished {
            name,
            outcome,
            result,
            task,
        } = &event.kind
        {
            let appearance = if details == Some(Details::Result(event.sequence)) {
                Appearance::Selected
            } else {
                Appearance::Button
            };
            rows.push(vec![control(
                format!(
                    "{} · {name} · {}",
                    outcome_label(*outcome),
                    activity_task_label(*task, briefs.get(task))
                ),
                Action::ResultDetails(event.sequence),
                appearance,
            )]);
            if let Some(preview) = result.lines().next() {
                rows.push(vec![label(preview, Appearance::Muted)]);
            }
        } else {
            let text = match &event.kind {
                EventKind::TaskClaimed { name, task } => {
                    format!(
                        "Task claimed · {name} · {}",
                        activity_task_label(*task, briefs.get(task))
                    )
                }
                event => activity_label(event),
            };
            self.append(rows, &text, width, scale, Appearance::BoardMeta);
        }
    }

    fn retain_visible_labels(&mut self) {
        for labels in [&mut self.labels, &mut self.messages] {
            labels.retain(|_, cached| std::mem::take(&mut cached.seen));
        }
    }
}

fn board_label_width(span: f32, scale: f32) -> f32 {
    (span - (BOARD_ITEM_GAP + 2. * BOARD_TEXT_INSET) * scale).max(1.)
}

fn append_brief_lines(
    rows: &mut Rows,
    fields: impl IntoIterator<Item = String>,
    result: Option<&str>,
    span: f32,
    scale: f32,
) {
    let width = board_label_width(span, scale);
    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        layout.prepare(width, scale);
        for field in fields {
            layout.append(rows, &field, width, scale, Appearance::BriefLine);
        }
        if let Some(result) = result {
            layout.append(rows, result, width, scale, Appearance::ResultBody);
        }
        layout.retain_visible_labels();
    });
}

#[cfg(test)]
#[test]
fn inbox_label_wrap_keeps_all_source_characters() {
    let mut fonts = FontSystem::new();
    let width = 112.;
    let text = format!(
        "Queued · Review the build\r\n\n  Verify\tthe logs\r{} שלום 🌏",
        "W".repeat(96)
    );
    let lines = board_label_lines(&mut fonts, &text, width, 1., Appearance::BoardMeta);
    assert!(lines.iter().any(String::is_empty));
    assert!(lines.iter().any(|line| line.starts_with("  Verify")));
    assert_eq!(lines.concat(), text.replace(['\r', '\n'], ""));
    for line in &lines {
        assert_eq!(
            board_label_lines(&mut fonts, line, width, 1., Appearance::BoardMeta),
            std::slice::from_ref(line)
        );
    }
}

fn inbox_openers(panel: &AgentBoard, board: &Board, compact: bool) -> Rows {
    board
        .participants
        .iter()
        .map(|member| {
            let selected = panel.inbox_member.as_ref() == Some(&member.name);
            let appearance = if selected {
                Appearance::Selected
            } else {
                Appearance::Button
            };
            let offline = if member.online { "" } else { " · Offline" };
            if compact {
                vec![control(
                    format!("{}{offline}", member.name),
                    Action::Inbox(member.name.clone()),
                    appearance,
                )]
            } else {
                vec![
                    label(format!("{}{offline}", member.name), Appearance::Section),
                    control("Open inbox", Action::Inbox(member.name.clone()), appearance),
                ]
            }
        })
        .collect()
}

fn inbox_header(panel: &AgentBoard) -> Vec<Cell> {
    panel.inbox_member.as_ref().map_or_else(Vec::new, |name| {
        vec![
            label(format!("Inbox for {name}"), Appearance::Section),
            button("Refresh inbox", Action::RefreshInbox(name.clone())),
        ]
    })
}

fn inbox_compose(board: &Board) -> Option<Cell> {
    board
        .participants
        .iter()
        .any(|member| member.online)
        .then(|| button("Send a message", Action::Edit(EditorKind::Message)))
}

fn inbox_rows(panel: &AgentBoard, board: &Board, span: f32, scale: f32) -> Rows {
    if board.participants.is_empty() {
        return vec![vec![label(
            "No participants are registered.",
            Appearance::Muted,
        )]];
    }
    let mut rows = Vec::new();
    if let Some(name) = &panel.inbox_member {
        let inbox = panel.inboxes.get(name);
        let loading = panel.inbox_load_pending || panel.reading_inbox(name);
        if loading {
            rows.push(vec![label(
                "Loading inbox…",
                Appearance::SectionStatus { failed: false },
            )]);
        } else if let Some(error) = inbox.and_then(|inbox| inbox.error.as_deref()) {
            rows.push(vec![label(
                error,
                Appearance::SectionStatus { failed: true },
            )]);
        }
        if let Some(inbox) = inbox {
            let count = inbox.events.len();
            let summary = if inbox.gap {
                "Older inbox entries are unavailable.".into()
            } else if count == 0 && inbox.tasks.is_empty() {
                "No messages or tasks in this inbox.".into()
            } else if count == 1 {
                "1 message".into()
            } else {
                format!("{count} messages")
            };
            if !loading && inbox.error.is_none() {
                rows.push(vec![label(
                    summary,
                    Appearance::SectionStatus { failed: false },
                )]);
            }
            let label_width = board_label_width(span, scale);
            BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
                layout.prepare(label_width, scale);
                for task in &inbox.tasks {
                    let status = if task.claimed {
                        "In progress"
                    } else {
                        "Queued"
                    };
                    layout.append(
                        &mut rows,
                        &format!("{status} · {}", task.goal),
                        label_width,
                        scale,
                        Appearance::BoardMeta,
                    );
                }
                for event in inbox.events.iter().rev() {
                    if let EventKind::Message { from, to, text } = &event.kind {
                        layout.append(
                            &mut rows,
                            &format!("{from} → {to}"),
                            label_width,
                            scale,
                            Appearance::BoardMeta,
                        );
                        layout.append(&mut rows, text, label_width, scale, Appearance::MessageBody);
                    } else {
                        layout.append(
                            &mut rows,
                            &activity_label(&event.kind),
                            label_width,
                            scale,
                            Appearance::BoardMeta,
                        );
                    }
                }
                // Keep measurements for the current Inbox, including retained authors.
                layout.retain_visible_labels();
            });
        } else if !loading {
            rows.push(vec![label(
                "Inbox unavailable. Use Refresh inbox to try again.",
                Appearance::SectionStatus { failed: true },
            )]);
        }
    }
    rows
}

#[cfg(test)]
#[test]
fn inbox_messages_wrap_at_word_boundaries_and_keep_authored_lines() {
    let board = Board {
        participants: vec![Participant {
            name: "worker".into(),
            pane: PaneId::new(),
            online: true,
        }],
        ..Board::default()
    };
    let mut panel = AgentBoard {
        inbox_member: Some("worker".into()),
        ..AgentBoard::default()
    };
    panel.inboxes.insert(
        "worker".into(),
        Inbox {
            events: vec![Event {
                sequence: 1,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: "worker".into(),
                    text: "Verify this longer message.\r\n\nLast line\n".into(),
                },
            }],
            ..Inbox::default()
        },
    );
    let rows = inbox_rows(&panel, &board, 150., 1.);
    let body: Vec<_> = rows
        .iter()
        .flatten()
        .filter_map(|(text, appearance, _)| {
            (*appearance == Appearance::MessageBody).then_some(text.as_str())
        })
        .collect();
    assert!(body.len() >= 5, "expected wrapped text and authored lines");
    let (wrapped, end) = body.split_at(body.len() - 3);
    assert_eq!(end, ["", "Last line", ""]);
    assert_eq!(wrapped.concat(), "Verify this longer message.");
    assert!(
        wrapped[..wrapped.len() - 1]
            .iter()
            .all(|line| line.ends_with(' '))
    );
}

fn event_participants(event: &EventKind) -> [Option<&str>; 2] {
    match event {
        EventKind::TaskProposed { task } | EventKind::TaskDispatched { task } => {
            [Some(&task.from), Some(&task.to)]
        }
        EventKind::TaskCancelled { by, to, .. } => [Some(by), Some(to)],
        EventKind::Message { from, to, .. } => [Some(from), Some(to)],
        EventKind::TaskRejected { to, .. } => [Some(to), None],
        EventKind::Joined { name, .. }
        | EventKind::ParticipantLeft { name }
        | EventKind::OrchestratorSelected { name }
        | EventKind::TaskClaimed { name, .. }
        | EventKind::TaskFinished { name, .. } => [Some(name), None],
        EventKind::ApprovalModeChanged { .. } => [None, None],
    }
}

fn activity_task_label(task: Uuid, brief: Option<&&Task>) -> String {
    brief
        .filter(|brief| !brief.goal.is_empty())
        .map_or_else(|| format!("Task {task}"), |brief| brief.goal.clone())
}

fn activity_participants<'a>(
    board: &'a Board,
    events: impl Iterator<Item = &'a Event>,
) -> BTreeSet<&'a str> {
    board
        .participants
        .iter()
        .map(|member| member.name.as_str())
        .chain(events.flat_map(|event| event_participants(&event.kind).into_iter().flatten()))
        .collect()
}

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

fn activity_rows(panel: &AgentBoard, board: &Board, span: f32, scale: f32) -> Rows {
    let mut rows = vec![vec![button(
        ACTIVITY_REFRESH_LABEL,
        Action::RefreshActivity,
    )]];
    rows.push(
        [
            ActivityType::All,
            ActivityType::Results,
            ActivityType::Messages,
        ]
        .into_iter()
        .map(|kind| {
            control(
                kind.label(),
                Action::ActivityType(kind),
                if kind == panel.activity_type {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            )
        })
        .collect(),
    );
    let events: BTreeMap<_, _> = panel
        .timeline
        .iter()
        .chain(&board.recent)
        .map(|event| (event.sequence, event))
        .collect();
    let briefs: HashMap<_, _> = events
        .values()
        .filter_map(|event| match &event.kind {
            EventKind::TaskProposed { task } | EventKind::TaskDispatched { task } => {
                Some((task.id, task))
            }
            _ => None,
        })
        .collect();
    let participants = activity_participants(board, events.values().copied());
    let selected = panel
        .activity_participant
        .as_deref()
        .filter(|name| participants.contains(name));
    rows.push(vec![control(
        format!("Activity participant · {}", selected.unwrap_or("Everyone")),
        Action::ActivityParticipantPicker,
        Appearance::Input,
    )]);
    if panel.activity_participant_open {
        rows.extend(
            std::iter::once(None)
                .chain(participants.into_iter().map(Some))
                .map(|name| {
                    vec![control(
                        name.unwrap_or("Everyone"),
                        Action::ActivityParticipant(name.map(str::to_owned)),
                        if name == selected {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )]
                }),
        );
    }
    let visible: Vec<_> = events
        .values()
        .rev()
        .copied()
        .filter(|event| {
            panel.activity_type.accepts(&event.kind)
                && selected.is_none_or(|name| event_participants(&event.kind).contains(&Some(name)))
        })
        .collect();
    let loading = panel.timeline_loading
        || panel.activity_refresh_pending
        || matches!(panel.deferred, Some(Request::Timeline { .. }));
    let status = if loading {
        Some(("Loading activity…", false))
    } else if let Some(error) = &panel.timeline_error {
        Some((error.as_str(), true))
    } else if panel.timeline_gap {
        Some((
            "Earlier events have expired. Showing retained activity.",
            false,
        ))
    } else if panel.timeline_loaded && events.is_empty() {
        Some(("The Agent Board has no recorded activity.", false))
    } else if visible.is_empty() && !events.is_empty() {
        Some(("No events match these filters.", false))
    } else {
        None
    };
    if let Some((text, failed)) = status {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
    }
    let width = board_label_width(span, scale);
    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        layout.prepare(width, scale);
        for event in visible {
            layout.append_activity_event(&mut rows, event, &briefs, width, scale, panel.details);
        }
        layout.retain_visible_labels();
    });
    rows
}

fn details_header(details: Details) -> Vec<Cell> {
    let title = match details {
        Details::Result(_) => "Result details",
        Details::Task(_) => "Task details",
        Details::Cancel {
            redispatch: true, ..
        } => "Cancel and redispatch",
        Details::Cancel {
            redispatch: false, ..
        } => "Cancel task",
    };
    vec![
        label(title, Appearance::Section),
        button("Back", Action::CloseDetails),
    ]
}

fn details_rows(
    state: &AppState,
    panel: &AgentBoard,
    board: &Board,
    details: Details,
    width: usize,
    span: f32,
    scale: f32,
) -> Rows {
    let mut rows = Vec::new();
    match details {
        Details::Result(sequence) => {
            if let Some(EventKind::TaskFinished {
                name,
                task,
                outcome,
                result,
            }) = result_event(panel, sequence)
            {
                rows.push(vec![label(
                    format!("{} · {name}", outcome_label(*outcome)),
                    Appearance::Section,
                )]);
                let fields = retained_brief(panel, *task).map_or_else(
                    || vec![format!("Task {task}")],
                    |task| brief_fields(task).into(),
                );
                append_brief_lines(&mut rows, fields, Some(result), span, scale);
                rows.push(vec![button("Create follow-up", Action::FollowUp(sequence))]);
            } else {
                rows.push(vec![label(
                    "This result is no longer available.",
                    Appearance::BriefLine,
                )]);
            }
        }
        Details::Task(id) | Details::Cancel { task: id, .. } => {
            if let Some(task) = task(board, id) {
                append_brief_lines(&mut rows, brief_fields(task), None, span, scale);
                if let Details::Cancel {
                    redispatch,
                    stage: expected,
                    ..
                } = details
                {
                    if let Some(message) = cancellation_blocker(board, id, expected, redispatch) {
                        append_wrapped_as(&mut rows, message, width, Appearance::Muted);
                        return rows;
                    }
                    append_wrapped(
                        &mut rows,
                        "Cancellation releases the assignment. The terminal process can continue.",
                        width,
                    );
                    if redispatch {
                        append_wrapped(
                            &mut rows,
                            "After cancellation, choose a recipient and submit a separate task.",
                            width,
                        );
                    }
                    if !panel.needs_review && panel.pending.is_none() {
                        rows.push(vec![control(
                            "Confirm cancellation",
                            Action::CancelTask {
                                task: id,
                                redispatch,
                            },
                            Appearance::Primary,
                        )]);
                    }
                } else {
                    if !online(board, &task.to) {
                        append_wrapped_as(
                            &mut rows,
                            "The recipient is offline. Reconnect them in Participants to keep the assignment.",
                            width,
                            Appearance::Muted,
                        );
                    }
                    if let Some(recipient) = board
                        .participants
                        .iter()
                        .find(|member| member.online && member.name == task.to)
                        && state
                            .active_workspace()
                            .is_some_and(|workspace| workspace.panes.contains(&recipient.pane))
                        && state
                            .panes
                            .get(&recipient.pane)
                            .is_some_and(|pane| pane.summary.role == PaneRole::Agent)
                    {
                        rows.push(vec![button("Open terminal", Action::Focus(recipient.pane))]);
                    }
                    if panel.needs_review || panel.pending.is_some() {
                        return rows;
                    }
                    if board.proposals.iter().any(|proposal| proposal.id == id) {
                        rows.push(vec![
                            control("Approve task", Action::Approve(id), Appearance::Approval),
                            button("Reject task", Action::Reject(id)),
                        ]);
                    } else if task.claimed && online(board, &task.to) {
                        rows.push(vec![control(
                            "Report result",
                            Action::Edit(EditorKind::Finish {
                                name: task.to.clone(),
                                task: id,
                            }),
                            Appearance::Primary,
                        )]);
                    }
                    if board
                        .orchestrator
                        .as_ref()
                        .is_some_and(|name| online(board, name))
                    {
                        rows.push(vec![button(
                            "Cancel task",
                            Action::ConfirmCancel {
                                task: id,
                                redispatch: false,
                            },
                        )]);
                        if !online(board, &task.to) {
                            rows.push(vec![button(
                                "Cancel and redispatch",
                                Action::ConfirmCancel {
                                    task: id,
                                    redispatch: true,
                                },
                            )]);
                        }
                    }
                }
            } else {
                rows.push(vec![label(
                    "This task is no longer open.",
                    Appearance::Muted,
                )]);
            }
        }
    }
    rows
}

fn append_participant_choices(rows: &mut Rows, editor: &Editor, board: &Board, field: Field) {
    for member in editor.kind.participants(field, board) {
        rows.push(vec![control(
            member.name.clone(),
            Action::SelectParticipant(field, editor.session, member.name.clone()),
            if editor.value(field) == member.name {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        )]);
    }
}

fn editor_rows(
    editor: &Editor,
    state: &AppState,
    board: &Board,
    width: usize,
    span: f32,
    scale: f32,
) -> (Rows, Vec<Cell>) {
    let title = match editor.kind {
        EditorKind::Dispatch => submit_label(board.mode),
        EditorKind::Join(_) if editor.goal_parent.is_some() => "Add existing terminal",
        _ => editor.kind.title(),
    };
    let mut rows = vec![vec![label(title, Appearance::EditorTitle)]];
    let cancel_label = if editor.goal_parent.is_some()
        || matches!(
            editor.kind,
            EditorKind::Dispatch
                | EditorKind::Finish { .. }
                | EditorKind::Message
                | EditorKind::Reconnect(_)
                | EditorKind::Rebind { .. }
        ) {
        "Back"
    } else {
        "Cancel"
    };
    let feedback = state.agent_board.editor_feedback();
    if let Some((message, false)) = feedback {
        rows.push(vec![label(message, Appearance::EditorFeedback)]);
        return (rows, vec![button(cancel_label, Action::CancelEdit)]);
    }
    if editor.brief.is_some() || editor.context.is_some() {
        let brief = editor.brief.as_ref().into_iter().flat_map(brief_fields);
        let result = editor
            .context
            .iter()
            .map(|result| format!("Prior result · {result}"));
        append_brief_lines(&mut rows, brief.chain(result), None, span, scale);
    }
    if editor.kind == EditorKind::Dispatch && board.mode == ApprovalMode::AutoStart {
        append_wrapped(
            &mut rows,
            "Dispatch adds work to the queue. The recipient still claims it.",
            width,
        );
    }
    if let EditorKind::Reconnect(name) = &editor.kind {
        for pane in eligible_panes(state, board, Some(name)) {
            rows.push(vec![button(
                pane_name(state, pane),
                Action::Edit(editor.kind.rebind(pane)),
            )]);
        }
        if rows.len() == 1 {
            rows.push(vec![label(
                "Start an unregistered Agent terminal to reconnect.",
                Appearance::Muted,
            )]);
        }
    }
    if let EditorKind::Rebind { name, pane } = &editor.kind {
        append_wrapped(
            &mut rows,
            &format!("Reconnect {name} using {}", pane_name(state, *pane)),
            width,
        );
    }
    if editor.kind == EditorKind::Dispatch {
        append_wrapped(
            &mut rows,
            &format!("From · {}", editor.value(Field::From)),
            width,
        );
    }
    for &field in editor.fields() {
        let picker = editor.kind.has_participant_picker(field);
        if picker {
            let name = editor.value(field);
            let dispatch = editor.kind == EditorKind::Dispatch;
            let selection = if name.is_empty() {
                match (field, dispatch) {
                    (Field::From, _) => "Choose a sender",
                    (_, true) => "Choose an online recipient",
                    _ => "Choose a recipient",
                }
                .into()
            } else if editor
                .kind
                .participants(field, board)
                .any(|member| member.name == name)
            {
                name.to_owned()
            } else {
                format!("{name} · unavailable")
            };
            rows.push(vec![button(
                format!("{} · {selection}", field.picker_label()),
                Action::ParticipantPicker(field, editor.session),
            )]);
            if editor.open_participant_picker != Some(field) {
                continue;
            }
            if dispatch {
                append_participant_choices(&mut rows, editor, board, field);
            }
        }
        let value = editor.value(field);
        let text = if value.is_empty() {
            field.label().into()
        } else {
            format!("{} · {value}", field.label())
        };
        rows.push(vec![control(
            text,
            Action::Field(field, editor.session),
            Appearance::Input,
        )]);
        if picker && editor.kind == EditorKind::Message {
            append_participant_choices(&mut rows, editor, board, field);
        }
    }
    if matches!(editor.kind, EditorKind::Finish { .. }) {
        rows.push(
            [Outcome::Completed, Outcome::Blocked]
                .into_iter()
                .map(|outcome| {
                    control(
                        outcome_label(outcome),
                        Action::SetOutcome(outcome),
                        if editor.outcome == outcome {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )
                })
                .collect(),
        );
    }
    let mut actions = vec![button(cancel_label, Action::CancelEdit)];
    if !matches!(editor.kind, EditorKind::Reconnect(_))
        && !state.agent_board.needs_review
        && state.agent_board.pending.is_none()
    {
        let label = match editor.kind {
            EditorKind::Dispatch => submit_label(board.mode),
            EditorKind::Finish { .. } => "Save task outcome",
            EditorKind::Message => "Send message",
            EditorKind::Join(_) | EditorKind::Rebind { .. } => editor.kind.title(),
            _ => "Submit",
        };
        actions.push(control(label, Action::Submit, Appearance::Primary));
    }
    if let Some((message, true)) = feedback {
        append_wrapped_as(&mut rows, message, width, Appearance::EditorFeedback);
    }
    (rows, actions)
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
