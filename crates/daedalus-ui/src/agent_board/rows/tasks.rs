use crate::agent_board::{Action, AgentBoard, Appearance, Details, Rows, button, control, label};
use daedalus_proto::agent_bus::{Board, Request, Task};
use uuid::Uuid;

pub(in crate::agent_board) fn task_groups(
    board: &Board,
    filter: Option<&str>,
    selected: Option<Uuid>,
) -> [Rows; 2] {
    let matches_recipient = |task: &&Task| filter.is_none_or(|name| task.to == name);
    let stages: [(_, Vec<&Task>); 2] = [
        (
            "Queued",
            board
                .tasks
                .iter()
                .filter(|task| !task.claimed)
                .filter(matches_recipient)
                .collect(),
        ),
        (
            "In progress",
            board
                .tasks
                .iter()
                .filter(|task| task.claimed)
                .filter(matches_recipient)
                .collect(),
        ),
    ];
    stages.map(|(name, tasks)| {
        let mut rows = vec![vec![label(
            format!("{name} · {}", tasks.len()),
            Appearance::Section,
        )]];
        rows.extend(tasks.into_iter().map(|task| {
            vec![control(
                task.goal.lines().next().unwrap_or(&task.goal),
                Action::TaskDetails(task.id),
                Appearance::Task {
                    selected: selected == Some(task.id),
                },
            )]
        }));
        rows
    })
}

pub(in crate::agent_board) fn columns(lists: &[&Rows]) -> Rows {
    let length = lists.iter().map(|list| list.len()).max().unwrap_or(0);
    (0..length)
        .map(|index| {
            lists
                .iter()
                .flat_map(|list| {
                    list.get(index)
                        .cloned()
                        .unwrap_or_else(|| vec![label("", Appearance::Muted)])
                })
                .collect()
        })
        .collect()
}

pub(in crate::agent_board) fn task_rows(panel: &AgentBoard, board: &Board, wide: bool) -> Rows {
    let mut rows = Vec::new();
    if panel.work_filter.is_none()
        && board.proposals.is_empty()
        && board.tasks.is_empty()
        && !board
            .orchestrator
            .as_deref()
            .is_some_and(|name| board.participant_online(name))
    {
        return rows;
    }
    // Pending approvals are a jump to the decisions above, so they sit on the heading.
    let mut heading = vec![label("Standalone tasks", Appearance::Section)];
    if !board.proposals.is_empty() {
        heading.push(button(
            format!("Needs approval · {}", board.proposals.len()),
            Action::FocusApprovals,
        ));
    }
    rows.push(heading);
    if !board.participants.is_empty() {
        let current = panel.work_filter.as_deref().unwrap_or("All participants");
        rows.push(vec![control(
            format!("Standalone tasks for · {current}"),
            Action::TaskFilter,
            Appearance::Input,
        )]);
        if panel.task_filter_open {
            for name in std::iter::once(None)
                .chain(board.participants.iter().map(|member| Some(&member.name)))
            {
                let text = name.map(String::as_str).unwrap_or("All participants");
                let appearance = if panel.work_filter.as_ref() == name {
                    Appearance::Selected
                } else {
                    Appearance::Button
                };
                rows.push(vec![control(
                    text,
                    Action::FilterWork(name.cloned()),
                    appearance,
                )]);
            }
        }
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
        if member.online
            && queued
            && !occupied
            && panel
                .work_filter
                .as_ref()
                .is_none_or(|filter| *filter == member.name)
        {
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
                    "Claim next",
                    Action::Request(Request::Claim {
                        name: member.name.clone(),
                    }),
                ),
            ]);
        }
    }
    let selected = match panel.details {
        Some(Details::Task(id) | Details::Cancel { task: id, .. }) => Some(id),
        _ => None,
    };
    let groups = task_groups(board, panel.work_filter.as_deref(), selected);
    if groups.iter().all(|group| group.len() == 1) {
        rows.push(vec![label(
            panel.work_filter.as_ref().map_or_else(
                || "No standalone tasks yet.".to_string(),
                |name| format!("No standalone tasks for {name}."),
            ),
            Appearance::Muted,
        )]);
        // Empty states name the next step.
        rows.push(vec![label(
            if panel.work_filter.is_some() {
                "Choose All participants to see every task, or use Propose task to assign one."
            } else {
                "Use Propose task to assign work to a participant."
            },
            Appearance::Explanation,
        )]);
    } else if wide && groups.iter().all(|group| group.len() > 1) {
        rows.extend(columns(&[&groups[0], &groups[1]]));
    } else {
        // A stage with no tasks would only add an empty heading, or an empty column on wide
        // boards, so the stage that has tasks takes the full width.
        rows.extend(groups.into_iter().filter(|group| group.len() > 1).flatten());
    }
    rows
}
