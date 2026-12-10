//! The Work region: three columns, Queued, In progress and Done, holding standalone tasks
//! and the active plan's tasks by stage.

use crate::agent_board::{
    Action, ActivityType, AgentBoard, Appearance, Cell, ConversationFilter, Details, PlanAction,
    PlanView, Rows, button, control, label, retained_brief,
};
use daedalus_proto::agent_bus::{Board, Event, EventKind, Outcome, Request};
use daedalus_proto::agent_plan::{Plan, PlanStatus, Task as PlanTask, TaskStatus};
use daedalus_proto::board_copy::{self, StageColumn, Tone};

/// How many results the Done column shows.
const DONE_SHOWN: usize = 20;

pub(super) fn outcome_tone(outcome: Outcome) -> Tone {
    match outcome {
        Outcome::Completed => Tone::Working,
        Outcome::Blocked => Tone::Bad,
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(text)
}

fn live_line(board: &Board, name: &str) -> Option<Cell> {
    let member = board
        .participants
        .iter()
        .find(|member| member.name == name && member.online)?;
    board_copy::live_line(member.last_line.as_deref()).map(|line| label(line, Appearance::LastLine))
}

fn plan_card(plan: &Plan, task: &PlanTask, meta: String) -> Vec<Cell> {
    vec![
        control(
            first_line(&task.spec.goal),
            Action::Plan(PlanAction::Open(PlanView::Task(
                plan.id,
                task.spec.id.clone(),
            ))),
            Appearance::Task { selected: false },
        ),
        label(meta, Appearance::BoardMeta),
        label(board_copy::GOAL_PILL, Appearance::Pill),
    ]
}

/// What a waiting plan task waits for: "after task 2" or "waits for a writer".
fn plan_note(plan: &Plan, task: &PlanTask) -> Option<String> {
    match task.status {
        TaskStatus::WaitingOnPrerequisites => {
            let waiting = task.spec.dependencies.iter().find_map(|dependency| {
                plan.tasks
                    .iter()
                    .position(|other| {
                        other.spec.id == *dependency && other.status != TaskStatus::Done
                    })
                    .or_else(|| {
                        plan.tasks
                            .iter()
                            .position(|other| other.spec.id == *dependency)
                    })
            })?;
            Some(board_copy::after_task(waiting + 1))
        }
        TaskStatus::WaitingForWriter => Some(board_copy::WAITS_FOR_WRITER.to_string()),
        _ => None,
    }
}

fn plan_goal<'a>(panel: &'a AgentBoard, plan: uuid::Uuid, task: &str) -> Option<&'a str> {
    let board = panel.plans.board.as_ref()?;
    board
        .active
        .iter()
        .chain(&board.history)
        .find(|candidate| candidate.id == plan)?
        .tasks
        .iter()
        .find(|candidate| candidate.spec.id == task)
        .map(|candidate| first_line(&candidate.spec.goal))
}

/// Each column's entries: a card, or the empty column's next step, or a closing link.
fn columns(
    panel: &AgentBoard,
    board: &Board,
    events: &[Event],
    plan: Option<&Plan>,
    now_ms: u64,
) -> [Rows; 3] {
    let wanted = |name: &str| {
        panel
            .work_filter
            .as_deref()
            .is_none_or(|filter| filter == name)
    };
    let selected = |id| matches!(panel.details, Some(Details::Task(task) | Details::Cancel { task, .. }) if task == id);
    let plan = plan.filter(|plan| plan.status == PlanStatus::Running);
    let plan_tasks = |statuses: &[TaskStatus]| -> Vec<(&Plan, &PlanTask)> {
        plan.into_iter()
            .flat_map(|plan| plan.tasks.iter().map(move |task| (plan, task)))
            .filter(|(_, task)| statuses.contains(&task.status) && wanted(&task.spec.assignee))
            .collect()
    };

    let mut queued: Rows = board
        .tasks
        .iter()
        .filter(|task| !task.claimed && wanted(&task.to))
        .map(|task| {
            vec![
                control(
                    first_line(&task.goal),
                    Action::TaskDetails(task.id),
                    Appearance::Task {
                        selected: selected(task.id),
                    },
                ),
                label(
                    board_copy::work_meta(&task.to, task.created_at_ms, now_ms),
                    Appearance::BoardMeta,
                ),
            ]
        })
        .collect();
    queued.extend(
        plan_tasks(&[
            TaskStatus::Ready,
            TaskStatus::WaitingForAssignee,
            TaskStatus::WaitingOnPrerequisites,
            TaskStatus::WaitingForWriter,
        ])
        .into_iter()
        .map(|(plan, task)| {
            let mut card = plan_card(
                plan,
                task,
                board_copy::work_meta(&task.spec.assignee, 0, now_ms),
            );
            card.extend(plan_note(plan, task).map(|note| label(note, Appearance::Muted)));
            card
        }),
    );

    let mut running: Rows = board
        .tasks
        .iter()
        .filter(|task| task.claimed && wanted(&task.to))
        .map(|task| {
            let mut card = vec![
                control(
                    first_line(&task.goal),
                    Action::TaskDetails(task.id),
                    Appearance::Task {
                        selected: selected(task.id),
                    },
                ),
                label(
                    board_copy::work_meta(&task.to, task.claimed_at_ms.unwrap_or(0), now_ms),
                    Appearance::BoardMeta,
                ),
            ];
            card.extend(live_line(board, &task.to));
            card
        })
        .collect();
    running.extend(
        plan_tasks(&[
            TaskStatus::Running,
            TaskStatus::Blocked,
            TaskStatus::Interrupted,
        ])
        .into_iter()
        .map(|(plan, task)| {
            let since = task
                .attempts
                .last()
                .map_or(0, |attempt| attempt.started_at_ms);
            let mut card = plan_card(
                plan,
                task,
                board_copy::work_meta(&task.spec.assignee, since, now_ms),
            );
            match task.status {
                TaskStatus::Blocked => card.push(label(
                    board_copy::BLOCKED_PILL,
                    Appearance::StatePill(Tone::Bad),
                )),
                TaskStatus::Interrupted => {
                    card.push(label(
                        board_copy::INTERRUPTED_PILL,
                        Appearance::StatePill(Tone::Waiting),
                    ));
                }
                _ => card.extend(live_line(board, &task.spec.assignee)),
            }
            card
        }),
    );

    let done: Rows = events
        .iter()
        .rev()
        .filter_map(|event| match &event.kind {
            EventKind::TaskFinished {
                name,
                task,
                outcome,
                result,
            } if wanted(name) => {
                let title = retained_brief(panel, *task)
                    .map_or_else(|| first_line(result), |brief| first_line(&brief.goal));
                Some(vec![
                    control(
                        title,
                        Action::ResultDetails(event.sequence),
                        Appearance::Task {
                            selected: panel.details == Some(Details::Result(event.sequence)),
                        },
                    ),
                    label(
                        board_copy::done_meta(name, event.at_ms, now_ms),
                        Appearance::BoardMeta,
                    ),
                    label(
                        outcome.label(),
                        Appearance::StatePill(outcome_tone(*outcome)),
                    ),
                ])
            }
            EventKind::PlanTaskReported {
                plan,
                task_id,
                assignee,
                outcome,
                ..
            } if wanted(assignee) => {
                let goal = plan_goal(panel, *plan, task_id);
                let title = (
                    goal.unwrap_or(task_id),
                    Appearance::Task { selected: false },
                );
                Some(vec![
                    match goal {
                        Some(_) => control(
                            title.0,
                            Action::Plan(PlanAction::Open(PlanView::Task(*plan, task_id.clone()))),
                            title.1,
                        ),
                        None => label(title.0, title.1),
                    },
                    label(
                        board_copy::done_meta(assignee, event.at_ms, now_ms),
                        Appearance::BoardMeta,
                    ),
                    label(board_copy::GOAL_PILL, Appearance::Pill),
                    label(
                        outcome.label(),
                        Appearance::StatePill(outcome_tone(*outcome)),
                    ),
                ])
            }
            _ => None,
        })
        .take(DONE_SHOWN)
        .collect();

    let dispatch = board.mode.submit_label();
    let column = |kind: StageColumn, mut cards: Rows| {
        let mut rows = vec![vec![label(
            board_copy::column_heading(kind, cards.len()),
            Appearance::ColumnHeading,
        )]];
        if cards.is_empty() {
            rows.push(vec![label(
                board_copy::column_empty(kind, dispatch),
                Appearance::Explanation,
            )]);
        } else {
            rows.append(&mut cards);
        }
        rows
    };
    let mut done_column = column(StageColumn::Done, done);
    if done_column.len() > 1 && !matches!(done_column[1][0].1, Appearance::Explanation) {
        done_column.push(vec![button(
            board_copy::SHOW_ALL_IN_CONVERSATION,
            Action::Conversation(ConversationFilter {
                kind: ActivityType::Results,
                agent: panel.work_filter.clone(),
            }),
        )]);
    }
    [
        column(StageColumn::Queued, queued),
        column(StageColumn::InProgress, running),
        done_column,
    ]
}

pub(in crate::agent_board) fn work_rows(
    panel: &AgentBoard,
    board: &Board,
    events: &[Event],
    plan: Option<&Plan>,
    now_ms: u64,
    side_by_side: bool,
) -> Rows {
    let mut rows = Vec::new();
    if let Some(name) = &panel.work_filter {
        rows.push(vec![
            label(board_copy::showing_tasks_for(name), Appearance::Muted),
            button(board_copy::SHOW_ALL, Action::FilterWork(None)),
        ]);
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
        if !member.online
            || !queued
            || occupied
            || panel
                .work_filter
                .as_ref()
                .is_some_and(|filter| *filter != member.name)
        {
            continue;
        }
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
                board_copy::CLAIM_NEXT,
                Action::Request(Request::Claim {
                    name: member.name.clone(),
                }),
            ),
        ]);
    }
    let columns = columns(panel, board, events, plan, now_ms);
    if side_by_side {
        let length = columns.iter().map(Vec::len).max().unwrap_or(0);
        rows.extend((0..length).map(|index| {
            columns
                .iter()
                .flat_map(|column| {
                    std::iter::once(label("", Appearance::ColumnBreak))
                        .chain(column.get(index).into_iter().flatten().cloned())
                })
                .collect()
        }));
    } else {
        rows.extend(columns.into_iter().flatten());
    }
    rows
}
