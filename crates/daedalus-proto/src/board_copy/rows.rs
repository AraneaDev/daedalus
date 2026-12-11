//! The labels, buttons and status lines of the Team, Work and Needs you rows.

use super::*;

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

pub(super) fn first_line(text: &str) -> &str {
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
