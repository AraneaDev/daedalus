//! The task drawer: a task's status pill and goal, its route and age, "Done when",
//! "Artifacts", and the decision its stage allows in the fixed footer. A result opens in
//! the same drawer with its outcome.

use super::{append_brief_lines, append_wrapped, append_wrapped_as, brief_fields};
use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, Details, EditorKind, Rows, Stage, button,
    cancellation_blocker, control, label, result_event, retained_brief,
};
use crate::state::AppState;
use daedalus_proto::PaneRole;
use daedalus_proto::agent_bus::{Board, EventKind, Request, Task};
use daedalus_proto::board_copy::{self, TaskPill};
use uuid::Uuid;

/// What a task drawer shows: its header, its rows and its footer's decisions.
pub(in crate::agent_board) struct TaskDrawer {
    pub header: Vec<Cell>,
    pub rows: Rows,
    pub footer: Vec<Cell>,
}

/// The drawer header: the status pill when there is one, the title, then "Close".
fn header(pill: Option<TaskPill>, title: &str) -> Vec<Cell> {
    let mut cells: Vec<Cell> = pill
        .into_iter()
        .map(|pill| label(pill.label(), Appearance::StatePill(pill.tone())))
        .collect();
    cells.push(label(title, Appearance::DrawerTitle));
    cells.push(button(board_copy::CLOSE, Action::CloseDetails));
    cells
}

fn cancelled(panel: &AgentBoard, id: Uuid) -> bool {
    panel
        .timeline
        .iter()
        .chain(panel.snapshot.iter().flat_map(|board| &board.recent))
        .any(|event| matches!(event.kind, EventKind::TaskCancelled { task, .. } if task == id))
}

pub(in crate::agent_board) fn task_drawer(
    state: &AppState,
    panel: &AgentBoard,
    board: &Board,
    details: Details,
    width: usize,
    span: f32,
    scale: f32,
) -> TaskDrawer {
    let mut rows = Vec::new();
    let mut footer = Vec::new();
    let header = match details {
        Details::Result(sequence) => {
            result_rows(&mut rows, &mut footer, panel, sequence, span, scale)
        }
        Details::Cancel {
            task: id,
            redispatch,
            stage,
        } => {
            let title = if redispatch {
                "Cancel and redispatch"
            } else {
                board_copy::CANCEL_TASK
            };
            if let Some(task) = board.task(id) {
                append_brief_lines(&mut rows, brief_fields(task), None, span, scale);
            }
            if let Some(message) = cancellation_blocker(board, id, stage, redispatch) {
                append_wrapped_as(&mut rows, message, width, Appearance::Muted);
            } else {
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
                    footer.push(control(
                        board_copy::CONFIRM_CANCELLATION,
                        Action::CancelTask {
                            task: id,
                            redispatch,
                        },
                        Appearance::Primary,
                    ));
                }
            }
            header(None, title)
        }
        Details::Task(id) => match board.task(id) {
            Some(task) => {
                let stage = board.stage(id).unwrap_or(Stage::Queued);
                task_rows(
                    &mut rows, state, panel, board, task, stage, width, span, scale,
                );
                if !panel.needs_review && panel.pending.is_none() {
                    footer = task_footer(board, task, stage);
                }
                header(Some(TaskPill::for_stage(stage)), &task.goal)
            }
            None => {
                rows.push(vec![label(
                    "This task is no longer open.",
                    Appearance::Muted,
                )]);
                let retained = retained_brief(panel, id);
                let pill = cancelled(panel, id).then_some(TaskPill::Cancelled);
                header(
                    pill,
                    retained.map_or("Task details", |task| task.goal.as_str()),
                )
            }
        },
    };
    TaskDrawer {
        header,
        rows,
        footer,
    }
}

/// The task's route and age, "Done when", "Artifacts", the offline note and the way to
/// its agent's terminal.
#[allow(clippy::too_many_arguments)]
fn task_rows(
    rows: &mut Rows,
    state: &AppState,
    panel: &AgentBoard,
    board: &Board,
    task: &Task,
    stage: Stage,
    width: usize,
    span: f32,
    scale: f32,
) {
    rows.push(vec![label(
        board_copy::task_drawer_meta(task, panel.now_ms()),
        Appearance::BoardMeta,
    )]);
    if !board.participant_online(&task.to) {
        let note = if stage == Stage::Proposal {
            board_copy::offline_note(&task.to)
        } else {
            board_copy::OFFLINE_ASSIGNMENT.to_string()
        };
        append_wrapped_as(rows, &note, width, Appearance::Explanation);
    }
    rows.push(vec![label(board_copy::DONE_WHEN, Appearance::Section)]);
    append_brief_lines(rows, [task.done_when.clone()], None, span, scale);
    rows.push(vec![label(board_copy::ARTIFACTS, Appearance::Section)]);
    let artifacts = if task.artifacts.is_empty() {
        vec![board_copy::NO_ARTIFACTS.to_string()]
    } else {
        task.artifacts.clone()
    };
    append_brief_lines(rows, artifacts, None, span, scale);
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
        rows.push(vec![
            label("", Appearance::LabelSized),
            button(board_copy::OPEN_TERMINAL, Action::Focus(recipient.pane)),
        ]);
    }
}

/// The decisions a task's stage allows, the primary one last: a proposal is cancelled,
/// redispatched, rejected or approved; a queued task is cancelled, redispatched or
/// claimed; a claimed one is cancelled or its result reported.
fn task_footer(board: &Board, task: &Task, stage: Stage) -> Vec<Cell> {
    let id = task.id;
    let online = board.participant_online(&task.to);
    let mut footer = Vec::new();
    if board
        .orchestrator
        .as_ref()
        .is_some_and(|name| board.participant_online(name))
    {
        footer.push(button(
            board_copy::CANCEL_TASK,
            Action::ConfirmCancel {
                task: id,
                redispatch: false,
            },
        ));
        // Redispatching hands the task to someone else, which only makes sense while its
        // agent is away.
        if !online && stage != Stage::Claimed {
            footer.push(button(
                board_copy::REDISPATCH,
                Action::ConfirmCancel {
                    task: id,
                    redispatch: true,
                },
            ));
        }
    }
    match stage {
        Stage::Proposal => {
            footer.push(button(board_copy::REJECT_TASK, Action::Reject(id)));
            footer.push(control(
                board_copy::APPROVE_TASK,
                Action::Approve(id),
                Appearance::Approval,
            ));
        }
        Stage::Queued if online && !board.managed_busy.contains(&task.to) => {
            footer.push(control(
                board_copy::CLAIM_NEXT,
                Action::Request(Request::Claim {
                    name: task.to.clone(),
                }),
                Appearance::Primary,
            ));
        }
        Stage::Claimed if online => {
            footer.push(control(
                board_copy::REPORT_RESULT,
                Action::Edit(EditorKind::Finish {
                    name: task.to.clone(),
                    task: id,
                }),
                Appearance::Primary,
            ));
        }
        Stage::Queued | Stage::Claimed => {}
    }
    footer
}

fn result_rows(
    rows: &mut Rows,
    footer: &mut Vec<Cell>,
    panel: &AgentBoard,
    sequence: u64,
    span: f32,
    scale: f32,
) -> Vec<Cell> {
    let Some(EventKind::TaskFinished {
        name,
        task,
        outcome,
        result,
    }) = result_event(panel, sequence)
    else {
        rows.push(vec![label(
            "This result is no longer available.",
            Appearance::BriefLine,
        )]);
        return header(None, "Result details");
    };
    rows.push(vec![label(
        board_copy::result_owner(*outcome, name),
        Appearance::Section,
    )]);
    let brief = retained_brief(panel, *task);
    let fields = brief.map_or_else(
        || vec![format!("Task {task}")],
        |task| brief_fields(task).into(),
    );
    append_brief_lines(rows, fields, Some(result), span, scale);
    footer.push(control(
        board_copy::FOLLOW_UP_TASK,
        Action::FollowUp(sequence),
        Appearance::Primary,
    ));
    header(
        Some(TaskPill::for_outcome(*outcome)),
        brief.map_or("Result details", |task| task.goal.as_str()),
    )
}
