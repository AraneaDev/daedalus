use super::{append_brief_lines, append_wrapped, append_wrapped_as, brief_fields};
use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, Details, EditorKind, Rows, Stage, button,
    cancellation_blocker, control, label, result_event, retained_brief,
};
use crate::state::AppState;
use daedalus_proto::PaneRole;
use daedalus_proto::agent_bus::{Board, EventKind, Task};
use uuid::Uuid;

pub(in crate::agent_board) fn details_header(details: Details, board: &Board) -> Vec<Cell> {
    let title = match details {
        Details::Result(_) => "Result details",
        // The task's goal says which task this is; the generic title is the fallback once
        // the task is gone.
        Details::Task(id) => board
            .task(id)
            .map_or("Task details", |task| task.goal.as_str()),
        Details::Cancel {
            redispatch: true, ..
        } => "Cancel and redispatch",
        Details::Cancel {
            redispatch: false, ..
        } => "Cancel task",
    };
    vec![
        label(title, Appearance::Section),
        button("Close", Action::CloseDetails),
    ]
}

pub(in crate::agent_board) fn details_rows(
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
        Details::Result(sequence) => result_detail_rows(&mut rows, panel, sequence, span, scale),
        Details::Task(id) | Details::Cancel { task: id, .. } => {
            if let Some(task) = board.task(id) {
                append_brief_lines(&mut rows, brief_fields(task), None, span, scale);
                if let Details::Cancel {
                    redispatch,
                    stage: expected,
                    ..
                } = details
                {
                    cancel_detail_rows(&mut rows, panel, board, id, expected, redispatch, width);
                } else {
                    task_detail_rows(&mut rows, state, panel, board, task, id, width);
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

fn result_detail_rows(rows: &mut Rows, panel: &AgentBoard, sequence: u64, span: f32, scale: f32) {
    if let Some(EventKind::TaskFinished {
        name,
        task,
        outcome,
        result,
    }) = result_event(panel, sequence)
    {
        rows.push(vec![label(
            format!("{} · {name}", outcome.label()),
            Appearance::Section,
        )]);
        let fields = retained_brief(panel, *task).map_or_else(
            || vec![format!("Task {task}")],
            |task| brief_fields(task).into(),
        );
        append_brief_lines(rows, fields, Some(result), span, scale);
        rows.push(vec![button("Create follow-up", Action::FollowUp(sequence))]);
    } else {
        rows.push(vec![label(
            "This result is no longer available.",
            Appearance::BriefLine,
        )]);
    }
}

fn cancel_detail_rows(
    rows: &mut Rows,
    panel: &AgentBoard,
    board: &Board,
    id: Uuid,
    expected: Stage,
    redispatch: bool,
    width: usize,
) {
    if let Some(message) = cancellation_blocker(board, id, expected, redispatch) {
        append_wrapped_as(rows, message, width, Appearance::Muted);
        return;
    }
    append_wrapped(
        rows,
        "Cancellation releases the assignment. The terminal process can continue.",
        width,
    );
    if redispatch {
        append_wrapped(
            rows,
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
}

fn task_detail_rows(
    rows: &mut Rows,
    state: &AppState,
    panel: &AgentBoard,
    board: &Board,
    task: &Task,
    id: Uuid,
    width: usize,
) {
    if !board.participant_online(&task.to) {
        append_wrapped_as(
            rows,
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
        return;
    }
    if board.proposals.iter().any(|proposal| proposal.id == id) {
        rows.push(vec![
            control("Approve task", Action::Approve(id), Appearance::Approval),
            button("Reject task", Action::Reject(id)),
        ]);
    } else if task.claimed && board.participant_online(&task.to) {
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
        .is_some_and(|name| board.participant_online(name))
    {
        rows.push(vec![button(
            "Cancel task",
            Action::ConfirmCancel {
                task: id,
                redispatch: false,
            },
        )]);
        if !board.participant_online(&task.to) {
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
