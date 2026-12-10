//! Short human-readable output for the agent short forms.

use daedalus_proto::agent_bus::{EventKind, EventPage, Participant, Task, agent_client_label};
use daedalus_proto::agent_plan::{Claim, TaskAccess};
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
        .map(|(name, label, state, active, nudges)| {
            format!(
                "{name:<name_width$}  {label:<label_width$}  {state}  {active}  nudges {nudges}"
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
    for task in tasks {
        let state = if task.claimed { "claimed" } else { "queued" };
        lines.push(format!("Task ({state}) from {}: {}", task.from, task.goal));
    }
    let texts = messages
        .events
        .iter()
        .filter_map(|event| match &event.kind {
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
