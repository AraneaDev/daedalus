//! Drawers: a task, a goal or an agent over the work and the conversation.

use super::*;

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
