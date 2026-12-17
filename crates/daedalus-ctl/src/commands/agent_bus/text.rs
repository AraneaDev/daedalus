//! Short human-readable output for the agent short forms.

use daedalus_proto::agent_bus::{
    Board, EventKind, EventPage, Participant, TEAM, Task, agent_client_label,
};
use daedalus_proto::agent_plan::{Claim, TaskAccess};
use daedalus_proto::agent_team::{
    Reply, TeamShape, WorktreeStatus, request_title, worktree_detail,
};
use daedalus_proto::board_copy;
use std::fmt::Write;

pub(super) const FINISH_HINT: &str =
    "When finished, run: dae done \"SUMMARY\" (or dae blocked \"WHY\")";
pub(super) const NO_TASK: &str = "No task is ready. Run: dae next --wait 60";

/// "12s", "5m" or "3h": the size of a gap, in the largest whole unit.
fn span(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h", seconds / 3600),
    }
}

fn label(member: &Participant) -> String {
    let client = agent_client_label(member.client.as_deref().unwrap_or_default());
    match member.model.as_deref() {
        Some(model) => format!("{client} · {model}"),
        None => format!("{client} · model unknown"),
    }
}

/// What a team gave this agent: its role, its branch and whether its approval prompts are off.
fn team_details(member: &Participant) -> String {
    let mut details = String::new();
    if let Some(role) = &member.role {
        let _ = write!(details, "  role {role}");
    }
    if let Some(branch) = &member.branch {
        let _ = write!(details, "  branch {branch}");
    }
    if member.auto_approve {
        details.push_str("  auto-approve");
    }
    details
}

pub(super) fn team(participants: &[Participant], now_ms: u64) -> String {
    if participants.is_empty() {
        return "Nobody has joined the board yet. Run: dae join NAME".into();
    }
    let rows: Vec<_> = participants
        .iter()
        .map(|member| {
            let active = match member.last_output_at {
                Some(at) => format!("active {} ago", span(now_ms.saturating_sub(at))),
                None => "activity unknown".into(),
            };
            (
                member.name.as_str(),
                label(member),
                if member.online { "online" } else { "offline" },
                active,
                if member.nudges { "on" } else { "off" },
                team_details(member),
            )
        })
        .collect();
    let name_width = rows
        .iter()
        .map(|row| row.0.chars().count())
        .max()
        .unwrap_or(0);
    let label_width = rows
        .iter()
        .map(|row| row.1.chars().count())
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(name, label, state, active, nudges, details)| {
            format!(
                "{name:<name_width$}  {label:<label_width$}  {state}  {active}  nudges {nudges}{details}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn direct_task(task: &Task) -> String {
    let mut out = format!(
        "Task {} from {}: {}\nDone when: {}",
        &task.id.to_string()[..8],
        task.from,
        task.goal,
        task.done_when
    );
    if !task.artifacts.is_empty() {
        let _ = write!(out, "\nArtifacts: {}", task.artifacts.join(", "));
    }
    let _ = write!(out, "\n{FINISH_HINT}");
    out
}

pub(super) fn plan_claim(claim: &Claim) -> String {
    let task = &claim.task;
    let access = match task.access {
        TaskAccess::Read => "read",
        TaskAccess::Write => "write",
    };
    let mut out = format!(
        "Plan task {}: {}\nDone when: {}\nAccess: {access}",
        task.id, task.goal, task.done_when
    );
    if !task.expected_outputs.is_empty() {
        let _ = write!(
            out,
            "\nExpected outputs: {}",
            task.expected_outputs.join(", ")
        );
    }
    for handoff in &claim.prerequisites {
        let _ = write!(
            out,
            "\nFrom {}: {}",
            handoff.task_id, handoff.result.summary
        );
    }
    let _ = write!(out, "\n{FINISH_HINT}");
    out
}

pub(super) fn inbox(tasks: &[Task], messages: &EventPage, unread: Option<u64>) -> String {
    let mut lines = Vec::new();
    if messages.gap {
        lines.push(
            "Some workspace events are no longer available. Inbox history may be incomplete."
                .into(),
        );
    }
    for task in tasks {
        let state = if task.claimed { "claimed" } else { "queued" };
        lines.push(format!("Task ({state}) from {}: {}", task.from, task.goal));
    }
    let texts = messages
        .events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Message { from, to, text } if to == TEAM => {
                Some(format!("{from} → {}: {text}", board_copy::party(to)))
            }
            EventKind::Message { from, text, .. } => Some(format!("{from}: {text}")),
            _ => None,
        });
    lines.extend(texts);
    if lines.is_empty() {
        return "No new messages.".into();
    }
    if let Some(unread) = unread.filter(|unread| *unread > 0) {
        lines.push(format!("{unread} more unread. Run: dae inbox"));
    }
    lines.join("\n")
}

/// One line per agent a start tried to open.
pub(super) fn started(reply: &Reply) -> String {
    let Reply::Started {
        outcomes,
        goal_error,
        team_error,
        ..
    } = reply
    else {
        return String::new();
    };
    let mut lines: Vec<String> = outcomes
        .iter()
        .map(|outcome| match &outcome.error {
            Some(reason) => format!("{}  failed  {reason}", outcome.spec.name),
            None => format!("{}  started", outcome.spec.name),
        })
        .collect();
    if let Some(error) = team_error {
        lines.push(error.clone());
    }
    if let Some(error) = goal_error {
        lines.push(format!("The goal was not sent  {error}"));
    }
    lines.join("\n")
}

pub(super) fn stopped(reply: &Reply) -> String {
    let Reply::Stopped { outcomes } = reply else {
        return String::new();
    };
    outcomes
        .iter()
        .map(|outcome| match &outcome.kept_on_board {
            Some(reason) => format!("{}  kept on the board  {reason}", outcome.name),
            None => format!("{}  stopped", outcome.name),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn removed(reply: &Reply) -> String {
    let Reply::Removed { removed, kept } = reply else {
        return String::new();
    };
    let lines: Vec<String> = removed
        .iter()
        .map(|path| format!("{}  removed", path.display()))
        .chain(
            kept.iter()
                .map(|kept| format!("{}  kept  {}", kept.path.display(), kept.reason)),
        )
        .collect();
    if lines.is_empty() {
        "No worktrees were removed.".into()
    } else {
        lines.join("\n")
    }
}

pub(super) fn worktrees(worktrees: &[WorktreeStatus]) -> String {
    if worktrees.is_empty() {
        return "This workspace has no team worktrees.".into();
    }
    worktrees
        .iter()
        .map(|status| format!("{}  {}", status.path.display(), worktree_detail(status)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each waiting request with its ID, headline and reason.
pub(super) fn requests(board: &Board) -> String {
    let (Some(team), false) = (&board.team, board.agent_requests.is_empty()) else {
        return "No requests for agents are waiting.".into();
    };
    board
        .agent_requests
        .iter()
        .enumerate()
        .map(|(position, request)| {
            let mut out = format!("{}  {}", request.id, request_title(request, team, position));
            if !request.reason.trim().is_empty() {
                let _ = write!(out, "\n  Reason: {}", request.reason);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn shape_line(shape: &TeamShape) -> String {
    let roles: Vec<String> = shape
        .rows
        .iter()
        .map(|row| {
            let mut role = format!("{} x{} ({}", row.role, row.count, row.client.label());
            if let Some(model) = &row.model {
                let _ = write!(role, " · {model}");
            }
            if row.orchestrator {
                role.push_str(", lead");
            }
            role.push(')');
            role
        })
        .collect();
    format!("  {}: {}", shape.name, roles.join(", "))
}

pub(super) fn shapes(builtin: &[TeamShape], saved: &[TeamShape]) -> String {
    let mut lines = vec!["Built in".to_owned()];
    lines.extend(builtin.iter().map(shape_line));
    lines.push("Saved".to_owned());
    if saved.is_empty() {
        lines.push("  None yet".into());
    } else {
        lines.extend(saved.iter().map(shape_line));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_reports_a_gap_even_without_retained_matches() {
        let messages = EventPage {
            cursor: 600,
            gap: true,
            events: Vec::new(),
        };
        assert_eq!(
            inbox(&[], &messages, None),
            "Some workspace events are no longer available. Inbox history may be incomplete."
        );
    }
}
