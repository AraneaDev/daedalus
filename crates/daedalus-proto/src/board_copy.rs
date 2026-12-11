//! Display text for the Agent Board, shared by the native app and the browser.
//!
//! Every function is pure: times come in as arguments and nothing here reads a
//! clock. The browser keeps a mirror in `workbench-agent-board-copy.js`; both
//! are checked against `scripts/tests/fixtures/agent-board-copy.json`.

use crate::AgentState;
use crate::agent_bus::{
    ApprovalMode, Board, EventKind, Outcome, PERSON, Participant, TEAM, Task, TaskStage,
};
use crate::agent_plan::{Plan, TaskSpec, TaskStatus};

/// How a card or row is coloured. Clients map each tone to their palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Working,
    Waiting,
    Bad,
    Muted,
    Accent,
}

impl Tone {
    /// The name the browser mirror and the fixture use.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Bad => "bad",
            Self::Muted => "muted",
            Self::Accent => "accent",
        }
    }
}

/// The state line of an agent card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardState {
    pub label: &'static str,
    pub tone: Tone,
}

/// Whether a plan task changed against the previous revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    New,
    Changed,
}

impl Mark {
    /// The name the browser mirror and the fixture use.
    pub const fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::New => "new",
            Self::Changed => "changed",
        }
    }
}

/// The three columns of the work board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageColumn {
    Queued,
    InProgress,
    Done,
}

pub const NOTHING_NEEDS_YOU: &str = "Nothing needs you right now.";

/// The board's region names, in reading order: the Needs you band, then the Team, Work
/// and Conversation columns. Each heads its region and names its accessible group.
pub const REGION_NEEDS_YOU: &str = "Needs you";
pub const REGION_TEAM: &str = "Team";
pub const REGION_WORK: &str = "Work";
pub const REGION_CONVERSATION: &str = "Conversation";
/// The drawer that opens over Work and Conversation.
pub const REGION_DRAWER: &str = "Details";

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// A short age: "12s", "4m", "2h", "3d". `None` when the time was never recorded.
pub fn age(now_ms: u64, at_ms: u64) -> Option<String> {
    if at_ms == 0 {
        return None;
    }
    let seconds = now_ms.saturating_sub(at_ms) / 1000;
    Some(match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    })
}

/// "active 12s ago", from the pane's last output.
pub fn active_ago(now_ms: u64, last_output_at: Option<u64>) -> Option<String> {
    age(now_ms, last_output_at?).map(|age| format!("active {age} ago"))
}

/// The wall-clock time as "20:31", in the client's UTC offset. `None` for an
/// unrecorded time.
pub fn clock(at_ms: u64, utc_offset_minutes: i32) -> Option<String> {
    if at_ms == 0 {
        return None;
    }
    let minutes = (at_ms / 60_000) as i64 + i64::from(utc_offset_minutes);
    let of_day = minutes.rem_euclid(24 * 60);
    Some(format!("{:02}:{:02}", of_day / 60, of_day % 60))
}

/// The letter and name an agent client shows under.
pub fn client_mark(client: Option<&str>) -> (char, &'static str) {
    match client {
        Some("claude") => ('C', "Claude"),
        Some("codex") => ('X', "Codex"),
        Some("agy") => ('A', "Agy"),
        _ => ('?', "Client unknown"),
    }
}

/// "Claude · Opus 5.5", "Codex · default model", "Agy · model unknown".
pub fn identity(participant: &Participant) -> String {
    let (mark, label) = client_mark(participant.client.as_deref());
    if mark == '?' {
        return label.to_string();
    }
    let model = match (&participant.model, &participant.role) {
        (Some(model), _) => model.as_str(),
        // Only agents Daedalus started carry a role, and they start on the default model.
        (None, Some(_)) => "default model",
        (None, None) => "model unknown",
    };
    format!("{label} · {model}")
}

/// Whether the agent's last result was blocked and it has not claimed work since.
pub fn is_blocked(name: &str, board: &Board, timeline: &[crate::agent_bus::Event]) -> bool {
    let holds_task = board
        .tasks
        .iter()
        .any(|task| task.claimed && task.to == name);
    if holds_task {
        return false;
    }
    let mut blocked = false;
    for event in timeline {
        match &event.kind {
            EventKind::TaskClaimed { name: by, .. } if by == name => blocked = false,
            EventKind::TaskFinished {
                name: by, outcome, ..
            } if by == name => blocked = *outcome == Outcome::Blocked,
            EventKind::PlanTaskReported {
                assignee, outcome, ..
            } if assignee == name => blocked = *outcome == Outcome::Blocked,
            _ => {}
        }
    }
    blocked
}

/// The state line of an agent card: the first rule that matches.
pub fn card_state(
    participant: &Participant,
    board: &Board,
    timeline: &[crate::agent_bus::Event],
) -> CardState {
    let (label, tone) = if !participant.online {
        ("Offline", Tone::Muted)
    } else if participant.agent_state == Some(AgentState::WaitingForApproval) {
        ("Needs approval", Tone::Waiting)
    } else if participant.agent_state == Some(AgentState::Error) {
        ("Error", Tone::Bad)
    } else if is_blocked(&participant.name, board, timeline) {
        ("Blocked", Tone::Bad)
    } else if participant.agent_state == Some(AgentState::Thinking) {
        ("Thinking", Tone::Working)
    } else {
        ("Idle", Tone::Muted)
    };
    CardState { label, tone }
}

/// "Builder · Fix selection on resize · 14m", "Reviewer · 1 queued", "Lead", "".
pub fn role_line(
    participant: &Participant,
    board: &Board,
    plan: Option<&Plan>,
    now_ms: u64,
) -> String {
    let name = participant.name.as_str();
    let role = match &participant.role {
        Some(role) => role.as_str(),
        None if board.orchestrator.as_deref() == Some(name) => "Lead",
        None => "",
    };
    let mut parts: Vec<String> = Vec::new();
    if !role.is_empty() {
        parts.push(role.to_string());
    }
    let working = board
        .tasks
        .iter()
        .find(|task| task.claimed && task.to == name)
        .map(|task| (task.goal.as_str(), task.claimed_at_ms.unwrap_or(0)))
        .or_else(|| {
            plan?.tasks.iter().find_map(|task| {
                let attempt = task
                    .attempts
                    .iter()
                    .rev()
                    .find(|attempt| attempt.assignee == name && attempt.outcome.is_none())?;
                (task.status == TaskStatus::Running)
                    .then_some((task.spec.goal.as_str(), attempt.started_at_ms))
            })
        });
    if let Some((goal, since)) = working {
        parts.push(goal.to_string());
        parts.extend(age(now_ms, since));
    }
    let queued = board
        .tasks
        .iter()
        .filter(|task| !task.claimed && task.to == name)
        .count()
        + plan.map_or(0, |plan| {
            plan.tasks
                .iter()
                .filter(|task| task.spec.assignee == name && task.status == TaskStatus::Ready)
                .count()
        });
    if queued > 0 {
        parts.push(format!("{queued} queued"));
    }
    parts.join(" · ")
}

/// The small badges under a card: "Nudges off", "Auto-approve".
pub fn pills(participant: &Participant) -> Vec<&'static str> {
    let mut pills = Vec::new();
    if !participant.nudges {
        pills.push("Nudges off");
    }
    if participant.auto_approve {
        pills.push("Auto-approve");
    }
    pills
}

/// How a conversation names a party: the person is "you", the team is "team".
pub fn party(name: &str) -> &str {
    match name {
        PERSON => "you",
        TEAM => "team",
        other => other,
    }
}

/// "20:31 · reviewer → lead"; without a time, "reviewer → lead".
pub fn message_header(at_ms: u64, from: &str, to: &str, utc_offset_minutes: i32) -> String {
    let route = format!("{} → {}", party(from), party(to));
    match clock(at_ms, utc_offset_minutes) {
        Some(time) => format!("{time} · {route}"),
        None => route,
    }
}

/// "Queued · 2", "In progress · 2", "Done · 3".
pub fn column_heading(column: StageColumn, count: usize) -> String {
    let name = match column {
        StageColumn::Queued => "Queued",
        StageColumn::InProgress => "In progress",
        StageColumn::Done => "Done",
    };
    format!("{name} · {count}")
}

/// What an empty column says. `dispatch_label` is the button that adds work.
pub fn column_empty(column: StageColumn, dispatch_label: &str) -> String {
    match column {
        StageColumn::Queued => format!("Nothing queued. Use {dispatch_label} to add work."),
        StageColumn::InProgress => {
            "Nothing in progress. Queued tasks start when an agent takes them.".to_string()
        }
        StageColumn::Done => "Nothing done yet.".to_string(),
    }
}

/// How each task of a revision differs from the one before, matched by
/// position, and the one-line summary. The summary is `None` when nothing
/// changed or there is no previous revision.
pub fn revision_changes(
    previous: &[TaskSpec],
    current: &[TaskSpec],
    previous_revision: u64,
) -> (Vec<Mark>, Option<String>) {
    if previous.is_empty() {
        return (vec![Mark::None; current.len()], None);
    }
    let mut marks = Vec::with_capacity(current.len());
    let mut notes = Vec::new();
    for index in 0..previous.len().max(current.len()) {
        let number = index + 1;
        match (previous.get(index), current.get(index)) {
            (Some(before), Some(after)) if before != after => {
                marks.push(Mark::Changed);
                notes.push(format!("task {number} changed"));
            }
            (Some(_), Some(_)) => marks.push(Mark::None),
            (None, Some(_)) => {
                marks.push(Mark::New);
                notes.push(format!("task {number} added"));
            }
            (Some(_), None) => notes.push(format!("task {number} removed")),
            (None, None) => {}
        }
    }
    let summary = (!notes.is_empty()).then(|| {
        format!(
            "Changed since revision {previous_revision}: {}.",
            notes.join(", ")
        )
    });
    (marks, summary)
}

/// "Plan revision 2 · 4 tasks from lead".
pub fn revision_title(revision: u64, tasks: usize, lead: &str) -> String {
    format!(
        "Plan revision {revision} · {} from {lead}",
        plural(tasks, "task", "tasks")
    )
}

fn route(task: &Task) -> String {
    format!("From {} → {}", party(&task.from), party(&task.to))
}

/// "From lead → reviewer · proposed 2m ago".
pub fn proposal_detail(task: &Task, now_ms: u64) -> String {
    match age(now_ms, task.created_at_ms) {
        Some(age) => format!("{} · proposed {age} ago", route(task)),
        None => route(task),
    }
}

/// "builder-2 is waiting for approval in its terminal".
pub fn waiting_title(name: &str) -> String {
    format!("{name} is waiting for approval in its terminal")
}

/// "reviewer is blocked".
pub fn blocked_title(name: &str) -> String {
    format!("{name} is blocked")
}

/// "docs asks".
pub fn asks_title(name: &str) -> String {
    format!("{name} asks")
}

/// "Needs you · 2".
pub fn needs_heading(count: usize) -> String {
    format!("Needs you · {count}")
}

/// A goal's next step while a revision waits for the person: "You review revision 2".
pub fn you_review_revision(revision: u64) -> String {
    format!("You review revision {revision}")
}

/// A running goal's next step while a task waits for recovery.
pub const YOU_REVIEW_RECOVERY: &str = "You review task recovery";

fn hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// `text` with the bidirectional controls and zero-width characters taken out.
pub(crate) fn visible(text: &str) -> String {
    text.chars().filter(|c| !hidden(*c)).collect()
}

/// A message's text as the board shows it: the hidden characters taken out, so a bidi
/// override or a zero-width character cannot disguise what it says.
pub fn message_text(text: &str) -> String {
    visible(text)
}

/// "Reason: {reason}", with the Unicode bidirectional controls and zero-width
/// characters taken out so a request cannot disguise what it says. Empty when
/// nothing is left to show.
pub fn request_reason(reason: &str) -> String {
    let clean: String = reason.chars().filter(|c| !hidden(*c)).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        String::new()
    } else {
        format!("Reason: {clean}")
    }
}

/// "Goal · Ship 0.0.49 · 3 of 7 tasks done", "No active goal".
pub fn goal_line(plan: Option<&Plan>) -> String {
    let Some(plan) = plan else {
        return "No active goal".to_string();
    };
    let done = plan
        .tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Done)
        .count();
    format!(
        "Goal · {} · {done} of {} done",
        plan.goal,
        plural(plan.tasks.len(), "task", "tasks")
    )
}

/// The heading over the agent cards.
pub fn team_heading(board: &Board) -> String {
    let agents = board.participants.len();
    match &board.team {
        Some(team) => format!(
            "Team · {} · {} · {} of {} extra used",
            team.name,
            plural(agents, "agent", "agents"),
            team.extra_used,
            team.extra_agents
        ),
        None => format!("Agents · {agents}"),
    }
}

/// "From lead → reviewer · proposed 2m ago · task 7f3a12bc".
pub fn task_meta(task: &Task, stage: TaskStage, now_ms: u64) -> String {
    let (verb, since) = match stage {
        TaskStage::Proposal => ("proposed", task.created_at_ms),
        TaskStage::Queued => ("queued", task.created_at_ms),
        TaskStage::Claimed => ("claimed", task.claimed_at_ms.unwrap_or(0)),
    };
    let mut parts = vec![route(task)];
    parts.extend(age(now_ms, since).map(|age| format!("{verb} {age} ago")));
    parts.push(format!("task {}", &task.id.to_string()[..8]));
    parts.join(" · ")
}

/// A folded run of routine events: the first one, then how many more.
pub fn fold_line(at_ms: u64, first: &EventKind, more: usize, utc_offset_minutes: i32) -> String {
    let mut parts = Vec::new();
    parts.extend(clock(at_ms, utc_offset_minutes));
    parts.push(first.describe());
    parts.push(format!(
        "{more} more {}",
        if more == 1 { "event" } else { "events" }
    ));
    parts.join(" · ")
}

/// Whether an event may fold into a run. Results, messages, undelivered briefs
/// and agent requests never do.
pub fn is_routine(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Joined { .. }
            | EventKind::ParticipantLeft { .. }
            | EventKind::TaskClaimed { .. }
            | EventKind::TaskDispatched { .. }
            | EventKind::OrchestratorSelected { .. }
            | EventKind::ApprovalModeChanged { .. }
            | EventKind::PlanTaskReady { .. }
    )
}

/// The conversation's filters and the picker that narrows it to one agent.
pub const FILTER_ALL: &str = "All";
pub const FILTER_MESSAGES: &str = "Messages";
pub const FILTER_RESULTS: &str = "Results";
pub const AGENT_PICKER: &str = "Agent";
pub const EVERYONE: &str = "Everyone";
/// The conversation box and its button.
pub const COMPOSE_PLACEHOLDER: &str = "Message the team or @agent…";
pub const SEND_MESSAGE: &str = "Send message";
/// A result card's buttons; "Follow-up task" is [`FOLLOW_UP_TASK`].
pub const DETAILS: &str = "Details";
pub const COPY_BRIEF: &str = "Copy brief";
/// The conversation's refresh, which reads new events.
pub const CHECK_FOR_NEW_EVENTS: &str = "Check for new events";
pub const CONVERSATION_EMPTY: &str =
    "No messages or results yet. Agents' messages to each other appear here.";
pub const CONVERSATION_LOADING: &str = "Loading activity…";
pub const CONVERSATION_GAP: &str = "Earlier events have expired. Showing retained activity.";
pub const CONVERSATION_NO_MATCH: &str = "No events match these filters.";
pub const CONVERSATION_SHOW_EVERYTHING: &str = "Choose All and Everyone to see every event.";

/// A quiet event line in the conversation: "20:34 · Agent left · docs"; without a
/// time, the event alone. The text loses its hidden characters, as a message does.
pub fn event_line(at_ms: u64, text: &str, utc_offset_minutes: i32) -> String {
    let text = visible(text);
    match clock(at_ms, utc_offset_minutes) {
        Some(time) => format!("{time} · {text}"),
        None => text,
    }
}

/// The toggle beside a folded run: "Show 2 more events" while folded, "Hide 2 events"
/// once open.
pub fn fold_toggle(more: usize, open: bool) -> String {
    let events = if more == 1 { "event" } else { "events" };
    if open {
        format!("Hide {more} {events}")
    } else {
        format!("Show {more} more {events}")
    }
}

/// Who a message typed in the conversation box goes to, and what it says. A leading
/// "@name" addresses that agent; anything else goes to the whole team. `None` when there
/// is nothing to send.
pub fn compose_address(draft: &str) -> Option<(&str, &str)> {
    let draft = draft.trim();
    let (to, text) = match draft.strip_prefix('@') {
        Some(rest) if rest.starts_with(|c: char| !c.is_whitespace()) => {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (&rest[..end], rest[end..].trim())
        }
        _ => (TEAM, draft),
    };
    (!text.is_empty()).then_some((to, text))
}

/// Refuses a message to a name the board does not have.
pub fn unknown_agent(name: &str) -> String {
    format!("No agent named {name} is on the board.")
}

/// Why a draft that is only "@name" sends nothing: it names an agent and says nothing to
/// it. `None` for any other draft.
pub fn bare_mention(draft: &str) -> Option<String> {
    let name = draft.trim().strip_prefix('@')?;
    (!name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| format!("Write a message after @{name} to send it."))
}

/// What the Start dialog says when Start is pressed while an earlier start is still on its
/// way.
pub const START_IN_PROGRESS: &str = "A start is already in progress. Wait for it to finish.";

/// What the conversation box says when Send is pressed while another board action is still
/// running. The browser board shows it; the message stays in the box.
pub const SEND_IN_PROGRESS: &str =
    "Another board action is still running. Send again when it finishes.";

/// What the conversation box reads as to assistive technology; its placeholder says what
/// to write.
pub const COMPOSE_LABEL: &str = "Message";

/// The Agent picker as it shows: "Agent · Everyone", or "Agent · builder-1".
pub fn agent_picker_label(agent: Option<&str>) -> String {
    format!("{AGENT_PICKER} · {}", agent.unwrap_or(EVERYONE))
}

/// A result card's name: "Completed · builder-1 · Write the patch".
pub fn result_card_label(outcome: Outcome, name: &str, goal: &str) -> String {
    format!("{} · {goal}", result_owner(outcome, name))
}

/// Whose result a card's buttons act on: "Completed · builder-1".
pub fn result_owner(outcome: Outcome, name: &str) -> String {
    format!("{} · {name}", outcome.label())
}

/// The next setup step the Needs you band offers while no orchestrator is online.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    Choose,
    Register,
    Reconnect,
    Open,
}

impl SetupStep {
    /// The name the browser mirror and the fixture use.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Choose => "choose",
            Self::Register => "register",
            Self::Reconnect => "reconnect",
            Self::Open => "open",
        }
    }

    /// The step's button label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Choose => "Choose an orchestrator",
            Self::Register => "Register a terminal",
            Self::Reconnect => "Reconnect an agent",
            Self::Open => "Open an Agent",
        }
    }

    /// The line that explains the step.
    pub const fn detail(self) -> &'static str {
        match self {
            Self::Choose => "Select an online orchestrator in Team.",
            Self::Register => "Add an open Agent terminal to the board from Team.",
            Self::Reconnect => "Reconnect an agent or open an Agent terminal.",
            Self::Open => "Open an Agent terminal, then add it to the board from Team.",
        }
    }
}

/// The team column's link to the dialog that adds a running terminal, and that
/// dialog's title.
pub const ADD_AN_OPEN_TERMINAL: &str = "Add an open terminal";
/// The dialog's submit button.
pub const ADD_TO_BOARD: &str = "Add to board";
/// The Team column with no agents on the board.
pub const NO_AGENTS: &str = "No agents are on the board yet.";
/// The Team column with no agents and no terminal to add.
pub const START_AN_AGENT_TERMINAL: &str = "Start an Agent terminal to add it to the board.";
/// The first-run panel, which fills the board while it has no agents and no team.
pub const FIRST_RUN_TITLE: &str = "Set up a team for this workspace";
pub const FIRST_RUN_BODY: &str =
    "A lead plans the work and hands tasks to agents. You approve the plan; they do the rest.";
/// The first-run steps: what to do, then what it does.
pub const FIRST_RUN_STEPS: [(&str, &str); 3] = [
    (
        crate::agent_team::START_A_TEAM,
        "Opens agent terminals and makes one of them the lead",
    ),
    (
        "Give it a goal",
        "The lead proposes a plan and the agents it needs",
    ),
    ("Approve the plan", "Tasks start; you see them here"),
];
/// Above "Add an open terminal" on the first-run panel.
pub const FIRST_RUN_ALREADY: &str = "Already have agents running?";

/// First-run step `number`, counted from 1: "1 · Start a team · Opens agent terminals…".
pub fn first_run_step(number: usize) -> String {
    let (step, detail) = FIRST_RUN_STEPS[number - 1];
    format!("{number} · {step} · {detail}")
}

/// Clears the work filter.
pub const SHOW_ALL: &str = "Show all";
/// Under the Done column.
pub const SHOW_ALL_IN_CONVERSATION: &str = "Show all in Conversation";
/// The pill on a plan task's card.
pub const GOAL_PILL: &str = "Goal";
/// A plan task that waits for the write slot.
pub const WAITS_FOR_WRITER: &str = "waits for a writer";
/// The Needs you button that hides a question on this device.
pub const DISMISS: &str = "Dismiss";
/// The Needs you button that answers a question.
pub const REPLY: &str = "Reply";
/// The Needs you button that opens a plan revision.
pub const REVIEW: &str = "Review";
/// The Needs you button that opens a proposal.
pub const REVIEW_TASK: &str = "Review task";
/// The Needs you button that approves a proposal.
pub const APPROVE_TASK: &str = "Approve task";
/// The Needs you button that follows up on a blocked result.
pub const FOLLOW_UP_TASK: &str = "Follow-up task";
/// The Needs you button for an offline agent with assignments. The row keeps its copy.
pub const RECONNECT_PARTICIPANT: &str = "Reconnect participant";
/// The first button on an online agent's card, and on a waiting or blocked row.
pub const OPEN_TERMINAL: &str = "Open terminal";
/// The first button on an offline agent's card.
pub const RECONNECT: &str = "Reconnect";
/// The pill on a plan task that stopped with a blocked report.
pub const BLOCKED_PILL: &str = "Blocked";
/// The pill on a plan task whose terminal went away mid-attempt.
pub const INTERRUPTED_PILL: &str = "Interrupted";
/// The Needs you button that opens a blocked or interrupted plan task.
pub const REVIEW_RECOVERY: &str = "Review recovery";
/// The Needs you button that releases a cancelled writer's hold.
pub const CONFIRM_TERMINAL_STOPPED: &str = "Confirm terminal stopped";
/// The Work button that takes an agent's next queued task.
pub const CLAIM_NEXT: &str = "Claim next";
/// The Team column while the agents are read.
pub const TEAM_REFRESHING: &str = "Refreshing the team…";
/// The Team column once the agents were read.
pub const TEAM_REFRESHED: &str = "Team refreshed.";
/// The board status once Reconnect took the replacement terminal.
pub const AGENT_RECONNECTED: &str = "Agent reconnected.";
/// Reconnect refused because the agent changed while the dialog was open.
pub const AGENT_CHANGED: &str = "This agent changed. Review the Team list.";
/// Report result refused because the agent went offline or its claim went away.
pub const CLAIM_GONE: &str = "This agent is offline or the task is no longer claimed.";
/// Redispatch refused because the recipient came back online.
pub const REDISPATCH_RECONNECTED: &str = "The agent reconnected. Review the current assignment.";
/// Create goal refused because the agents on the board changed under the draft.
pub const GOAL_AGENTS_CHANGED: &str =
    "The agents on the board changed. Review your draft before creating the goal.";
/// Claim next refused for an offline agent.
pub const CLAIM_OFFLINE: &str = "The agent is offline. Reconnect before claiming.";
/// Claim next refused while the agent holds a plan task.
pub const CLAIM_MANAGED_BUSY: &str = "This agent has a managed task to finish or recover.";
/// Add to board refused because the agent or the terminal changed under the dialog.
pub const AVAILABILITY_CHANGED: &str =
    "Agent or terminal availability changed. Check Team and try again.";
/// A board read that did not return the agents.
pub const UNEXPECTED_AGENT_LIST: &str = "Unexpected agent list.";
/// The board before its first read lands.
pub const LOADING_AGENTS: &str = "Loading workspace agents…";
/// The accessible description of the task button.
pub const DISPATCH_DESCRIPTION: &str = "Send a standalone task to one agent.";

/// The Team column when reading the agents failed.
pub fn team_refresh_failed(error: &str) -> String {
    format!("Could not refresh the team. {error}")
}

/// The notice after a message went to an agent.
pub fn message_sent(to: &str) -> String {
    format!("Message sent to {to}.")
}

/// A board read the person asked for that failed; the daemon's words follow as the detail.
pub fn board_refresh_failed(error: &str) -> String {
    format!("Could not refresh board. {error}")
}

/// The Worktrees section when reading the list failed; the daemon's words follow as the detail.
pub fn worktrees_read_failed(error: &str) -> String {
    format!("Could not read the worktrees. {error}")
}

/// The terminal tail task ended without an answer.
pub const TERMINAL_READ_FAILED: &str = "The terminal read failed unexpectedly.";
/// The terminal tail answered with something other than the screen.
pub const UNEXPECTED_TERMINAL_REPLY: &str = "Unexpected terminal reply.";
/// The terminal tail did not answer in time.
pub const TERMINAL_READ_TIMED_OUT: &str = "The terminal read timed out.";

/// Remove all clean's reason for keeping a worktree whose agent is on the board of another
/// workspace open on the same folder.
pub const ANOTHER_WORKSPACE_USES_IT: &str = "Another workspace uses it.";

/// What Remove all clean kept and why, each worktree by its folder name, or `None` when it
/// kept nothing.
pub fn worktrees_kept(kept: &[crate::agent_team::KeptWorktree]) -> Option<String> {
    if kept.is_empty() {
        return None;
    }
    let count = match kept.len() {
        1 => "1 worktree".to_owned(),
        count => format!("{count} worktrees"),
    };
    let reasons = kept
        .iter()
        .map(|kept| {
            let path = kept.path.to_string_lossy();
            let path = path.trim_end_matches(['/', '\\']);
            let folder = path.rsplit(['/', '\\']).next().unwrap_or(path);
            format!("{folder}: {}", kept.reason)
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!("Kept {count}. {reasons}"))
}

/// The detail of a plan task that needs recovery: "Blocked · Ship 0.0.49", with a note when
/// the previous writer still holds the write slot.
pub fn recovery_detail(interrupted: bool, goal: &str, writer_hold: bool) -> String {
    let status = if interrupted {
        INTERRUPTED_PILL
    } else {
        BLOCKED_PILL
    };
    let hold = if writer_hold {
        " · Previous write terminal must stop before recovery"
    } else {
        ""
    };
    format!("{status} · {goal}{hold}")
}

/// The detail of an offline agent that still holds work: "Offline · 2 active assignments".
pub fn reconnect_detail(assignments: usize) -> String {
    format!(
        "Offline · {}",
        plural(assignments, "active assignment", "active assignments")
    )
}

/// The Needs you button that approves a plan revision: "Approve revision 2".
pub fn approve_revision(revision: u64) -> String {
    format!("Approve revision {revision}")
}

/// The accessible label of a card's body, which filters the work to that agent.
pub fn show_tasks_for(name: &str) -> String {
    format!("Show tasks for {name}")
}

/// The chip over the work columns while they show one agent's tasks.
pub fn showing_tasks_for(name: &str) -> String {
    format!("Showing tasks for {name}")
}

/// "Show all 5", under the first Needs you rows.
pub fn show_all_needs(count: usize) -> String {
    format!("Show all {count}")
}

/// What assistive tech calls an agent card: "builder, Thinking, Claude · Opus 5.5".
pub fn card_label(name: &str, state: &str, identity: &str) -> String {
    format!("{name}, {state}, {identity}")
}

/// A plan task waiting on an earlier one: "after task 2".
pub fn after_task(number: usize) -> String {
    format!("after task {number}")
}

/// The agent and age on a queued or running card: "builder · 14m".
pub fn work_meta(agent: &str, at_ms: u64, now_ms: u64) -> String {
    match age(now_ms, at_ms) {
        Some(age) => format!("{} · {age}", party(agent)),
        None => party(agent).to_string(),
    }
}

/// The agent and age on a done card: "builder · 3m ago".
pub fn done_meta(agent: &str, at_ms: u64, now_ms: u64) -> String {
    match age(now_ms, at_ms) {
        Some(age) => format!("{} · {age} ago", party(agent)),
        None => party(agent).to_string(),
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

/// The detail of a blocked agent: "31m · Waiting for the API key".
pub fn blocked_detail(at_ms: u64, now_ms: u64, result: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let age = age(now_ms, at_ms);
    parts.extend(age.as_deref());
    let line = first_line(result);
    if !line.is_empty() {
        parts.push(line);
    }
    parts.join(" · ")
}

/// The detail of a question to the person: "Ship it tonight? · 2m ago".
pub fn asks_detail(text: &str, at_ms: u64, now_ms: u64) -> String {
    let text = visible(text);
    let line = first_line(&text);
    match age(now_ms, at_ms) {
        Some(age) if line.is_empty() => format!("{age} ago"),
        Some(age) => format!("{line} · {age} ago"),
        None => line.to_string(),
    }
}

/// A card's live line: the pane's last line after "›". `None` when there is no line, or
/// when it is only a frame or rule drawn by a terminal app, which says nothing.
pub fn live_line(last_line: Option<&str>) -> Option<String> {
    screen_line(last_line).map(|line| format!("› {line}"))
}

/// A terminal's last row as text, or `None` for a blank row or one drawn only in
/// box-drawing and block characters (a TUI's frame or footer border). The waiting row's
/// detail uses it bare; a card's live line adds "› ".
pub fn screen_line(last_line: Option<&str>) -> Option<String> {
    let line = last_line?.trim();
    let drawing = |c: char| c.is_whitespace() || ('\u{2500}'..='\u{259F}').contains(&c);
    (!line.chars().all(drawing)).then(|| line.to_string())
}

// Drawers: a task, a goal or an agent over the work and the conversation.

/// Closes the open drawer.
pub const CLOSE: &str = "Close";
/// The task drawer's sections.
pub const DONE_WHEN: &str = "Done when";
pub const ARTIFACTS: &str = "Artifacts";
/// A task without artifacts.
pub const NO_ARTIFACTS: &str = "None";
/// The task drawer's footer, by stage.
pub const CANCEL_TASK: &str = "Cancel task";
pub const REDISPATCH: &str = "Redispatch…";
pub const REJECT_TASK: &str = "Reject task";
pub const REPORT_RESULT: &str = "Report result";
pub const CONFIRM_CANCELLATION: &str = "Confirm cancellation";
/// A queued or claimed task whose agent went offline.
pub const OFFLINE_ASSIGNMENT: &str =
    "The recipient is offline. Reconnect them to keep the assignment.";
/// The goal drawer switches between its plan and the goal history.
pub const HISTORY: &str = "History";
pub const BACK_TO_PLAN: &str = "Back to plan";
/// Opens the feedback field that sends a revision back to the lead.
pub const SEND_BACK: &str = "Send back…";
/// The goal drawer's plan table headings.
pub const GOAL_TABLE: [&str; 5] = ["#", "Task", "Agent", "Access", "After"];
/// The heading of the plan table's last column, where a task shows "new" or "changed". The
/// browser table hides it visually; the native table draws the mark without a heading.
pub const GOAL_MARK_COLUMN: &str = "Change";
/// The agent drawer's menu and its items.
pub const MORE_ACTIONS: &str = "More actions";
pub const MAKE_ORCHESTRATOR: &str = "Make orchestrator";
pub const PAUSE_NUDGES: &str = "Pause nudges";
pub const RESUME_NUDGES: &str = "Resume nudges";
pub const REMOVE_FROM_BOARD: &str = "Remove from board";
pub const KEEP: &str = "Keep";
/// Why an agent cannot be removed yet.
pub const REMOVE_BLOCKED_BY_GOAL: &str = "Close the active goal before removing this agent.";
pub const REMOVE_BLOCKED_BY_TASKS: &str = "Finish or cancel this agent's tasks before removing it.";
/// The agent drawer's sections.
pub const SECTION_TERMINAL: &str = "Terminal";
pub const SECTION_TASKS: &str = "Tasks";
pub const SECTION_THREAD: &str = "Thread";
/// The tasks section of an agent with no work yet.
pub const AGENT_NO_TASKS: &str = "No tasks for this agent yet.";
/// The terminal section before its first read, and with nothing on the screen.
pub const TAIL_EMPTY: &str = "No output yet.";
pub const TAIL_LOADING: &str = "Loading output…";
/// How many rows of an agent's terminal the drawer shows.
pub const TAIL_ROWS: usize = 12;
/// The policy popover.
pub const POLICY_TITLE: &str = "Approval policy";
pub const CANCEL: &str = "Cancel";
pub const SAVE_APPROVAL_MODE: &str = "Save approval mode";
/// Header actions that move into "More actions" on a narrow board.
pub const REFRESH_BOARD: &str = "Refresh board";
pub const BACK_TO_TERMINALS: &str = "Back to terminals";

/// The task drawer's status pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskPill {
    AwaitingApproval,
    Queued,
    InProgress,
    Done,
    Blocked,
    Cancelled,
}

impl TaskPill {
    /// An open task's pill, by its stage.
    pub const fn for_stage(stage: TaskStage) -> Self {
        match stage {
            TaskStage::Proposal => Self::AwaitingApproval,
            TaskStage::Queued => Self::Queued,
            TaskStage::Claimed => Self::InProgress,
        }
    }

    /// A finished task's pill, by its outcome.
    pub const fn for_outcome(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Completed => Self::Done,
            Outcome::Blocked => Self::Blocked,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AwaitingApproval => "Awaiting approval",
            Self::Queued => "Queued",
            Self::InProgress => "In progress",
            Self::Done => "Done",
            Self::Blocked => "Blocked",
            Self::Cancelled => "Cancelled",
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::AwaitingApproval => Tone::Waiting,
            Self::Queued | Self::Cancelled => Tone::Muted,
            Self::InProgress => Tone::Working,
            Self::Done => Tone::Accent,
            Self::Blocked => Tone::Bad,
        }
    }
}

impl Mark {
    /// The mark beside a plan task: "new", "changed", or nothing.
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::New => "new",
            Self::Changed => "changed",
        }
    }
}

/// "From lead → reviewer · proposed 2m ago · task 7f3a12bc".
pub fn task_drawer_meta(task: &Task, now_ms: u64) -> String {
    let id = task.id.simple().to_string();
    format!("{} · task {}", proposal_detail(task, now_ms), &id[..8])
}

/// "reviewer is offline. Approving queues the task until it reconnects."
pub fn offline_note(to: &str) -> String {
    format!("{to} is offline. Approving queues the task until it reconnects.")
}

/// The goal drawer's pill: "Waiting for a plan", "Revision 2 awaits you", "Running",
/// "Completed" or "Cancelled".
pub fn goal_pill(plan: &Plan) -> String {
    use crate::agent_plan::PlanStatus;
    match plan.status {
        PlanStatus::WaitingForPlan => "Waiting for a plan".into(),
        PlanStatus::AwaitingApproval => format!("Revision {} awaits you", plan.revision),
        PlanStatus::Running => "Running".into(),
        PlanStatus::Completed => "Completed".into(),
        PlanStatus::Cancelled => "Cancelled".into(),
    }
}

/// "Remove builder", the second step of removing an agent.
pub fn remove_agent(name: &str) -> String {
    format!("Remove {name}")
}

/// The question the second step asks.
pub fn remove_question(name: &str) -> String {
    format!("Remove {name} from the board? It stops receiving tasks until it registers again.")
}

/// "Could not read the terminal: {error}".
pub fn tail_failed(error: &str) -> String {
    format!("Could not read the terminal: {error}")
}

/// "builder is offline. Reconnect to see its terminal."
pub fn tail_offline(name: &str) -> String {
    format!("{name} is offline. Reconnect to see its terminal.")
}

/// A task in the agent drawer: "In progress · Write the patch".
pub fn drawer_task_line(pill: TaskPill, goal: &str) -> String {
    format!("{} · {goal}", pill.label())
}

/// The thread section before the agent and the person have written: "No messages with
/// builder yet."
pub fn thread_empty(name: &str) -> String {
    format!("No messages with {name} yet.")
}

/// The agent drawer's message box placeholder: "Message builder…".
pub fn thread_placeholder(name: &str) -> String {
    format!("Message {name}…")
}

/// "Claude · Opus 5.5 · active 2m ago": the agent's identity and when it last wrote.
pub fn agent_drawer_identity(participant: &Participant, now_ms: u64) -> String {
    let identity = identity(participant);
    match active_ago(now_ms, participant.last_output_at) {
        Some(active) => format!("{identity} · {active}"),
        None => identity,
    }
}

/// The last [`TAIL_ROWS`] rows of an agent's terminal worth showing, oldest first. Each
/// row loses its control, bidirectional and zero-width characters, because a terminal can
/// print anything; then, like every terminal line on the board, blank rows and rows drawn
/// only in box-drawing characters go.
pub fn terminal_tail(rows: &[String]) -> Vec<String> {
    let mut tail: Vec<String> = rows
        .iter()
        .rev()
        .filter_map(|row| {
            let clean: String = row
                .chars()
                .filter(|c| !c.is_control() && !hidden(*c))
                .collect();
            screen_line(Some(&clean))
        })
        .take(TAIL_ROWS)
        .collect();
    tail.reverse();
    tail
}

/// The header chip that opens the policy popover.
pub const fn policy_chip(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::RequireApproval => "Approval required",
        ApprovalMode::AutoStart => "Direct dispatch",
    }
}

/// What each choice in the policy popover does.
pub const fn policy_description(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::RequireApproval => "Each task waits until you approve it.",
        ApprovalMode::AutoStart => "Tasks go straight to the agent's queue.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_bus::{Board, Event, EventKind, Outcome, Participant, Task, TaskStage};
    use crate::agent_plan::{Plan, TaskSpec};
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../scripts/tests/fixtures/agent-board-copy.json"
        ))
        .unwrap()
    }

    fn get<T: DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).unwrap()
    }

    fn text(case: &Value) -> &str {
        case["text"].as_str().unwrap()
    }

    fn optional_text(case: &Value, key: &str) -> Option<String> {
        case[key].as_str().map(str::to_string)
    }

    fn plan_from(value: &Value) -> Option<Plan> {
        if value.is_null() {
            return None;
        }
        let mut plan = value.clone();
        let fields = plan.as_object_mut().unwrap();
        for (key, default) in [
            ("id", json!("00000000-0000-0000-0000-0000000000c1")),
            ("team", json!([])),
            ("approval", Value::Null),
            ("feedback", Value::Null),
            ("cancellation_reason", Value::Null),
        ] {
            fields.entry(key).or_insert(default);
        }
        Some(get(&plan))
    }

    fn column(id: &str) -> StageColumn {
        match id {
            "queued" => StageColumn::Queued,
            "in_progress" => StageColumn::InProgress,
            "done" => StageColumn::Done,
            other => panic!("unknown column {other}"),
        }
    }

    fn tone(id: &str) -> Tone {
        match id {
            "working" => Tone::Working,
            "waiting" => Tone::Waiting,
            "bad" => Tone::Bad,
            "muted" => Tone::Muted,
            "accent" => Tone::Accent,
            other => panic!("unknown tone {other}"),
        }
    }

    fn mark(id: &str) -> Mark {
        match id {
            "none" => Mark::None,
            "new" => Mark::New,
            "changed" => Mark::Changed,
            other => panic!("unknown mark {other}"),
        }
    }

    fn stage(id: &str) -> TaskStage {
        match id {
            "proposal" => TaskStage::Proposal,
            "queued" => TaskStage::Queued,
            "claimed" => TaskStage::Claimed,
            other => panic!("unknown stage {other}"),
        }
    }

    #[test]
    fn region_names_match_the_mission_fixture() {
        let scenarios: Value = serde_json::from_str(include_str!(
            "../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
        ))
        .unwrap();
        assert_eq!(
            scenarios["board_mission_regions"]["regions"],
            json!([
                REGION_NEEDS_YOU,
                REGION_TEAM,
                REGION_WORK,
                REGION_CONVERSATION
            ])
        );
    }

    #[test]
    fn the_board_copy_fixture_matches() {
        let fixture = fixture();
        let now = fixture["now_ms"].as_u64().unwrap();
        let cases = |section: &str| fixture[section].as_array().unwrap().clone();

        for case in cases("age") {
            let at = case["at_ms"].as_u64().unwrap();
            assert_eq!(age(now, at), optional_text(&case, "text"), "age {at}");
        }
        for case in cases("active_ago") {
            let last = case["last_output_at"].as_u64();
            assert_eq!(active_ago(now, last), optional_text(&case, "text"));
        }
        for case in cases("clock") {
            let at = case["at_ms"].as_u64().unwrap();
            let offset = case["utc_offset_minutes"].as_i64().unwrap() as i32;
            assert_eq!(
                clock(at, offset),
                optional_text(&case, "text"),
                "clock {at}"
            );
        }
        for case in cases("client_mark") {
            let (letter, label) = client_mark(case["client"].as_str());
            assert_eq!(letter.to_string(), case["mark"].as_str().unwrap());
            assert_eq!(label, case["label"].as_str().unwrap());
        }
        for case in cases("identity") {
            let participant: Participant = get(&case["participant"]);
            assert_eq!(identity(&participant), text(&case));
        }
        for case in cases("pills") {
            let participant: Participant = get(&case["participant"]);
            let expected: Vec<String> = get(&case["pills"]);
            assert_eq!(pills(&participant), expected);
        }
        for case in cases("party") {
            assert_eq!(party(case["name"].as_str().unwrap()), text(&case));
        }
        for case in cases("message_header") {
            let header = message_header(
                case["at_ms"].as_u64().unwrap(),
                case["from"].as_str().unwrap(),
                case["to"].as_str().unwrap(),
                case["utc_offset_minutes"].as_i64().unwrap() as i32,
            );
            assert_eq!(header, text(&case));
        }
        for case in cases("column_heading") {
            let heading = column_heading(
                column(case["column"].as_str().unwrap()),
                case["count"].as_u64().unwrap() as usize,
            );
            assert_eq!(heading, text(&case));
        }
        for case in cases("column_empty") {
            let empty = column_empty(
                column(case["column"].as_str().unwrap()),
                case["dispatch_label"].as_str().unwrap(),
            );
            assert_eq!(empty, text(&case));
        }
        for case in cases("revision_changes") {
            let previous: Vec<TaskSpec> = get(&case["previous"]);
            let current: Vec<TaskSpec> = get(&case["current"]);
            let (marks, summary) = revision_changes(
                &previous,
                &current,
                case["previous_revision"].as_u64().unwrap(),
            );
            let expected: Vec<Mark> = case["marks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| mark(id.as_str().unwrap()))
                .collect();
            assert_eq!(marks, expected);
            assert_eq!(summary, optional_text(&case, "summary"));
        }
        for case in cases("revision_title") {
            let title = revision_title(
                case["revision"].as_u64().unwrap(),
                case["tasks"].as_u64().unwrap() as usize,
                case["lead"].as_str().unwrap(),
            );
            assert_eq!(title, text(&case));
        }
        for case in cases("proposal_detail") {
            let task: Task = get(&case["task"]);
            assert_eq!(proposal_detail(&task, now), text(&case));
        }
        for case in cases("waiting_title") {
            assert_eq!(waiting_title(case["name"].as_str().unwrap()), text(&case));
        }
        for case in cases("blocked_title") {
            assert_eq!(blocked_title(case["name"].as_str().unwrap()), text(&case));
        }
        for case in cases("asks_title") {
            assert_eq!(asks_title(case["name"].as_str().unwrap()), text(&case));
        }
        for case in cases("needs_heading") {
            let count = case["count"].as_u64().unwrap() as usize;
            assert_eq!(needs_heading(count), text(&case));
        }
        assert_eq!(
            NOTHING_NEEDS_YOU,
            fixture["nothing_needs_you"].as_str().unwrap()
        );
        for case in cases("you_review_revision") {
            assert_eq!(
                you_review_revision(case["revision"].as_u64().unwrap()),
                text(&case)
            );
        }
        assert_eq!(
            YOU_REVIEW_RECOVERY,
            fixture["you_review_recovery"].as_str().unwrap()
        );
        for case in cases("request_reason") {
            assert_eq!(
                request_reason(case["reason"].as_str().unwrap()),
                text(&case)
            );
        }
        for case in cases("goal_line") {
            assert_eq!(goal_line(plan_from(&case["plan"]).as_ref()), text(&case));
        }
        for case in cases("team_heading") {
            let board: Board = get(&case["board"]);
            assert_eq!(team_heading(&board), text(&case));
        }
        for case in cases("task_meta") {
            let task: Task = get(&case["task"]);
            let stage = stage(case["stage"].as_str().unwrap());
            assert_eq!(task_meta(&task, stage, now), text(&case));
        }
        for case in cases("fold_line") {
            let first: Event = get(&case["first"]);
            let line = fold_line(
                case["at_ms"].as_u64().unwrap(),
                &first.kind,
                case["more"].as_u64().unwrap() as usize,
                case["utc_offset_minutes"].as_i64().unwrap() as i32,
            );
            assert_eq!(line, text(&case));
        }
        for case in cases("is_routine") {
            let event: Event = get(&case["event"]);
            assert_eq!(
                is_routine(&event.kind),
                case["routine"].as_bool().unwrap(),
                "{:?}",
                event.kind
            );
        }
        for case in cases("role_line") {
            let participant: Participant = get(&case["participant"]);
            let board: Board = get(&case["board"]);
            let plan = plan_from(&case["plan"]);
            assert_eq!(
                role_line(&participant, &board, plan.as_ref(), now),
                text(&case)
            );
        }
        for case in cases("card_state") {
            let participant: Participant = get(&case["participant"]);
            let board: Board = get(&case["board"]);
            let timeline: Vec<Event> = get(&case["timeline"]);
            let state = card_state(&participant, &board, &timeline);
            assert_eq!(state.label, case["label"].as_str().unwrap());
            assert_eq!(state.tone, tone(case["tone"].as_str().unwrap()));
        }
    }

    #[test]
    fn the_team_and_work_copy_fixture_matches() {
        let fixture = fixture();
        let now = fixture["now_ms"].as_u64().unwrap();
        let cases = |section: &str| fixture[section].as_array().unwrap().clone();
        let name = |case: &Value| case["name"].as_str().unwrap().to_string();
        let at = |case: &Value| case["at_ms"].as_u64().unwrap();

        for case in cases("setup_step") {
            let step = [
                SetupStep::Choose,
                SetupStep::Register,
                SetupStep::Reconnect,
                SetupStep::Open,
            ]
            .into_iter()
            .find(|step| step.id() == case["step"].as_str().unwrap())
            .unwrap();
            assert_eq!(step.label(), case["label"].as_str().unwrap());
            assert_eq!(step.detail(), case["detail"].as_str().unwrap());
        }
        let labels = &fixture["team_and_work_labels"];
        for (key, value) in [
            ("add_an_open_terminal", ADD_AN_OPEN_TERMINAL),
            ("add_to_board", ADD_TO_BOARD),
            ("no_agents", NO_AGENTS),
            ("start_an_agent_terminal", START_AN_AGENT_TERMINAL),
            ("show_all", SHOW_ALL),
            ("show_all_in_conversation", SHOW_ALL_IN_CONVERSATION),
            ("goal_pill", GOAL_PILL),
            ("waits_for_writer", WAITS_FOR_WRITER),
            ("dismiss", DISMISS),
            ("reply", REPLY),
            ("review", REVIEW),
            ("review_task", REVIEW_TASK),
            ("approve_task", APPROVE_TASK),
            ("follow_up_task", FOLLOW_UP_TASK),
            ("reconnect_participant", RECONNECT_PARTICIPANT),
            ("open_terminal", OPEN_TERMINAL),
            ("reconnect", RECONNECT),
            ("blocked_pill", BLOCKED_PILL),
            ("interrupted_pill", INTERRUPTED_PILL),
            ("review_recovery", REVIEW_RECOVERY),
            ("confirm_terminal_stopped", CONFIRM_TERMINAL_STOPPED),
            ("claim_next", CLAIM_NEXT),
            ("team_refreshing", TEAM_REFRESHING),
            ("team_refreshed", TEAM_REFRESHED),
            ("agent_reconnected", AGENT_RECONNECTED),
            ("agent_changed", AGENT_CHANGED),
            ("claim_gone", CLAIM_GONE),
            ("redispatch_reconnected", REDISPATCH_RECONNECTED),
            ("goal_agents_changed", GOAL_AGENTS_CHANGED),
            ("claim_offline", CLAIM_OFFLINE),
            ("claim_managed_busy", CLAIM_MANAGED_BUSY),
            ("availability_changed", AVAILABILITY_CHANGED),
            ("unexpected_agent_list", UNEXPECTED_AGENT_LIST),
            ("loading_agents", LOADING_AGENTS),
            ("dispatch_description", DISPATCH_DESCRIPTION),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        for case in cases("show_tasks_for") {
            assert_eq!(show_tasks_for(&name(&case)), text(&case));
        }
        for case in cases("showing_tasks_for") {
            assert_eq!(showing_tasks_for(&name(&case)), text(&case));
        }
        for case in cases("show_all_needs") {
            let count = case["count"].as_u64().unwrap() as usize;
            assert_eq!(show_all_needs(count), text(&case));
        }
        for case in cases("card_label") {
            let label = card_label(
                &name(&case),
                case["state"].as_str().unwrap(),
                case["identity"].as_str().unwrap(),
            );
            assert_eq!(label, text(&case));
        }
        for case in cases("after_task") {
            let number = case["number"].as_u64().unwrap() as usize;
            assert_eq!(after_task(number), text(&case));
        }
        for case in cases("work_meta") {
            assert_eq!(work_meta(&name(&case), at(&case), now), text(&case));
        }
        for case in cases("done_meta") {
            assert_eq!(done_meta(&name(&case), at(&case), now), text(&case));
        }
        for case in cases("blocked_detail") {
            let result = case["result"].as_str().unwrap();
            assert_eq!(blocked_detail(at(&case), now, result), text(&case));
        }
        for case in cases("asks_detail") {
            let message = case["message"].as_str().unwrap();
            assert_eq!(asks_detail(message, at(&case), now), text(&case));
        }
        for case in cases("live_line") {
            assert_eq!(
                live_line(case["last_line"].as_str()),
                optional_text(&case, "text"),
                "{case}"
            );
        }
        for case in cases("screen_line") {
            assert_eq!(
                screen_line(case["last_line"].as_str()),
                optional_text(&case, "text"),
                "{case}"
            );
        }
        for case in cases("approve_revision") {
            assert_eq!(
                approve_revision(case["revision"].as_u64().unwrap()),
                text(&case)
            );
        }
        assert_eq!(
            ANOTHER_WORKSPACE_USES_IT,
            fixture["another_workspace_uses_it"].as_str().unwrap()
        );
        for case in cases("worktrees_kept") {
            let kept: Vec<crate::agent_team::KeptWorktree> = get(&case["kept"]);
            assert_eq!(worktrees_kept(&kept), optional_text(&case, "text"));
        }
        for case in cases("message_sent") {
            assert_eq!(message_sent(case["to"].as_str().unwrap()), text(&case));
        }
        for case in cases("board_refresh_failed") {
            assert_eq!(
                board_refresh_failed(case["error"].as_str().unwrap()),
                text(&case)
            );
        }
        for case in cases("worktrees_read_failed") {
            assert_eq!(
                worktrees_read_failed(case["error"].as_str().unwrap()),
                text(&case)
            );
        }
        for case in cases("team_refresh_failed") {
            let error = case["error"].as_str().unwrap();
            assert_eq!(team_refresh_failed(error), text(&case));
        }
        for case in cases("recovery_detail") {
            let detail = recovery_detail(
                case["interrupted"].as_bool().unwrap(),
                case["goal"].as_str().unwrap(),
                case["writer_hold"].as_bool().unwrap(),
            );
            assert_eq!(detail, text(&case));
        }
        for case in cases("reconnect_detail") {
            let count = case["assignments"].as_u64().unwrap() as usize;
            assert_eq!(reconnect_detail(count), text(&case));
        }
    }

    #[test]
    fn the_conversation_copy_fixture_matches() {
        let fixture = fixture();
        let cases = |section: &str| fixture[section].as_array().unwrap().clone();
        let labels = &fixture["conversation_labels"];
        for (key, value) in [
            ("filter_all", FILTER_ALL),
            ("filter_messages", FILTER_MESSAGES),
            ("filter_results", FILTER_RESULTS),
            ("agent_picker", AGENT_PICKER),
            ("everyone", EVERYONE),
            ("compose_placeholder", COMPOSE_PLACEHOLDER),
            ("send_message", SEND_MESSAGE),
            ("details", DETAILS),
            ("follow_up_task", FOLLOW_UP_TASK),
            ("copy_brief", COPY_BRIEF),
            ("check_for_new_events", CHECK_FOR_NEW_EVENTS),
            ("empty", CONVERSATION_EMPTY),
            ("loading", CONVERSATION_LOADING),
            ("gap", CONVERSATION_GAP),
            ("no_match", CONVERSATION_NO_MATCH),
            ("show_everything", CONVERSATION_SHOW_EVERYTHING),
            ("compose_label", COMPOSE_LABEL),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        for case in cases("event_line") {
            let line = event_line(
                case["at_ms"].as_u64().unwrap(),
                case["text_in"].as_str().unwrap(),
                case["utc_offset_minutes"].as_i64().unwrap() as i32,
            );
            assert_eq!(line, text(&case));
        }
        for case in cases("message_text") {
            let message = case["message"].as_str().unwrap();
            assert_eq!(message_text(message), text(&case));
        }
        for case in cases("fold_toggle") {
            let more = case["more"].as_u64().unwrap() as usize;
            let open = case["open"].as_bool().unwrap();
            assert_eq!(fold_toggle(more, open), text(&case));
        }
        for case in cases("compose_address") {
            let expected = case["to"]
                .as_str()
                .map(|to| (to, case["text"].as_str().unwrap()));
            assert_eq!(
                compose_address(case["draft"].as_str().unwrap()),
                expected,
                "{case}"
            );
        }
        for case in cases("bare_mention") {
            assert_eq!(
                bare_mention(case["draft"].as_str().unwrap()),
                optional_text(&case, "text"),
                "{case}"
            );
        }
        assert_eq!(
            START_IN_PROGRESS,
            fixture["start_in_progress"].as_str().unwrap()
        );
        assert_eq!(
            SEND_IN_PROGRESS,
            fixture["send_in_progress"].as_str().unwrap()
        );
        for case in cases("unknown_agent") {
            let name = case["name"].as_str().unwrap();
            assert_eq!(unknown_agent(name), text(&case));
        }
        for case in cases("agent_picker_label") {
            assert_eq!(agent_picker_label(case["agent"].as_str()), text(&case));
        }
        for case in cases("result_card") {
            let outcome: Outcome = serde_json::from_value(case["outcome"].clone()).unwrap();
            let name = case["name"].as_str().unwrap();
            let goal = case["goal"].as_str().unwrap();
            assert_eq!(result_card_label(outcome, name, goal), case["label"]);
            assert_eq!(result_owner(outcome, name), case["owner"]);
        }
    }

    #[test]
    fn the_drawer_copy_fixture_matches() {
        use crate::agent_bus::ApprovalMode;
        let fixture = fixture();
        let now = fixture["now_ms"].as_u64().unwrap();
        let cases = |section: &str| fixture[section].as_array().unwrap().clone();
        let name = |case: &Value| case["name"].as_str().unwrap().to_string();
        let labels = &fixture["drawer_labels"];
        for (key, value) in [
            ("close", CLOSE),
            ("done_when", DONE_WHEN),
            ("artifacts", ARTIFACTS),
            ("no_artifacts", NO_ARTIFACTS),
            ("cancel_task", CANCEL_TASK),
            ("redispatch", REDISPATCH),
            ("reject_task", REJECT_TASK),
            ("approve_task", APPROVE_TASK),
            ("claim_next", CLAIM_NEXT),
            ("report_result", REPORT_RESULT),
            ("follow_up_task", FOLLOW_UP_TASK),
            ("confirm_cancellation", CONFIRM_CANCELLATION),
            ("offline_assignment", OFFLINE_ASSIGNMENT),
            ("history", HISTORY),
            ("back_to_plan", BACK_TO_PLAN),
            ("send_back", SEND_BACK),
            ("open_terminal", OPEN_TERMINAL),
            ("reconnect", RECONNECT),
            ("more_actions", MORE_ACTIONS),
            ("make_orchestrator", MAKE_ORCHESTRATOR),
            ("pause_nudges", PAUSE_NUDGES),
            ("resume_nudges", RESUME_NUDGES),
            ("copy_brief", COPY_BRIEF),
            ("remove_from_board", REMOVE_FROM_BOARD),
            ("keep", KEEP),
            ("remove_blocked_by_goal", REMOVE_BLOCKED_BY_GOAL),
            ("remove_blocked_by_tasks", REMOVE_BLOCKED_BY_TASKS),
            ("agent_no_tasks", AGENT_NO_TASKS),
            ("section_terminal", SECTION_TERMINAL),
            ("section_tasks", SECTION_TASKS),
            ("section_thread", SECTION_THREAD),
            ("tail_empty", TAIL_EMPTY),
            ("tail_loading", TAIL_LOADING),
            ("send_message", SEND_MESSAGE),
            ("policy_title", POLICY_TITLE),
            ("cancel", CANCEL),
            ("save_approval_mode", SAVE_APPROVAL_MODE),
            ("refresh_board", REFRESH_BOARD),
            ("back_to_terminals", BACK_TO_TERMINALS),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        let table: Vec<String> = get(&labels["goal_table"]);
        assert_eq!(table, GOAL_TABLE);
        assert_eq!(
            GOAL_MARK_COLUMN,
            fixture["goal_mark_column"].as_str().unwrap()
        );
        for case in cases("task_pill") {
            let pill = if let Some(stage_id) = case["stage"].as_str() {
                TaskPill::for_stage(stage(stage_id))
            } else if let Some(outcome) = case.get("outcome") {
                TaskPill::for_outcome(get(outcome))
            } else {
                TaskPill::Cancelled
            };
            assert_eq!(pill.label(), text(&case), "{case}");
            assert_eq!(pill.tone(), tone(case["tone"].as_str().unwrap()), "{case}");
        }
        for case in cases("task_drawer_meta") {
            let task: Task = get(&case["task"]);
            assert_eq!(task_drawer_meta(&task, now), text(&case));
        }
        for case in cases("offline_note") {
            assert_eq!(offline_note(&name(&case)), text(&case));
        }
        for case in cases("goal_pill") {
            let plan = plan_from(&case["plan"]).unwrap();
            assert_eq!(goal_pill(&plan), text(&case));
        }
        for case in cases("mark_label") {
            assert_eq!(mark(case["mark"].as_str().unwrap()).label(), text(&case));
        }
        for case in cases("remove_agent") {
            assert_eq!(remove_agent(&name(&case)), text(&case));
        }
        for case in cases("remove_question") {
            assert_eq!(remove_question(&name(&case)), text(&case));
        }
        for case in cases("tail_failed") {
            assert_eq!(tail_failed(case["error"].as_str().unwrap()), text(&case));
        }
        for case in cases("tail_offline") {
            assert_eq!(tail_offline(&name(&case)), text(&case));
        }
        for case in cases("drawer_task_line") {
            let pill = [TaskPill::InProgress, TaskPill::Queued, TaskPill::Done]
                .into_iter()
                .find(|pill| pill.label() == case["pill"].as_str().unwrap())
                .unwrap();
            let goal = case["goal"].as_str().unwrap();
            assert_eq!(drawer_task_line(pill, goal), text(&case));
        }
        for case in cases("thread_empty") {
            assert_eq!(thread_empty(&name(&case)), text(&case));
        }
        for case in cases("thread_placeholder") {
            assert_eq!(thread_placeholder(&name(&case)), text(&case));
        }
        for case in cases("agent_drawer_identity") {
            let participant: Participant = get(&case["participant"]);
            assert_eq!(agent_drawer_identity(&participant, now), text(&case));
        }
        for case in cases("terminal_tail") {
            let rows: Vec<String> = get(&case["rows"]);
            let expected: Vec<String> = get(&case["tail"]);
            assert_eq!(terminal_tail(&rows), expected, "{case}");
        }
        for case in cases("policy_chip") {
            let mode: ApprovalMode = get(&case["mode"]);
            assert_eq!(policy_chip(mode), text(&case));
        }
        for case in cases("policy_description") {
            let mode: ApprovalMode = get(&case["mode"]);
            assert_eq!(policy_description(mode), text(&case));
        }
    }

    fn participant(name: &str) -> Participant {
        serde_json::from_value(json!({
            "name": name,
            "pane": "00000000-0000-0000-0000-000000000001",
            "online": true
        }))
        .unwrap()
    }

    fn finished(sequence: u64, name: &str, outcome: Outcome) -> Event {
        Event {
            sequence,
            at_ms: 0,
            kind: EventKind::TaskFinished {
                name: name.into(),
                task: uuid::Uuid::nil(),
                outcome,
                result: String::new(),
            },
        }
    }

    #[test]
    fn the_first_run_copy_fixture_matches() {
        let fixture = fixture();
        let first_run = &fixture["first_run"];
        assert_eq!(first_run["title"].as_str(), Some(FIRST_RUN_TITLE));
        assert_eq!(first_run["body"].as_str(), Some(FIRST_RUN_BODY));
        let steps: Vec<String> = get(&first_run["steps"]);
        assert_eq!(
            (1..=FIRST_RUN_STEPS.len())
                .map(first_run_step)
                .collect::<Vec<_>>(),
            steps
        );
        assert_eq!(
            first_run["start"].as_str(),
            Some(crate::agent_team::START_A_TEAM)
        );
        assert_eq!(first_run["already"].as_str(), Some(FIRST_RUN_ALREADY));
        assert_eq!(
            first_run["add_terminal"].as_str(),
            Some(ADD_AN_OPEN_TERMINAL)
        );
    }

    #[test]
    fn card_state_prefers_offline_then_approval_error_blocked_thinking_idle() {
        use crate::AgentState::{Error, Thinking, WaitingForApproval};
        let board = Board::default();
        let blocked = [finished(1, "a", Outcome::Blocked)];
        let mut p = participant("a");
        p.online = false;
        p.agent_state = Some(Error);
        assert_eq!(card_state(&p, &board, &blocked).label, "Offline");
        p.online = true;
        p.agent_state = Some(WaitingForApproval);
        let state = card_state(&p, &board, &blocked);
        assert_eq!((state.label, state.tone), ("Needs approval", Tone::Waiting));
        p.agent_state = Some(Error);
        let state = card_state(&p, &board, &blocked);
        assert_eq!((state.label, state.tone), ("Error", Tone::Bad));
        p.agent_state = Some(Thinking);
        let state = card_state(&p, &board, &blocked);
        assert_eq!((state.label, state.tone), ("Blocked", Tone::Bad));
        let state = card_state(&p, &board, &[]);
        assert_eq!((state.label, state.tone), ("Thinking", Tone::Working));
        p.agent_state = None;
        let state = card_state(&p, &board, &[]);
        assert_eq!((state.label, state.tone), ("Idle", Tone::Muted));
    }

    #[test]
    fn blocked_clears_once_the_agent_claims_again() {
        let board = Board::default();
        let p = participant("a");
        let claim = Event {
            sequence: 2,
            at_ms: 0,
            kind: EventKind::TaskClaimed {
                name: "a".into(),
                task: uuid::Uuid::nil(),
            },
        };
        let timeline = [finished(1, "a", Outcome::Blocked)];
        assert_eq!(card_state(&p, &board, &timeline).label, "Blocked");
        let timeline = [finished(1, "a", Outcome::Blocked), claim];
        assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
        // Another agent's block is not this agent's.
        let timeline = [finished(1, "b", Outcome::Blocked)];
        assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
        // A claimed task on the board also clears a block the timeline lost track of.
        let mut board = Board::default();
        board.tasks.push(
            serde_json::from_value(json!({
                "id": "00000000-0000-0000-0000-000000000002",
                "from": "lead", "to": "a", "goal": "g", "done_when": "d",
                "artifacts": [], "claimed": true
            }))
            .unwrap(),
        );
        let timeline = [finished(1, "a", Outcome::Blocked)];
        assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
    }

    #[test]
    fn routine_events_fold_and_results_messages_and_briefs_never_do() {
        let never: [EventKind; 4] = [
            EventKind::TaskFinished {
                name: "a".into(),
                task: uuid::Uuid::nil(),
                outcome: Outcome::Completed,
                result: String::new(),
            },
            EventKind::Message {
                from: "a".into(),
                to: "b".into(),
                text: "hi".into(),
            },
            EventKind::BriefUndelivered {
                name: "a".into(),
                brief: String::new(),
            },
            EventKind::AgentRequestDeclined {
                request: uuid::Uuid::nil(),
                role: "Reviewer".into(),
            },
        ];
        for kind in never {
            assert!(!is_routine(&kind), "{kind:?}");
        }
        assert!(!is_routine(&EventKind::Unknown));
        assert!(is_routine(&EventKind::ParticipantLeft { name: "a".into() }));
    }

    #[test]
    fn old_boards_without_times_load_with_zero_and_none() {
        let board: Board = serde_json::from_value(json!({
            "orchestrator": "lead",
            "participants": [{
                "name": "lead",
                "pane": "00000000-0000-0000-0000-000000000001",
                "online": true
            }],
            "mode": "require_approval",
            "proposals": [],
            "tasks": [{
                "id": "00000000-0000-0000-0000-000000000002",
                "from": "lead", "to": "lead", "goal": "g", "done_when": "d",
                "artifacts": [], "claimed": false
            }],
            "recent": [{"sequence": 1, "kind": "participant_left", "name": "lead"}]
        }))
        .unwrap();
        assert_eq!(board.recent[0].at_ms, 0);
        assert_eq!(board.tasks[0].created_at_ms, 0);
        assert_eq!(board.tasks[0].claimed_at_ms, None);
        assert_eq!(board.participants[0].agent_state, None);
        assert_eq!(board.participants[0].last_line, None);
    }
}
