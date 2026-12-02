use crate::{layout::Rect, state::AppState};
use daedalus_proto::agent_bus::{
    ApprovalMode, Board, Event, EventKind, Outcome, Participant, Request, Task,
};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use std::cell::RefCell;
use std::{
    collections::HashMap,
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
pub mod plans;
pub use attention::AttentionTarget;
pub use editor::{Editor, EditorKind, Field};
pub use plans::{PlanAction, PlanView};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Tasks,
    #[serde(rename = "agents", alias = "participants")]
    Participants,
    Inbox,
    Activity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle,
    WorkspacePicker,
    ChooseWorkspace(WorkspaceId),
    GoToParticipants,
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
    Inbox(String),
    RefreshInbox(String),
    RefreshActivity,
    CheckBoard,
    TaskFilter,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub inbox_member: Option<String>,
    pub inbox_load_pending: bool,
    pub inbox_selections: HashMap<WorkspaceId, String>,
    pub inboxes: HashMap<String, Inbox>,
    pub timeline: Vec<Event>,
    pub timeline_cursor: u64,
    pub timeline_gap: bool,
    pub timeline_loaded: bool,
    pub timeline_loading: bool,
    pub timeline_error: Option<String>,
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
        self.inbox_load_pending = true;
        self.pending.is_none().then_some(request)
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
        self.list_offset = 0.;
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
    Context,
    Explanation,
    ActivityStatus { failed: bool },
    BoardFeedback { failed: bool },
    DisabledRemove(ParticipantRemovalBlocker),
    InboxMeta,
    BriefLine,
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

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub rect: Rect,
    pub clip: Option<Rect>,
    pub label: String,
    pub description: Option<String>,
    pub appearance: Appearance,
    pub action: Option<Action>,
}

impl Item {
    pub fn refresh_icon_only(&self, scale: f32) -> bool {
        matches!(
            self.action,
            Some(Action::CheckBoard | Action::Request(Request::List))
        ) && self.rect.width < 60. * scale
    }

    pub fn visible_rect(&self) -> Rect {
        self.clip.map_or(self.rect, |clip| {
            self.rect
                .intersection(clip)
                .unwrap_or(Rect::new(0., 0., 0., 0.))
        })
    }

    pub(crate) fn checkbox_bounds(&self, scale: f32) -> Rect {
        let inset = BOARD_TEXT_INSET * scale;
        let size = (14. * scale)
            .min(self.rect.height)
            .min((self.rect.width - 2. * inset).max(0.));
        Rect::new(
            self.rect.x + inset,
            self.rect.y + (self.rect.height - size) / 2.,
            size,
            size,
        )
    }

    pub fn task_recipient<'a>(&self, panel: &'a AgentBoard) -> Option<&'a str> {
        let Some(Action::TaskDetails(id)) = self.action else {
            return None;
        };
        task(panel.snapshot.as_ref()?, id).map(|task| task.to.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardLayout {
    pub bounds: Rect,
    pub inspector: Option<Rect>,
    pub inspector_scroll: Option<BoardScroll>,
    pub list_scroll: Option<BoardScroll>,
    pub editor_footer: Option<Rect>,
    pub editor_session: Option<Uuid>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardScroll {
    pub viewport: Rect,
    pub offset: f32,
    pub max_offset: f32,
    scale: f32,
    focused: Option<(Action, std::ops::Range<f32>)>,
    pub actions: Vec<Action>,
    pub scrollbar: Option<(Rect, Rect)>,
}

impl BoardScroll {
    pub fn page_step(&self) -> f32 {
        let height = self.viewport.height / self.scale;
        height - (height / 2.).min(24.)
    }

    pub fn keeps_focus(&self, action: &Action, offset: f32) -> bool {
        self.focused.as_ref().is_some_and(|(focused, extent)| {
            focused == action
                && offset >= extent.end - self.viewport.height / self.scale
                && offset <= extent.start
        })
    }
}

impl BoardLayout {
    pub fn action_at(&self, x: f32, y: f32) -> Option<&Item> {
        self.items
            .iter()
            .find(|item| item.action.is_some() && item.visible_rect().contains(x, y))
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

fn task_groups(board: &Board, filter: Option<&str>, selected: Option<Uuid>) -> [Rows; 3] {
    let matches_recipient = |task: &&Task| filter.is_none_or(|name| task.to == name);
    let stages = [
        (
            "Needs approval",
            board
                .proposals
                .iter()
                .filter(matches_recipient)
                .collect::<Vec<_>>(),
        ),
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
    if !board.participants.is_empty() {
        let current = panel.filter.as_deref().unwrap_or("All participants");
        rows.push(vec![button(
            format!("Participant filter · {current}"),
            Action::TaskFilter,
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
    if wide {
        rows.extend(columns(&[&groups[0], &groups[1], &groups[2]]));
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
        rows.push(vec![label(text, Appearance::ActivityStatus { failed })]);
    }
    rows
}

fn participant_heading(member: &Participant, orchestrator: Option<&str>) -> Vec<Cell> {
    let presence = if member.online { "Online" } else { "Offline" };
    let role = if orchestrator == Some(member.name.as_str()) {
        " · Orchestrator"
    } else {
        ""
    };
    vec![label(
        format!("{} · {presence}{role}", member.name),
        Appearance::Section,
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
    if draft.is_some() {
        rows.push(vec![button("Save approval mode", Action::SaveMode)]);
    }
    rows.extend(participant_refresh_rows(&state.agent_board));
    for pane in eligible_panes(state, board, None) {
        rows.push(vec![
            label(pane_name(state, pane), Appearance::Section),
            button("Register participant", Action::Edit(EditorKind::Join(pane))),
        ]);
    }
    if board.participants.is_empty() {
        rows.push(vec![label(
            "Start an Agent terminal to register a participant.",
            Appearance::Muted,
        )]);
    }
    for member in &board.participants {
        rows.push(participant_heading(member, board.orchestrator.as_deref()));
        let assignments = board
            .tasks
            .iter()
            .chain(&board.proposals)
            .filter(|task| task.to == member.name)
            .count();
        let mut actions = vec![
            button("Open inbox", Action::Inbox(member.name.clone())),
            button(
                format!("Tasks · {assignments}"),
                Action::ParticipantTasks(member.name.clone()),
            ),
        ];
        if member.online {
            if board.orchestrator.as_ref() != Some(&member.name) {
                actions.push(button(
                    "Set orchestrator",
                    Action::Lead(member.name.clone()),
                ));
            }
            actions.push(button("Open terminal", Action::Focus(member.pane)));
        } else {
            actions.push(button(
                "Reconnect participant",
                Action::Edit(EditorKind::Reconnect(member.name.clone())),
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

pub fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "Completed",
        Outcome::Blocked => "Blocked",
    }
}

fn event_rows(
    rows: &mut Rows,
    events: impl IntoIterator<Item = Event>,
    width: usize,
    show_results: bool,
) {
    for event in events {
        match event.kind {
            EventKind::TaskFinished {
                name,
                outcome,
                result,
                ..
            } if show_results => {
                rows.push(vec![button(
                    format!("{} · {name}", outcome_label(outcome)),
                    Action::ResultDetails(event.sequence),
                )]);
                if let Some(preview) = result.lines().next() {
                    rows.push(vec![label(preview, Appearance::Muted)]);
                }
            }
            EventKind::Message { from, to, text } => {
                append_wrapped(rows, &format!("{from} → {to} · {text}"), width)
            }
            EventKind::TaskProposed { task } => rows.push(vec![label(
                format!("Proposed · {}", task.goal),
                Appearance::Muted,
            )]),
            EventKind::TaskDispatched { task } => rows.push(vec![label(
                format!("Queued · {}", task.goal),
                Appearance::Muted,
            )]),
            EventKind::TaskRejected { to, .. } => rows.push(vec![label(
                format!("Proposal rejected · {to}"),
                Appearance::Muted,
            )]),
            EventKind::TaskClaimed { name, .. } => rows.push(vec![label(
                format!("Task claimed · {name}"),
                Appearance::Muted,
            )]),
            EventKind::TaskCancelled { by, to, .. } => rows.push(vec![label(
                format!("Task cancelled · {by} → {to}"),
                Appearance::Muted,
            )]),
            EventKind::Joined { name, .. } => rows.push(vec![label(
                format!("Participant joined · {name}"),
                Appearance::Muted,
            )]),
            EventKind::ParticipantLeft { name } => rows.push(vec![label(
                format!("Participant left · {name}"),
                Appearance::Muted,
            )]),
            EventKind::OrchestratorSelected { name } => rows.push(vec![label(
                format!("Orchestrator selected · {name}"),
                Appearance::Muted,
            )]),
            EventKind::ApprovalModeChanged { mode } => {
                rows.push(vec![label(policy_label(mode), Appearance::Muted)])
            }
            EventKind::TaskFinished {
                name,
                outcome,
                result,
                ..
            } => {
                append_wrapped(
                    rows,
                    &format!("{} · {name} · {result}", outcome_label(outcome)),
                    width,
                );
            }
        }
    }
}

pub(crate) const BOARD_TEXT_INSET: f32 = 9.;
pub(crate) const BOARD_CONTEXT_FONT_SIZE: f32 = 14.;
pub(crate) const BOARD_CONTEXT_LINE_HEIGHT: f32 = 19.6;
pub(crate) const BOARD_EXPLANATION_FONT_SIZE: f32 = 12.;
pub(crate) const BOARD_EXPLANATION_LINE_HEIGHT: f32 = 16.;
pub(crate) const INBOX_META_SIZE: f32 = 12.;
pub(crate) const INBOX_META_LINE_HEIGHT: f32 = 16.;
const BOARD_ITEM_GAP: f32 = 4.;

struct BoardLabelLayout {
    fonts: FontSystem,
    geometry: Option<(f32, f32)>,
    labels: HashMap<String, InboxLabel>,
    context: Option<WrappedLabel>,
    activity_status: Option<WrappedLabel>,
    explanations: HashMap<String, Option<WrappedLabel>>,
}

struct WrappedLabel {
    text: String,
    width: f32,
    scale: f32,
    font: f32,
    lines: usize,
}

struct InboxLabel {
    lines: Vec<String>,
    seen: bool,
}

thread_local! {
    static BOARD_LABEL_LAYOUT: RefCell<BoardLabelLayout> = RefCell::new(BoardLabelLayout {
        fonts: FontSystem::new(),
        geometry: None,
        labels: HashMap::new(),
        context: None,
        activity_status: None,
        explanations: HashMap::new(),
    });
}

fn wrapped_label_lines(text: &str, width: f32, scale: f32, appearance: Appearance) -> usize {
    use glyphon::cosmic_text::Wrap;

    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        let BoardLabelLayout {
            fonts,
            context,
            activity_status,
            explanations,
            ..
        } = layout;
        let (cached, font, line_height) = match appearance {
            Appearance::Context => (context, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT),
            Appearance::AttentionTitle => (
                explanations.entry(text.into()).or_default(),
                BOARD_CONTEXT_FONT_SIZE,
                BOARD_CONTEXT_LINE_HEIGHT,
            ),
            Appearance::ActivityStatus { .. } | Appearance::BoardFeedback { .. } => (
                activity_status,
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
            return label.lines;
        }
        let mut buffer = Buffer::new(fonts, Metrics::new(font * scale, line_height * scale));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(width.max(1.)), None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts, false);
        let lines = buffer.layout_runs().count().max(1);
        *cached = Some(WrappedLabel {
            text: text.into(),
            width,
            scale,
            font,
            lines,
        });
        lines
    })
}

fn board_label_lines(fonts: &mut FontSystem, text: &str, width: f32, scale: f32) -> Vec<String> {
    use glyphon::cosmic_text::{LineIter, Wrap};

    let mut buffer = Buffer::new(
        fonts,
        Metrics::new(INBOX_META_SIZE * scale, INBOX_META_LINE_HEIGHT * scale),
    );
    let attrs = Attrs::new().family(Family::SansSerif);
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
        }
    }

    fn append(
        &mut self,
        rows: &mut Rows,
        text: String,
        width: f32,
        scale: f32,
        appearance: Appearance,
    ) {
        let cached = match self.labels.entry(text) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let lines = board_label_lines(&mut self.fonts, entry.key(), width, scale);
                entry.insert(InboxLabel { lines, seen: false })
            }
        };
        cached.seen = true;
        rows.extend(
            cached
                .lines
                .iter()
                .map(|line| vec![label(line, appearance)]),
        );
    }

    fn retain_visible_labels(&mut self) {
        self.labels
            .retain(|_, cached| std::mem::take(&mut cached.seen));
    }
}

fn append_brief_lines(
    rows: &mut Rows,
    fields: impl IntoIterator<Item = String>,
    span: f32,
    scale: f32,
) {
    let width = (span - (BOARD_ITEM_GAP + 2. * BOARD_TEXT_INSET) * scale).max(1.);
    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        layout.prepare(width, scale);
        for field in fields {
            layout.append(rows, field, width, scale, Appearance::BriefLine);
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
    let lines = board_label_lines(&mut fonts, &text, width, 1.);
    assert!(lines.iter().any(String::is_empty));
    assert!(lines.iter().any(|line| line.starts_with("  Verify")));
    assert_eq!(lines.concat(), text.replace(['\r', '\n'], ""));
    for line in &lines {
        assert_eq!(
            board_label_lines(&mut fonts, line, width, 1.),
            std::slice::from_ref(line)
        );
    }
}

fn inbox_rows(panel: &AgentBoard, board: &Board, width: usize, span: f32, scale: f32) -> Rows {
    if board.participants.is_empty() {
        return vec![vec![label(
            "No participants are registered.",
            Appearance::Muted,
        )]];
    }
    let mut rows = Vec::new();
    if board.participants.iter().any(|member| member.online) {
        rows.push(vec![button(
            "Send a message",
            Action::Edit(EditorKind::Message),
        )]);
    }
    for member in &board.participants {
        let selected = panel.inbox_member.as_ref() == Some(&member.name);
        rows.push(vec![
            label(&member.name, Appearance::Section),
            control(
                "Open inbox",
                Action::Inbox(member.name.clone()),
                if selected {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            ),
        ]);
    }
    if let Some(name) = &panel.inbox_member {
        rows.push(vec![
            label(format!("Inbox for {name}"), Appearance::Section),
            button("Refresh inbox", Action::RefreshInbox(name.clone())),
        ]);
        if let Some(inbox) = panel.inboxes.get(name) {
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
            rows.push(vec![label(summary, Appearance::InboxMeta)]);
            let label_width = (span - (BOARD_ITEM_GAP + 2. * BOARD_TEXT_INSET) * scale).max(1.);
            BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
                layout.prepare(label_width, scale);
                let message_columns = (width * 7 / 9).max(1);
                for task in &inbox.tasks {
                    let status = if task.claimed {
                        "In progress"
                    } else {
                        "Queued"
                    };
                    layout.append(
                        &mut rows,
                        format!("{status} · {}", task.goal),
                        label_width,
                        scale,
                        Appearance::InboxMeta,
                    );
                }
                for event in inbox.events.iter().rev() {
                    if let EventKind::Message { from, to, text } = &event.kind {
                        layout.append(
                            &mut rows,
                            format!("{from} → {to}"),
                            label_width,
                            scale,
                            Appearance::InboxMeta,
                        );
                        append_wrapped_as(
                            &mut rows,
                            text,
                            message_columns,
                            Appearance::MessageBody,
                        );
                    } else {
                        event_rows(&mut rows, std::iter::once(event.clone()), width, false);
                    }
                }
                // Keep measurements for the current Inbox, including retained authors.
                layout.retain_visible_labels();
            });
        } else {
            let loading = panel.inbox_load_pending
                || matches!(&panel.active_request, Some(Request::Inbox { name: pending, .. }) if pending == name);
            if loading {
                rows.push(vec![label("Loading inbox…", Appearance::Muted)]);
            } else if panel.error.is_none() {
                rows.push(vec![label(
                    "Inbox unavailable. Use Refresh inbox to try again.",
                    Appearance::Muted,
                )]);
            }
        }
    }
    rows
}

fn activity_rows(panel: &AgentBoard, board: &Board, width: usize) -> Rows {
    let mut rows = vec![vec![button(
        "Check for new events",
        Action::RefreshActivity,
    )]];
    let mut events = panel.timeline.clone();
    events.extend(
        board
            .recent
            .iter()
            .filter(|recent| {
                !panel
                    .timeline
                    .iter()
                    .any(|event| event.sequence == recent.sequence)
            })
            .cloned(),
    );
    events.sort_by_key(|event| std::cmp::Reverse(event.sequence));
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
    } else {
        None
    };
    if let Some((text, failed)) = status {
        rows.push(vec![label(text, Appearance::ActivityStatus { failed })]);
    }
    event_rows(&mut rows, events, width, true);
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
                append_brief_lines(
                    &mut rows,
                    fields.into_iter().chain([format!("Result · {result}")]),
                    span,
                    scale,
                );
                rows.push(vec![button("Create follow-up", Action::FollowUp(sequence))]);
            }
        }
        Details::Task(id) | Details::Cancel { task: id, .. } => {
            if let Some(task) = task(board, id) {
                append_brief_lines(&mut rows, brief_fields(task), span, scale);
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
                    if panel.needs_review || panel.pending.is_some() {
                        return rows;
                    }
                    if board.proposals.iter().any(|proposal| proposal.id == id) {
                        rows.push(vec![
                            control("Approve", Action::Approve(id), Appearance::Approval),
                            button("Reject", Action::Reject(id)),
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
        append_brief_lines(&mut rows, brief.chain(result), span, scale);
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

fn attention_button_width(label: &str, card_width: f32, scale: f32) -> f32 {
    ((label.len() as f32 * 7. + 23.).min(164.) * scale).min(card_width * 0.47)
}

fn attention_title_height(title: &str, width: f32, scale: f32) -> f32 {
    let lines = wrapped_label_lines(title, width, scale, Appearance::AttentionTitle).min(2);
    (lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * scale).ceil()
}

fn setup_button_width(width: f32, scale: f32) -> f32 {
    (168. * scale).min(width / 2.)
}

fn board_body_row_height(line: &[Cell], standard: f32, scale: f32, width: f32) -> f32 {
    match line {
        [(_, Appearance::Input, _) | (_, _, Some(Action::ParticipantPicker(_, _)))] => {
            (crate::layout::FIELD_HEIGHT + 3.) * scale
        }
        [
            (title, Appearance::AttentionTitle, None),
            (reason, Appearance::AttentionReason, None),
            (label, _, _),
        ] => {
            let card = (width - BOARD_ITEM_GAP * scale).max(0.);
            let text = card
                - attention_button_width(label, card, scale)
                - (5. + 2. * BOARD_TEXT_INSET) * scale;
            let lines =
                wrapped_label_lines(reason, text, scale, Appearance::AttentionReason).min(2);
            (13. + lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT) * scale
                + attention_title_height(title, text, scale)
        }
        [
            (text, Appearance::Explanation, None),
            (_, _, Some(Action::GoToParticipants)),
        ] => {
            let available = width
                - setup_button_width(width, scale)
                - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, Appearance::Explanation);
            standard.max((lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT + 8.) * scale)
        }
        [(_, Appearance::MessageBody, None)] => standard.min(18. * scale),
        [(_, Appearance::InboxMeta, None)] => standard.min(24. * scale),
        [(_, Appearance::BriefLine, None)] => standard.min(21. * scale),
        [
            (
                text,
                appearance @ (Appearance::Explanation
                | Appearance::ActivityStatus { .. }
                | Appearance::BoardFeedback { .. }),
                None,
            ),
        ] => {
            let available = width - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, *appearance);
            (lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT + 8.) * scale
        }
        _ => standard,
    }
}

fn focused_extent<'a>(
    panel: &'a AgentBoard,
    rows: &Rows,
    offsets: &[f32],
    height: f32,
) -> Option<(&'a Action, std::ops::Range<f32>)> {
    let action = panel.focused.as_ref()?;
    let row = rows
        .iter()
        .position(|line| line.iter().any(|cell| cell.2.as_ref() == Some(action)))?;
    let show_next_row = matches!(action, Action::RefreshInbox(_))
        || panel.editor.as_ref().is_some_and(|editor| match action {
            Action::Plan(PlanAction::GoalLeadPicker(_)) => editor.plan_lead_open,
            Action::ParticipantPicker(field, _) => editor.open_participant_picker == Some(*field),
            _ => false,
        });
    let start = offsets[row];
    let end = offsets
        .get(row + 2)
        .copied()
        .filter(|end| show_next_row && end - start <= height)
        .unwrap_or(offsets[row + 1]);
    Some((action, start..end))
}

fn scroll_window(
    offsets: &[f32],
    height: f32,
    requested: f32,
    focused: Option<&std::ops::Range<f32>>,
) -> (std::ops::Range<usize>, f32) {
    let count = offsets.len() - 1;
    let maximum = (offsets[count] - height).max(0.);
    let mut offset = requested.clamp(0., maximum);
    if let Some(extent) = focused {
        offset = offset
            .clamp((extent.end - height).min(extent.start), extent.start)
            .clamp(0., maximum);
    }
    let first = offsets
        .partition_point(|edge| *edge <= offset)
        .saturating_sub(1);
    let end = offsets.partition_point(|edge| *edge < offset + height);
    (first.min(count)..end.min(count), offset)
}

fn board_scroll(
    viewport: Rect,
    scale: f32,
    content_height: f32,
    offset: f32,
    actions: Vec<Action>,
    focused: Option<(&Action, std::ops::Range<f32>)>,
) -> BoardScroll {
    let maximum = (content_height - viewport.height).max(0.);
    BoardScroll {
        viewport,
        offset: offset / scale,
        max_offset: maximum / scale,
        scale,
        focused: focused
            .map(|(action, extent)| (action.clone(), extent.start / scale..extent.end / scale)),
        actions,
        scrollbar: (maximum > 0. && viewport.height > 0.).then(|| {
            crate::layout::vertical_scrollbar(viewport, scale, content_height, offset / maximum)
        }),
    }
}

fn layout_inspector(
    panel: &AgentBoard,
    header: Vec<Cell>,
    rows: Rows,
    bounds: Rect,
    header_height: f32,
    scale: f32,
    push: &mut impl FnMut(Vec<Cell>, f32, f32, f32, f32, Option<Rect>),
) -> BoardScroll {
    push(
        header,
        bounds.y,
        header_height,
        bounds.x,
        bounds.width,
        None,
    );
    let inset = 4. * scale;
    let viewport = Rect::new(
        bounds.x,
        bounds.y + header_height + inset,
        bounds.width,
        (bounds.height - header_height - 2. * inset).max(0.),
    );
    let actions = rows
        .iter()
        .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
        .collect();
    if viewport.height <= 0. {
        return board_scroll(viewport, scale, 0., 0., actions, None);
    }
    let span = (viewport.width - 10. * scale).max(0.);
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0.);
    for line in &rows {
        let height = board_body_row_height(line, header_height, scale, span).min(viewport.height);
        offsets.push(offsets.last().unwrap() + height);
    }
    let focused = focused_extent(panel, &rows, &offsets, viewport.height);
    let (visible, offset) = scroll_window(
        &offsets,
        viewport.height,
        panel.inspector_offset * scale,
        focused.as_ref().map(|(_, extent)| extent),
    );
    for (index, line) in rows
        .into_iter()
        .enumerate()
        .skip(visible.start)
        .take(visible.len())
    {
        push(
            line,
            viewport.y + offsets[index] - offset,
            offsets[index + 1] - offsets[index],
            viewport.x,
            span,
            Some(viewport),
        );
    }
    board_scroll(
        viewport,
        scale,
        *offsets.last().unwrap(),
        offset,
        actions,
        focused,
    )
}

pub(crate) const COMPACT_NAVIGATION_WIDTH: f32 = 400.;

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

pub fn layout(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let panel = &state.agent_board;
    let wide = bounds.width >= 860. * scale;
    let compact = bounds.width <= COMPACT_NAVIGATION_WIDTH * scale;
    let wide_header = bounds.width > 630. * scale;
    let refresh_span = (if wide_header { 36. } else { 44. } + BOARD_ITEM_GAP) * scale;
    let current = panel.workspace == state.active_workspace_id;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    let current_workspace = state
        .active_workspace()
        .filter(|_| state.workspaces.len() > 1);
    let workspace_label =
        |workspace| crate::sidebar_content::workspace_display_label(workspace, &state.workspaces);
    let goal_editor = panel.editor.as_ref().filter(|editor| {
        !workspace_picker && current && panel.plans_supported && editor.kind == EditorKind::NewGoal
    });
    let split_goal = wide
        && goal_editor.is_some()
        && panel.supported
        && panel.snapshot.is_some()
        && panel.plans.view.is_none();
    let board_editor = panel
        .editor
        .as_ref()
        .filter(|_| !workspace_picker && goal_editor.is_none());

    let pad = 8. * scale;
    let w = (bounds.width - 2. * pad).clamp(0., 1120. * scale);
    let x = bounds.x + (bounds.width - w) / 2.;
    let text_columns = |span: f32| ((span / scale - 18.) / 7.).max(9.) as usize;
    let width = text_columns(w);
    let gap = 24. * scale;
    let list_span = (w - gap) * 0.53;
    let inspector_span = w - gap - list_span;
    let minimum_rows = if panel
        .editor
        .as_ref()
        .is_some_and(|editor| !editor.kind.is_plan())
    {
        4.
    } else {
        3.
    };
    let row_height = ((crate::layout::BUTTON_HEIGHT + 3.) * scale)
        .min((bounds.height - pad * 2.) / minimum_rows)
        .max(1.);
    let capacity = ((bounds.height - pad * 2.) / row_height).floor().max(1.) as usize;
    let mut items = Vec::new();
    let row_y = |row: usize| bounds.y + pad + row as f32 * row_height;
    let mut push = |line: Vec<Cell>,
                    y: f32,
                    height: f32,
                    left: f32,
                    span: f32,
                    viewport: Option<Rect>| {
        let clip_for =
            |rect: Rect| viewport.filter(|view| rect.y < view.y || rect.bottom() > view.bottom());
        let shows = |rect: Rect| {
            rect.width > 0.
                && rect.height > 0.
                && viewport.map_or(rect.bottom() <= bounds.bottom(), |view| {
                    rect.intersection(view).is_some()
                })
        };
        if let [
            (title, Appearance::AttentionTitle, None),
            (reason, Appearance::AttentionReason, None),
            (button, appearance, action),
        ] = line.as_slice()
        {
            let width = (span - BOARD_ITEM_GAP * scale).max(0.);
            let height = (height - 3. * scale).max(0.);
            let card = Rect::new(left, y, width, height);
            if !shows(card) {
                return;
            }
            let inset = (5. * scale).min(height * 0.15);
            let button_width = attention_button_width(button, width, scale);
            let button_height = (height - 2. * inset).min(30. * scale);
            let button_left = card.right() - inset - button_width;
            let text_width = (button_left - left).max(0.);
            let title_height =
                attention_title_height(title, text_width - 2. * BOARD_TEXT_INSET * scale, scale)
                    .min((height - 2. * inset - BOARD_EXPLANATION_LINE_HEIGHT * scale).max(0.));
            let reason_y = y + inset + title_height;
            items.extend(
                [
                    Item {
                        clip: None,
                        rect: card,
                        label: String::new(),
                        description: None,
                        appearance: Appearance::AttentionSurface,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(left, y + inset, text_width, title_height),
                        label: title.clone(),
                        description: None,
                        appearance: Appearance::AttentionTitle,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(
                            left,
                            reason_y,
                            text_width,
                            card.bottom() - inset - reason_y,
                        ),
                        label: reason.clone(),
                        description: None,
                        appearance: Appearance::AttentionReason,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(
                            button_left,
                            y + (height - button_height) / 2.,
                            button_width,
                            button_height,
                        ),
                        label: button.clone(),
                        description: Some(format!("{title}. {reason}")),
                        appearance: *appearance,
                        action: action.clone(),
                    },
                ]
                .into_iter()
                .filter_map(|mut item| {
                    item.clip = clip_for(item.rect);
                    shows(item.rect).then_some(item)
                }),
            );
            return;
        }
        let navigation = matches!(line.as_slice(), [(_, _, Some(Action::Tab(Tab::Tasks))), ..]);
        let span = if navigation {
            span.min(504. * scale)
        } else {
            span
        };
        let more_participants_space = navigation && compact;
        let extra = if more_participants_space { 0.3 } else { 0. };
        let trailing_width = match line.as_slice() {
            [_, (_, _, Some(Action::GoToParticipants))] => Some(setup_button_width(span, scale)),
            [_, (_, _, Some(Action::CloseDetails))] => Some(112. * scale),
            [
                (_, Appearance::Title, None),
                (
                    _,
                    _,
                    Some(
                        Action::Plan(PlanAction::Close | PlanAction::Open(_))
                        | Action::AttentionBack,
                    ),
                ),
            ] => Some(88. * scale),
            [_, (_, _, Some(Action::CancelEdit))] if goal_editor.is_some() => Some(88. * scale),
            [_, (_, _, Some(Action::RefreshInbox(_)))] => Some(132. * scale),
            [_, (_, _, Some(Action::Inbox(_)))] if panel.tab == Tab::Inbox => Some(148. * scale),
            _ => None,
        }
        .map(|width| width.min(span / 2.))
        .or_else(|| {
            matches!(
                line.as_slice(),
                [_, (_, _, Some(Action::Edit(EditorKind::Join(_))))]
            )
            .then(|| (172. * scale).min(span * 0.65))
        });
        let refresh_column = match line.as_slice() {
            [(_, _, Some(Action::CheckBoard | Action::Request(Request::List)))] => {
                refresh_span.min(span)
            }
            [(_, _, Some(Action::CheckBoard)), _, ..] => refresh_span.min(span / 2.),
            _ => 0.,
        };
        let other_columns = line.len().saturating_sub(usize::from(refresh_column > 0.));
        let cell_width = match line.as_slice() {
            [(_, _, Some(Action::Edit(EditorKind::Message)))] => span.min(156. * scale),
            _ => (span - refresh_column) / (other_columns.max(1) as f32 + extra),
        };
        let mut offset = 0.;
        for (index, (label, appearance, action)) in line.into_iter().enumerate() {
            let width = match trailing_width {
                Some(trailing) if index == 0 => span - trailing,
                Some(trailing) => trailing,
                None if index == 0 && refresh_column > 0. => refresh_column,
                None if action == Some(Action::Tab(Tab::Participants)) => cell_width * (1. + extra),
                None => cell_width,
            };
            let rect = Rect::new(
                left + offset,
                y,
                (width - BOARD_ITEM_GAP * scale).max(0.),
                if height < row_height {
                    height
                } else {
                    height - 3. * scale
                },
            );
            offset += width;
            if !label.is_empty() && shows(rect) {
                items.push(Item {
                    rect,
                    clip: clip_for(rect),
                    label,
                    description: None,
                    appearance,
                    action,
                });
            }
        }
    };
    let compact_details =
        !wide && panel.details.is_some() && board_editor.is_none() && goal_editor.is_none();
    let roomy_context = capacity >= if compact_details { 9 } else { 7 };
    let show_refresh = !workspace_picker && current && (panel.supported || panel.plans_supported);
    let title_refresh = show_refresh && wide_header;
    let context_refresh = show_refresh
        && !title_refresh
        && roomy_context
        && panel.supported
        && panel.snapshot.is_some()
        && (panel.editor.is_none() || split_goal)
        && panel.plans.view.is_none()
        && (panel.details.is_none() || wide || compact_details);
    let header_refresh = show_refresh && !context_refresh;
    let stacked_refresh = header_refresh && w < 460. * scale && capacity >= 7;
    let inline_refresh_span = if header_refresh && !stacked_refresh {
        if w < 460. * scale {
            refresh_span.min(w * 0.22)
        } else {
            refresh_span
        }
    } else {
        0.
    };
    let back_span = (144. * scale).min(w * 0.55);
    // Leave room for an editor heading, field, and footer when stacking the header.
    let stacked_picker = current_workspace.is_some() && w < 520. * scale && capacity >= 5;
    let title_space = (w - back_span - inline_refresh_span).max(0.);
    let picker_span = if current_workspace.is_some() && !stacked_picker {
        (w * 0.32).min(240. * scale).min(title_space * 0.55)
    } else {
        0.
    };
    push(
        vec![button("Back to terminals", Action::Toggle)],
        row_y(0),
        row_height,
        x + w - back_span,
        back_span,
        None,
    );
    let title_span = if title_refresh {
        (140. * scale).min(title_space - picker_span)
    } else {
        title_space - picker_span
    };
    push(
        vec![label("Agent Board", Appearance::Title)],
        row_y(0),
        row_height,
        x,
        title_span,
        None,
    );
    let (picker_row, picker_left, picker_width) = if stacked_picker {
        let start = if stacked_refresh {
            w.min(refresh_span)
        } else {
            0.
        };
        (1, x + start, w - start)
    } else {
        (
            0,
            x + w
                - back_span
                - picker_span
                - if title_refresh {
                    0.
                } else {
                    inline_refresh_span
                },
            picker_span,
        )
    };
    if let Some(workspace) = current_workspace {
        push(
            vec![button(workspace_label(workspace), Action::WorkspacePicker)],
            row_y(picker_row),
            row_height,
            picker_left,
            picker_width,
            None,
        );
    }
    if header_refresh {
        let (row, left, span) = if title_refresh {
            (0, x + title_span, inline_refresh_span)
        } else if stacked_refresh {
            (1, x, w.min(refresh_span))
        } else {
            (
                0,
                x + w - back_span - inline_refresh_span,
                inline_refresh_span,
            )
        };
        push(
            vec![button("Refresh board", Action::CheckBoard)],
            row_y(row),
            row_height,
            left,
            span,
            None,
        );
    }
    let mut rows = Vec::new();
    let mut inspector = None;
    let mut goal_submit = None;
    let mut editor_actions = None;
    let mut top = if stacked_refresh || stacked_picker {
        2
    } else {
        1
    };
    if !workspace_picker && let Some((message, failed)) = feedback(state) {
        let row = vec![label(message, Appearance::BoardFeedback { failed })];
        let height = board_body_row_height(&row, row_height, scale, w);
        let count = (height / row_height).ceil() as usize;
        if top + count + 4 <= capacity {
            push(row, row_y(top), count as f32 * row_height, x, w, None);
            top += count;
        } else {
            rows.push(row);
        }
    }
    let mut context_extra = 0.;
    let plan_page =
        if !workspace_picker && current && panel.plans_supported && goal_editor.is_none() {
            if let Some(editor) = board_editor {
                editor
                    .kind
                    .is_plan()
                    .then(|| plans::editor_rows(state, editor, width))
            } else if let Some(view) = &panel.plans.view {
                Some(plans::view_rows(panel, view, width, true))
            } else if !panel.supported {
                Some(plans::view_rows(panel, &PlanView::Overview, width, false))
            } else {
                None
            }
        } else {
            None
        };
    if workspace_picker {
        rows.extend(
            state
                .workspaces_in_sidebar_order()
                .into_iter()
                .map(|workspace| {
                    vec![control(
                        workspace_label(workspace),
                        Action::ChooseWorkspace(workspace.id),
                        if Some(workspace.id) == state.active_workspace_id {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )]
                }),
        );
    } else if let Some((header, plan_rows)) = plan_page {
        if capacity >= 4 {
            push(header, row_y(top), row_height, x, w, None);
            top += 1;
        } else {
            rows.push(header);
        }
        rows.extend(plan_rows);
    } else if let Some(snapshot) = panel
        .snapshot
        .as_ref()
        .filter(|_| current && (goal_editor.is_none() || split_goal))
    {
        let lead_name = snapshot.orchestrator.as_deref();
        let lead_online = lead_name.is_some_and(|name| online(snapshot, name));
        let lead = lead_name.map_or_else(
            || "No orchestrator selected".into(),
            |name| {
                format!(
                    "Orchestrator · {name} · {}",
                    if lead_online { "Online" } else { "Offline" }
                )
            },
        );
        let mut status = vec![
            label(lead, Appearance::Section),
            label(policy_label(snapshot.mode), Appearance::Muted),
        ];
        if context_refresh {
            status.push(button("Refresh board", Action::CheckBoard));
        }
        if lead_online {
            status.push(control(
                submit_label(snapshot.mode),
                Action::Edit(EditorKind::Dispatch),
                Appearance::Primary,
            ));
        }
        if panel.tab == Tab::Tasks && goal_editor.is_none() && plans::can_create(state) {
            status.push(control(
                "New goal",
                Action::Plan(PlanAction::NewGoal),
                Appearance::Primary,
            ));
        }
        let navigation = navigation_row(panel.tab);
        let mut guidance = (!lead_online
            && panel.tab != Tab::Participants
            && panel.editor.is_none()
            && panel.details.is_none())
        .then(|| {
            let text = if snapshot.participants.iter().any(|member| member.online) {
                "Select an online orchestrator in Participants."
            } else if eligible_panes(state, snapshot, None).next().is_some() {
                "Register an open Agent terminal in Participants."
            } else if snapshot.participants.is_empty() {
                "Open an Agent terminal, then register it in Participants."
            } else {
                "Reconnect a participant or open an Agent terminal."
            };
            vec![
                label(text, Appearance::Explanation),
                button("Go to Participants", Action::GoToParticipants),
            ]
        });
        let actions = status.split_off(2);
        let narrow_context = bounds.width <= 630. * scale;
        let actions_span: f32 = actions
            .iter()
            .map(|(_, _, action)| match action {
                Some(Action::CheckBoard) => refresh_span,
                _ => 134. * scale,
            })
            .sum();
        let stacked_actions =
            !actions.is_empty() && (narrow_context || w < 380. * scale + actions_span);
        let context_fits = roomy_context
            && (!compact_details
                || capacity.saturating_sub(top) >= 4 + usize::from(stacked_actions));
        if board_editor.is_none() && context_fits {
            let status_span = if stacked_actions { w } else { w - actions_span };
            let policy_span = if narrow_context {
                (128. * scale).min(status_span / 2.)
            } else {
                status_span / 2.
            };
            let lead_span = status_span - policy_span;
            let text_width = lead_span - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(&status[0].0, text_width, scale, Appearance::Context);
            let required = (lines as f32 * BOARD_CONTEXT_LINE_HEIGHT + 8.) * scale;
            let downstream = 3 + usize::from(stacked_actions);
            let limit = capacity.saturating_sub(top + downstream).max(1) as f32 * row_height;
            let height = required.clamp(row_height, limit);
            let policy = status.pop().unwrap();
            status[0].1 = Appearance::Context;
            push(status, row_y(top), height, x, lead_span, None);
            push(
                vec![policy],
                row_y(top),
                height,
                x + lead_span,
                policy_span,
                None,
            );
            context_extra = height - row_height;
            if stacked_actions {
                top += 1;
                push(
                    actions,
                    row_y(top) + context_extra,
                    row_height,
                    x,
                    actions_span.min(w),
                    None,
                );
            } else {
                push(
                    actions,
                    row_y(top),
                    row_height,
                    x + status_span,
                    actions_span,
                    None,
                );
            }
            top += 1;
            if let Some(line) = guidance.as_ref() {
                let span = w.min(540. * scale);
                let height = board_body_row_height(line, row_height, scale, span);
                let needed = (height / row_height).ceil() as usize;
                if capacity.saturating_sub(top) >= needed + 3 {
                    push(
                        guidance.take().unwrap(),
                        row_y(top) + context_extra,
                        height,
                        x,
                        span,
                        None,
                    );
                    top += needed;
                }
            }
            push(
                navigation,
                row_y(top) + context_extra,
                row_height,
                x,
                w,
                None,
            );
            top += 1;
        } else if board_editor.is_none() && (panel.details.is_none() || compact_details) {
            if compact_details && capacity.saturating_sub(top) >= 3 {
                push(navigation, row_y(top), row_height, x, w, None);
                top += 1;
            } else {
                rows.push(navigation);
            }
            rows.push(status);
            if !actions.is_empty() {
                rows.push(actions);
            }
        }
        if let Some(line) = guidance {
            rows.push(line);
        }
        if let Some(editor) = board_editor {
            let (mut body, actions) = editor_rows(editor, state, snapshot, width, w, scale);
            if capacity >= 4 {
                push(
                    body.remove(0),
                    row_y(top) + context_extra,
                    row_height,
                    x,
                    w,
                    None,
                );
                top += 1;
                editor_actions = Some(actions);
            } else {
                body.push(actions);
            }
            rows.extend(body);
        } else {
            if panel.details.is_none() || wide {
                rows.extend(match panel.tab {
                    Tab::Tasks => {
                        let mut tasks = attention::attention_rows(state, snapshot);
                        if panel.plans_supported {
                            let list_width = if wide && (panel.details.is_some() || split_goal) {
                                text_columns(list_span)
                            } else {
                                width
                            };
                            tasks.extend(plans::compact_rows(panel, list_width));
                        }
                        tasks.extend(task_rows(
                            panel,
                            snapshot,
                            wide && panel.details.is_none() && !split_goal,
                        ));
                        tasks
                    }
                    Tab::Participants => {
                        let columns = (w / (PARTICIPANT_ACTION_SPAN * scale)).floor().max(1.);
                        participants_rows(state, snapshot, columns as usize)
                    }
                    Tab::Inbox => {
                        let span = if wide && panel.details.is_some() {
                            list_span
                        } else {
                            w
                        };
                        inbox_rows(
                            panel,
                            snapshot,
                            text_columns(span),
                            span - 10. * scale,
                            scale,
                        )
                    }
                    Tab::Activity => activity_rows(
                        panel,
                        snapshot,
                        if wide && panel.details.is_some() {
                            text_columns(list_span)
                        } else {
                            width
                        },
                    ),
                });
            }
            if let Some(selection) = panel.details {
                let header_y = row_y(top) + context_extra;
                top += 1;
                let span = if wide { inspector_span } else { w };
                let detail_rows = details_rows(
                    panel,
                    snapshot,
                    selection,
                    if wide {
                        text_columns(inspector_span)
                    } else {
                        width
                    },
                    (span - 10. * scale).max(0.),
                    scale,
                );
                if wide {
                    inspector = Some((details_header(selection), detail_rows, header_y));
                } else {
                    rows.extend(detail_rows);
                    inspector = Some((
                        details_header(selection),
                        std::mem::take(&mut rows),
                        header_y,
                    ));
                }
            }
        }
    } else if current && panel.supported && goal_editor.is_none() {
        if capacity.saturating_sub(top) >= 3 {
            push(
                navigation_row(panel.tab),
                row_y(top),
                row_height,
                x,
                w,
                None,
            );
            top += 1;
        } else {
            rows.push(navigation_row(panel.tab));
        }
        if panel.tab == Tab::Participants {
            rows.extend(participant_refresh_rows(panel));
            if let Some(roster) = &panel.participant_roster {
                if roster.participants.is_empty() {
                    rows.push(vec![label(
                        "No participants are registered.",
                        Appearance::Muted,
                    )]);
                }
                rows.extend(
                    roster
                        .participants
                        .iter()
                        .map(|member| participant_heading(member, roster.orchestrator.as_deref())),
                );
            }
        }
    }
    if let Some(editor) = goal_editor {
        let span = if split_goal { inspector_span } else { w };
        let (header, mut draft) = plans::editor_rows(state, editor, text_columns(span));
        if !split_goal && !rows.is_empty() {
            rows.append(&mut draft);
            draft = std::mem::take(&mut rows);
        }
        if matches!(
            draft.last().map(Vec::as_slice),
            Some([(_, _, Some(Action::Submit))])
        ) {
            goal_submit = draft.pop();
        }
        let header_y = row_y(top) + context_extra;
        top += 1;
        inspector = Some((header, draft, header_y));
    }
    let row_y = |row| row_y(row) + context_extra;
    let capacity = ((bounds.height - pad * 2. - context_extra) / row_height)
        .floor()
        .max(1.) as usize;
    let body_y = row_y(top);
    let split = split_goal || (goal_editor.is_none() && inspector.is_some() && wide);
    let list_y = if split { body_y - row_height } else { body_y };
    let inspector_bounds = inspector.as_ref().map(|(_, _, y)| {
        let (left, span) = if split {
            (x + list_span + gap, inspector_span)
        } else {
            (x, w)
        };
        Rect::new(left, *y, span, (bounds.bottom() - pad - y).max(0.))
    });
    let body_span = |line: &[Cell], span: f32| {
        if matches!(line, [(_, _, Some(Action::RefreshActivity))]) {
            return span.min(176. * scale);
        }
        if matches!(line.first(), Some((_, _, Some(Action::Mode(_))))) {
            return span.min(line.len() as f32 * (136. + BOARD_ITEM_GAP) * scale);
        }
        if matches!(line, [(_, _, Some(Action::SaveMode))]) {
            return span.min((160. + BOARD_ITEM_GAP) * scale);
        }
        if matches!(line, [(_, _, Some(Action::TaskFilter | Action::Filter(_)))]) {
            return span.min(320. * scale);
        }
        if panel.tab == Tab::Participants
            && panel.editor.is_none()
            && panel.plans.view.is_none()
            && matches!(
                line.first(),
                Some((_, Appearance::DisabledRemove(_), _))
                    | Some((
                        _,
                        _,
                        Some(
                            Action::Request(Request::List | Request::Leave { .. })
                                | Action::Inbox(_)
                                | Action::ParticipantTasks(_)
                                | Action::Lead(_)
                                | Action::Focus(_)
                                | Action::Edit(EditorKind::Reconnect(_))
                        )
                    ))
            )
        {
            span.min(line.len() as f32 * PARTICIPANT_ACTION_SPAN * scale)
        } else {
            span
        }
    };
    let (list_x, body_width) = if workspace_picker {
        (picker_left, picker_width)
    } else {
        (x, if split { list_span } else { w })
    };
    let editor_footer_y = row_y(capacity - 1) - 1.5 * scale;
    let list_bottom = if editor_actions.is_some() {
        editor_footer_y
    } else {
        bounds.bottom() - pad
    };
    let list_view = Rect::new(list_x, list_y, body_width, (list_bottom - list_y).max(0.));
    let list_scroll = if rows.is_empty() || list_view.height <= 0. {
        None
    } else {
        let span = (body_width - 10. * scale).max(0.);
        let variable = board_editor.is_none() && panel.plans.view.is_none();
        let mut offsets = Vec::with_capacity(rows.len() + 1);
        offsets.push(0.);
        for line in &rows {
            let height = if variable
                || matches!(
                    line.as_slice(),
                    [(_, Appearance::BoardFeedback { .. }, None)]
                ) {
                board_body_row_height(line, row_height, scale, span)
            } else {
                row_height
            };
            offsets.push(offsets.last().unwrap() + height.min(list_view.height));
        }
        let actions = rows
            .iter()
            .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
            .collect();
        let focused = focused_extent(panel, &rows, &offsets, list_view.height);
        let (visible, offset) = scroll_window(
            &offsets,
            list_view.height,
            panel.list_offset * scale,
            focused.as_ref().map(|(_, extent)| extent),
        );
        for (index, line) in rows
            .into_iter()
            .enumerate()
            .skip(visible.start)
            .take(visible.len())
        {
            let height = offsets[index + 1] - offsets[index];
            let line_span = body_span(&line, span);
            push(
                line,
                list_y + offsets[index] - offset,
                height,
                list_x,
                line_span,
                Some(list_view),
            );
        }
        Some(board_scroll(
            list_view,
            scale,
            *offsets.last().unwrap(),
            offset,
            actions,
            focused,
        ))
    };
    let mut goal_footer = None;
    let inspector_scroll =
        inspector
            .zip(inspector_bounds)
            .map(|((header, mut rows, _), bounds)| {
                let (content, footer) = if let Some(submit) = goal_submit {
                    if bounds.height >= 2. * row_height + 8. * scale {
                        let height = bounds.height - row_height;
                        let content = Rect::new(bounds.x, bounds.y, bounds.width, height);
                        let footer =
                            Rect::new(bounds.x, content.bottom(), bounds.width, row_height);
                        (content, Some((submit, footer)))
                    } else {
                        rows.push(submit);
                        (bounds, None)
                    }
                } else {
                    (bounds, None)
                };
                let scroll =
                    layout_inspector(panel, header, rows, content, row_height, scale, &mut push);
                if let Some((submit, footer)) = footer {
                    let span = (112. * scale).min(footer.width);
                    push(
                        submit,
                        footer.y,
                        row_height,
                        footer.right() - span,
                        span,
                        None,
                    );
                    goal_footer = Some(footer);
                }
                scroll
            });
    let editor_footer = goal_footer.or_else(|| {
        editor_actions.map(|actions| {
            let back_width = 88.;
            let submit_width = 176.;
            let desired = back_width + if actions.len() > 1 { submit_width } else { 0. };
            let fit = scale.min(w / desired);
            let row = capacity - 1;
            let mut left = x + w - desired * fit;
            for cell in actions {
                let span = if cell.2 == Some(Action::Submit) {
                    submit_width
                } else {
                    back_width
                } * fit;
                push(vec![cell], row_y(row), row_height, left, span, None);
                left += span;
            }
            Rect::new(
                x,
                editor_footer_y,
                (w - 4. * scale).max(0.),
                (bounds.bottom() - pad - editor_footer_y).max(0.),
            )
        })
    });
    BoardLayout {
        bounds,
        inspector: inspector_bounds,
        inspector_scroll,
        editor_footer,
        items,
        list_scroll,
        editor_session: panel.editor.as_ref().map(|editor| editor.session),
    }
}
