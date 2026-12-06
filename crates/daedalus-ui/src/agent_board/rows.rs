//! View-model row builders for the Agent Board tabs, plus the helpers they share.

mod activity;
mod details;
mod editor;
mod inbox;
mod participants;
mod tasks;

pub(super) use activity::{activity_rows, event_participants};
pub(super) use details::{details_header, details_rows};
pub(super) use editor::editor_rows;
pub(super) use inbox::{inbox_compose, inbox_header, inbox_openers, inbox_rows};
pub(super) use participants::{participant_heading, participant_refresh_rows, participants_rows};
pub(super) use tasks::task_rows;

use super::label_layout::{BOARD_LABEL_LAYOUT, board_label_width};
use super::{Appearance, Rows, label, outcome_label, policy_label};
use daedalus_proto::agent_bus::{EventKind, Task};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(in crate::agent_board) fn append_wrapped(rows: &mut Rows, text: &str, width: usize) {
    append_wrapped_as(rows, text, width, Appearance::Muted);
}

pub(in crate::agent_board) fn append_wrapped_as(
    rows: &mut Rows,
    text: &str,
    width: usize,
    appearance: Appearance,
) {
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

pub(in crate::agent_board) fn brief_fields(task: &Task) -> [String; 4] {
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

pub(in crate::agent_board) fn activity_label(event: &EventKind) -> String {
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

pub(in crate::agent_board) fn append_brief_lines(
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
