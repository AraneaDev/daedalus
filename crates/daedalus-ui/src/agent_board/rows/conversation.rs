//! The conversation column: one feed of messages, results and the board's other events,
//! newest at the bottom, with the box the person writes in under it.

use super::work::outcome_tone;
use crate::agent_board::label_layout::{
    BoardLabelLayout, board_label_width, with_board_label_layout,
};
use crate::agent_board::{
    Action, ActivityType, AgentBoard, Appearance, ConversationFilter, EditorKind, Rows, button,
    control, label,
};
use daedalus_proto::agent_bus::{Board, Event, EventKind, PERSON, Request, TEAM, Task};
use daedalus_proto::board_copy;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

/// The result lines a card shows before Details.
const RESULT_LINES: usize = 3;

/// The names an event involves, for the Agent filter.
fn event_participants(event: &EventKind) -> [Option<&str>; 2] {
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

/// A task's goal from the brief the timeline kept, or its id.
fn task_label(task: Uuid, briefs: &HashMap<Uuid, &Task>) -> String {
    briefs
        .get(&task)
        .filter(|brief| !brief.goal.is_empty())
        .map_or_else(|| format!("Task {task}"), |brief| brief.goal.clone())
}

/// An event as a quiet line names it; a claim names its task's goal when the brief is kept.
fn event_text(kind: &EventKind, briefs: &HashMap<Uuid, &Task>) -> String {
    match kind {
        EventKind::TaskClaimed { name, task } => {
            format!("Task claimed · {name} · {}", task_label(*task, briefs))
        }
        other => other.describe(),
    }
}

/// The agents the picker offers: everyone on the board and everyone the feed names.
fn picker_names<'a>(board: &'a Board, events: impl Iterator<Item = &'a Event>) -> Vec<&'a str> {
    board
        .participants
        .iter()
        .map(|member| member.name.as_str())
        .chain(events.flat_map(|event| event_participants(&event.kind).into_iter().flatten()))
        .filter(|name| *name != PERSON && *name != TEAM)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// One feed entry: an event shown on its own, or a run of routine events folded together.
enum Entry<'a> {
    One(&'a Event),
    Run(Vec<&'a Event>),
}

/// Groups consecutive routine events into runs; a lone routine event stays on its own.
fn entries<'a>(events: impl Iterator<Item = &'a Event>) -> Vec<Entry<'a>> {
    let mut entries = Vec::new();
    let mut run: Vec<&Event> = Vec::new();
    let flush = |run: &mut Vec<&'a Event>, entries: &mut Vec<Entry<'a>>| match run.len() {
        0 => {}
        1 => entries.push(Entry::One(run.remove(0))),
        _ => entries.push(Entry::Run(std::mem::take(run))),
    };
    for event in events {
        if board_copy::is_routine(&event.kind) {
            run.push(event);
        } else {
            flush(&mut run, &mut entries);
            entries.push(Entry::One(event));
        }
    }
    flush(&mut run, &mut entries);
    entries
}

/// The filter buttons, the Agent picker and its open list.
fn filter_rows(panel: &AgentBoard, names: &[&str], rows: &mut Rows) -> Option<String> {
    rows.push(
        [
            ActivityType::All,
            ActivityType::Messages,
            ActivityType::Results,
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
    let selected = panel
        .conversation
        .agent
        .as_deref()
        .filter(|name| names.contains(name));
    rows.push(vec![control(
        board_copy::agent_picker_label(selected),
        Action::ConversationAgentPicker,
        Appearance::Input,
    )]);
    if panel.agent_picker_open {
        rows.extend(
            std::iter::once(None)
                .chain(names.iter().copied().map(Some))
                .map(|name| {
                    vec![control(
                        name.unwrap_or(board_copy::EVERYONE),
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
    selected.map(str::to_owned)
}

/// A result as a card: the outcome pill, the task's goal, the time, the first lines of
/// the result, and Details and Follow-up task.
fn result_card(
    panel: &AgentBoard,
    event: &Event,
    briefs: &HashMap<Uuid, &Task>,
) -> Vec<crate::agent_board::Cell> {
    let EventKind::TaskFinished {
        name,
        task,
        outcome,
        result,
    } = &event.kind
    else {
        return Vec::new();
    };
    let tone = outcome_tone(*outcome);
    let goal = task_label(*task, briefs);
    // The card reads as the result it shows.
    let mut card = vec![
        label(
            board_copy::result_card_label(*outcome, name, &goal),
            Appearance::ResultCard { tone },
        ),
        label(outcome.label(), Appearance::StatePill(tone)),
    ];
    if let Some(time) = board_copy::clock(event.at_ms, panel.utc_offset_at(event.at_ms)) {
        card.push(label(time, Appearance::BoardMeta));
    }
    card.push(label(goal, Appearance::Section));
    card.extend(
        result
            .lines()
            .skip_while(|line| line.trim().is_empty())
            .take(RESULT_LINES)
            .map(|line| label(line.trim_end(), Appearance::ResultBody)),
    );
    card.push(button(
        board_copy::DETAILS,
        Action::ResultDetails(event.sequence),
    ));
    card.push(button(
        board_copy::FOLLOW_UP_TASK,
        Action::FollowUp(event.sequence),
    ));
    card
}

fn append_entry(
    panel: &AgentBoard,
    layout: &mut BoardLabelLayout<'_>,
    rows: &mut Rows,
    entry: &Entry<'_>,
    briefs: &HashMap<Uuid, &Task>,
    width: f32,
    scale: f32,
) {
    let line = |event: &Event| {
        board_copy::event_line(
            event.at_ms,
            &event_text(&event.kind, briefs),
            panel.utc_offset_at(event.at_ms),
        )
    };
    match entry {
        Entry::Run(run) => {
            let first = run[0];
            let more = run.len() - 1;
            let open = panel.folded_open.contains(&first.sequence);
            let summary = if open {
                line(first)
            } else {
                board_copy::fold_line(
                    first.at_ms,
                    &first.kind,
                    more,
                    panel.utc_offset_at(first.at_ms),
                )
            };
            rows.push(vec![
                label(summary, Appearance::FoldLine),
                button(
                    board_copy::fold_toggle(more, open),
                    Action::ToggleFold(first.sequence),
                ),
            ]);
            if open {
                for event in &run[1..] {
                    layout.append(rows, &line(event), width, scale, Appearance::BoardMeta);
                }
            }
        }
        Entry::One(event) => match &event.kind {
            EventKind::Message { from, to, text } => {
                rows.push(vec![label(
                    board_copy::message_header(
                        event.at_ms,
                        from,
                        to,
                        panel.utc_offset_at(event.at_ms),
                    ),
                    Appearance::MessageMeta,
                )]);
                let text = board_copy::message_text(text);
                layout.append(rows, &text, width, scale, Appearance::MessageBody);
            }
            EventKind::TaskFinished { .. } => rows.push(result_card(panel, event, briefs)),
            EventKind::BriefUndelivered { brief, .. } => {
                layout.append(rows, &line(event), width, scale, Appearance::BoardMeta);
                rows.push(vec![
                    button(board_copy::COPY_BRIEF, Action::CopyBrief(brief.clone())),
                    button("Edit brief", Action::Edit(EditorKind::Brief(brief.clone()))),
                ]);
            }
            _ => layout.append(rows, &line(event), width, scale, Appearance::BoardMeta),
        },
    }
}

/// The feed and its filters. The filter buttons and the Agent picker come first and stay
/// pinned above the feed, so choosing one never scrolls the newest entries away. Then
/// the picker's open list, how loading went, and every event that passes the filters,
/// oldest first.
pub(in crate::agent_board) fn conversation_feed_rows(
    panel: &AgentBoard,
    board: &Board,
    span: f32,
    scale: f32,
) -> (Rows, Rows) {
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
    let names = picker_names(board, events.values().copied());
    let mut rows = Vec::new();
    let selected = filter_rows(panel, &names, &mut rows);
    let mut rows_after = rows.split_off(2);
    let filters = rows;
    let mut rows = std::mem::take(&mut rows_after);
    let visible: Vec<_> = events
        .values()
        .copied()
        .filter(|event| {
            panel.conversation.kind.accepts(&event.kind)
                && selected
                    .as_deref()
                    .is_none_or(|name| event_participants(&event.kind).contains(&Some(name)))
        })
        .collect();
    let loading = panel.timeline_loading
        || panel.activity_refresh_pending
        || matches!(panel.deferred, Some(Request::Timeline { .. }));
    let filtered_out = visible.is_empty() && !events.is_empty();
    let status = if loading {
        Some((board_copy::CONVERSATION_LOADING, false))
    } else if let Some(error) = &panel.timeline_error {
        Some((error.as_str(), true))
    } else if panel.timeline_gap {
        Some((board_copy::CONVERSATION_GAP, false))
    } else if panel.timeline_loaded && events.is_empty() {
        Some((board_copy::CONVERSATION_EMPTY, false))
    } else if filtered_out {
        Some((board_copy::CONVERSATION_NO_MATCH, false))
    } else {
        None
    };
    if let Some((text, failed)) = status {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
        if filtered_out && !failed && !loading {
            rows.push(vec![label(
                board_copy::CONVERSATION_SHOW_EVERYTHING,
                Appearance::Explanation,
            )]);
        }
    }
    let width = board_label_width(span, scale);
    with_board_label_layout(|layout| {
        layout.prepare(width, scale);
        for entry in entries(visible.into_iter()) {
            append_entry(panel, layout, &mut rows, &entry, &briefs, width, scale);
        }
        layout.retain_visible_labels();
    });
    (filters, rows)
}

/// The box under the feed: why it refused to send, if it did, then the field and Send
/// message.
pub(in crate::agent_board) fn compose_rows(panel: &AgentBoard) -> Rows {
    let mut rows = Vec::new();
    if let Some(error) = &panel.conversation_error {
        rows.push(vec![label(
            error.clone(),
            Appearance::SectionStatus { failed: true },
        )]);
    }
    // The field takes the column's width, so its placeholder shows whole; Send message
    // keeps its label's width at the end of the row under it.
    rows.push(vec![control(
        board_copy::COMPOSE_PLACEHOLDER,
        Action::ComposeField,
        Appearance::Input,
    )]);
    rows.push(vec![
        label("", Appearance::Muted),
        button(board_copy::SEND_MESSAGE, Action::SendConversation),
    ]);
    rows
}
