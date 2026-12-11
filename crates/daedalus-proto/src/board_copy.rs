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

mod conversation;
mod drawers;
mod rows;
mod setup;
#[cfg(test)]
mod tests;

pub use conversation::*;
pub use drawers::*;
pub use rows::*;
pub use setup::*;
