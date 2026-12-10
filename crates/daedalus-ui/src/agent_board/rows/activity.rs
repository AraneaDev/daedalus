use crate::agent_board::label_layout::{
    BoardLabelLayout, board_label_width, with_board_label_layout,
};
use crate::agent_board::{
    ACTIVITY_REFRESH_LABEL, Action, ActivityType, AgentBoard, Appearance, ConversationFilter,
    Details, Rows, button, control, label,
};
use daedalus_proto::agent_bus::{Board, Event, EventKind, Request, Task};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

pub(in crate::agent_board) fn append_activity_event(
    cache: &mut BoardLabelLayout<'_>,
    rows: &mut Rows,
    event: &Event,
    briefs: &HashMap<Uuid, &Task>,
    width: f32,
    scale: f32,
    details: Option<Details>,
) {
    if let EventKind::TaskFinished {
        name,
        outcome,
        result,
        task,
    } = &event.kind
    {
        let appearance = if details == Some(Details::Result(event.sequence)) {
            Appearance::Selected
        } else {
            Appearance::Button
        };
        rows.push(vec![control(
            format!(
                "{} · {name} · {}",
                outcome.label(),
                activity_task_label(*task, briefs.get(task))
            ),
            Action::ResultDetails(event.sequence),
            appearance,
        )]);
        if let Some(preview) = result.lines().next() {
            rows.push(vec![label(preview, Appearance::Muted)]);
        }
    } else {
        let text = match &event.kind {
            EventKind::TaskClaimed { name, task } => {
                format!(
                    "Task claimed · {name} · {}",
                    activity_task_label(*task, briefs.get(task))
                )
            }
            event => event.describe(),
        };
        cache.append(rows, &text, width, scale, Appearance::BoardMeta);
        if let EventKind::BriefUndelivered { brief, .. } = &event.kind {
            rows.push(vec![button("Copy brief", Action::CopyBrief(brief.clone()))]);
        }
    }
}

pub(in crate::agent_board) fn event_participants(event: &EventKind) -> [Option<&str>; 2] {
    match event {
        EventKind::TaskProposed { task } | EventKind::TaskDispatched { task } => {
            [Some(&task.from), Some(&task.to)]
        }
        EventKind::TaskCancelled { by, to, .. } => [Some(by), Some(to)],
        EventKind::Message { from, to, .. } => [Some(from), Some(to)],
        EventKind::TaskRejected { to, .. } => [Some(to), None],
        EventKind::Joined { name, .. }
        | EventKind::ParticipantLeft { name }
        | EventKind::OrchestratorSelected { name }
        | EventKind::TaskClaimed { name, .. }
        | EventKind::TaskFinished { name, .. } => [Some(name), None],
        EventKind::PlanTaskReady { assignee, .. } => [Some(assignee), None],
        EventKind::PlanSentBack { lead, .. } => [Some(lead), None],
        EventKind::PlanTaskReported { assignee, lead, .. } => [Some(assignee), Some(lead)],
        EventKind::BriefUndelivered { name, .. } => [Some(name), None],
        EventKind::AgentRequested { request } => [Some(&request.from), None],
        EventKind::AgentRequestStarted { name, .. } => [Some(name), None],
        EventKind::ApprovalModeChanged { .. }
        | EventKind::AgentRequestDeclined { .. }
        | EventKind::Unknown => [None, None],
    }
}

pub(in crate::agent_board) fn activity_task_label(task: Uuid, brief: Option<&&Task>) -> String {
    brief
        .filter(|brief| !brief.goal.is_empty())
        .map_or_else(|| format!("Task {task}"), |brief| brief.goal.clone())
}

pub(in crate::agent_board) fn activity_participants<'a>(
    board: &'a Board,
    events: impl Iterator<Item = &'a Event>,
) -> BTreeSet<&'a str> {
    board
        .participants
        .iter()
        .map(|member| member.name.as_str())
        .chain(events.flat_map(|event| event_participants(&event.kind).into_iter().flatten()))
        .collect()
}

pub(in crate::agent_board) fn activity_rows(
    panel: &AgentBoard,
    board: &Board,
    span: f32,
    scale: f32,
) -> Rows {
    let mut rows = vec![vec![
        label("Events", Appearance::Section),
        button(ACTIVITY_REFRESH_LABEL, Action::RefreshActivity),
    ]];
    rows.push(
        [
            ActivityType::All,
            ActivityType::Results,
            ActivityType::Messages,
        ]
        .into_iter()
        .map(|kind| {
            control(
                kind.label(),
                Action::Conversation(ConversationFilter {
                    kind,
                    agent: panel.conversation.agent.clone(),
                }),
                if kind == panel.conversation.kind {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            )
        })
        .collect(),
    );
    let events: BTreeMap<_, _> = panel
        .timeline
        .iter()
        .chain(&board.recent)
        .filter(|event| event.kind != EventKind::Unknown)
        .map(|event| (event.sequence, event))
        .collect();
    let briefs: HashMap<_, _> = events
        .values()
        .filter_map(|event| match &event.kind {
            EventKind::TaskProposed { task } | EventKind::TaskDispatched { task } => {
                Some((task.id, task))
            }
            _ => None,
        })
        .collect();
    let participants = activity_participants(board, events.values().copied());
    let selected = panel
        .conversation
        .agent
        .as_deref()
        .filter(|name| participants.contains(name));
    rows.push(vec![control(
        format!("Activity participant · {}", selected.unwrap_or("Everyone")),
        Action::ActivityParticipantPicker,
        Appearance::Input,
    )]);
    if panel.activity_participant_open {
        rows.extend(
            std::iter::once(None)
                .chain(participants.into_iter().map(Some))
                .map(|name| {
                    vec![control(
                        name.unwrap_or("Everyone"),
                        Action::Conversation(ConversationFilter {
                            kind: panel.conversation.kind,
                            agent: name.map(str::to_owned),
                        }),
                        if name == selected {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )]
                }),
        );
    }
    let visible: Vec<_> = events
        .values()
        .rev()
        .copied()
        .filter(|event| {
            panel.conversation.kind.accepts(&event.kind)
                && selected.is_none_or(|name| event_participants(&event.kind).contains(&Some(name)))
        })
        .collect();
    let loading = panel.timeline_loading
        || panel.activity_refresh_pending
        || matches!(panel.deferred, Some(Request::Timeline { .. }));
    let status = if loading {
        Some(("Loading activity…", false))
    } else if let Some(error) = &panel.timeline_error {
        Some((error.as_str(), true))
    } else if panel.timeline_gap {
        Some((
            "Earlier events have expired. Showing retained activity.",
            false,
        ))
    } else if panel.timeline_loaded && events.is_empty() {
        Some(("The Agent Board has no recorded activity.", false))
    } else if visible.is_empty() && !events.is_empty() {
        Some(("No events match these filters.", false))
    } else {
        None
    };
    if let Some((text, failed)) = status {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
        // Empty states name the next step.
        let next = if panel.timeline_loaded && events.is_empty() {
            Some("Events appear here as participants register, propose tasks and report results.")
        } else if visible.is_empty() && !events.is_empty() {
            Some("Choose All and Everyone to see every event.")
        } else {
            None
        };
        if let Some(next) = next.filter(|_| !failed) {
            rows.push(vec![label(next, Appearance::Explanation)]);
        }
    }
    let width = board_label_width(span, scale);
    with_board_label_layout(|layout| {
        layout.prepare(width, scale);
        for event in visible {
            append_activity_event(
                layout,
                &mut rows,
                event,
                &briefs,
                width,
                scale,
                panel.details,
            );
        }
        layout.retain_visible_labels();
    });
    rows
}
