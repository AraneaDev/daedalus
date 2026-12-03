use super::labels::{BOARD_LABEL_LAYOUT, BoardLabelLayout, board_label_width};
use super::{
    Action, AgentBoard, Appearance, Details, EditorKind, Rows, button, control, label,
    outcome_label, policy_label,
};
use daedalus_proto::agent_bus::{Board, Event, EventKind, Request};

#[cfg(test)]
use super::Inbox;
#[cfg(test)]
use daedalus_proto::{PaneId, agent_bus::Participant};

pub(crate) const ACTIVITY_REFRESH_LABEL: &str = "Check for new events";

fn activity_label(event: &EventKind) -> String {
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

fn append_activity_event(
    layout: &mut BoardLabelLayout,
    rows: &mut Rows,
    event: &Event,
    width: f32,
    scale: f32,
    details: Option<Details>,
) {
    if let EventKind::TaskFinished {
        name,
        outcome,
        result,
        ..
    } = &event.kind
    {
        let appearance = if details == Some(Details::Result(event.sequence)) {
            Appearance::Selected
        } else {
            Appearance::Button
        };
        rows.push(vec![control(
            format!("{} · {name}", outcome_label(*outcome)),
            Action::ResultDetails(event.sequence),
            appearance,
        )]);
        if let Some(preview) = result.lines().next() {
            rows.push(vec![label(preview, Appearance::Muted)]);
        }
    } else {
        layout.append(
            rows,
            &activity_label(&event.kind),
            width,
            scale,
            Appearance::BoardMeta,
        );
    }
}

pub(super) fn inbox_rows(panel: &AgentBoard, board: &Board, span: f32, scale: f32) -> Rows {
    if board.participants.is_empty() {
        return vec![vec![label(
            "No participants are registered.",
            Appearance::Muted,
        )]];
    }
    let mut rows = Vec::new();
    if board.participants.iter().any(|member| member.online) {
        rows.push(vec![button(
            "Send a message",
            Action::Edit(EditorKind::Message),
        )]);
    }
    for member in &board.participants {
        let selected = panel.inbox_member.as_ref() == Some(&member.name);
        rows.push(vec![
            label(&member.name, Appearance::Section),
            control(
                "Open inbox",
                Action::Inbox(member.name.clone()),
                if selected {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            ),
        ]);
    }
    if let Some(name) = &panel.inbox_member {
        rows.push(vec![
            label(format!("Inbox for {name}"), Appearance::Section),
            button("Refresh inbox", Action::RefreshInbox(name.clone())),
        ]);
        let inbox = panel.inboxes.get(name);
        let loading = panel.inbox_load_pending || panel.reading_inbox(name);
        if loading {
            rows.push(vec![label(
                "Loading inbox…",
                Appearance::SectionStatus { failed: false },
            )]);
        } else if let Some(error) = inbox.and_then(|inbox| inbox.error.as_deref()) {
            rows.push(vec![label(
                error,
                Appearance::SectionStatus { failed: true },
            )]);
        }
        if let Some(inbox) = inbox {
            let count = inbox.events.len();
            let summary = if inbox.gap {
                "Older inbox entries are unavailable.".into()
            } else if count == 0 && inbox.tasks.is_empty() {
                "No messages or tasks in this inbox.".into()
            } else if count == 1 {
                "1 message".into()
            } else {
                format!("{count} messages")
            };
            if !loading && inbox.error.is_none() {
                rows.push(vec![label(
                    summary,
                    Appearance::SectionStatus { failed: false },
                )]);
            }
            let label_width = board_label_width(span, scale);
            BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
                layout.prepare(label_width, scale);
                for task in &inbox.tasks {
                    let status = if task.claimed {
                        "In progress"
                    } else {
                        "Queued"
                    };
                    layout.append(
                        &mut rows,
                        &format!("{status} · {}", task.goal),
                        label_width,
                        scale,
                        Appearance::BoardMeta,
                    );
                }
                for event in inbox.events.iter().rev() {
                    if let EventKind::Message { from, to, text } = &event.kind {
                        layout.append(
                            &mut rows,
                            &format!("{from} → {to}"),
                            label_width,
                            scale,
                            Appearance::BoardMeta,
                        );
                        layout.append(&mut rows, text, label_width, scale, Appearance::MessageBody);
                    } else {
                        layout.append(
                            &mut rows,
                            &activity_label(&event.kind),
                            label_width,
                            scale,
                            Appearance::BoardMeta,
                        );
                    }
                }
                // Keep measurements for the current Inbox, including retained authors.
                layout.retain_visible_labels();
            });
        } else if !loading {
            rows.push(vec![label(
                "Inbox unavailable. Use Refresh inbox to try again.",
                Appearance::SectionStatus { failed: true },
            )]);
        }
    }
    rows
}

#[cfg(test)]
#[test]
fn inbox_messages_wrap_at_word_boundaries_and_keep_authored_lines() {
    let board = Board {
        participants: vec![Participant {
            name: "worker".into(),
            pane: PaneId::new(),
            online: true,
        }],
        ..Board::default()
    };
    let mut panel = AgentBoard {
        inbox_member: Some("worker".into()),
        ..AgentBoard::default()
    };
    panel.inboxes.insert(
        "worker".into(),
        Inbox {
            events: vec![Event {
                sequence: 1,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: "worker".into(),
                    text: "Verify this longer message.\r\n\nLast line\n".into(),
                },
            }],
            ..Inbox::default()
        },
    );
    let rows = inbox_rows(&panel, &board, 150., 1.);
    let body: Vec<_> = rows
        .iter()
        .flatten()
        .filter_map(|(text, appearance, _)| {
            (*appearance == Appearance::MessageBody).then_some(text.as_str())
        })
        .collect();
    assert!(body.len() >= 5, "expected wrapped text and authored lines");
    let (wrapped, end) = body.split_at(body.len() - 3);
    assert_eq!(end, ["", "Last line", ""]);
    assert_eq!(wrapped.concat(), "Verify this longer message.");
    assert!(
        wrapped[..wrapped.len() - 1]
            .iter()
            .all(|line| line.ends_with(' '))
    );
}

pub(super) fn activity_rows(panel: &AgentBoard, board: &Board, span: f32, scale: f32) -> Rows {
    let mut rows = vec![vec![button(
        ACTIVITY_REFRESH_LABEL,
        Action::RefreshActivity,
    )]];
    let mut events = panel.timeline.clone();
    events.extend(
        board
            .recent
            .iter()
            .filter(|recent| {
                !panel
                    .timeline
                    .iter()
                    .any(|event| event.sequence == recent.sequence)
            })
            .cloned(),
    );
    events.sort_by_key(|event| std::cmp::Reverse(event.sequence));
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
    } else {
        None
    };
    if let Some((text, failed)) = status {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
    }
    let width = board_label_width(span, scale);
    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        layout.prepare(width, scale);
        for event in &events {
            append_activity_event(layout, &mut rows, event, width, scale, panel.details);
        }
        layout.retain_visible_labels();
    });
    rows
}

#[cfg(test)]
#[test]
fn activity_rows_use_the_shared_event_labels() {
    #[derive(serde::Deserialize)]
    struct Case {
        event: Event,
        label: String,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/agent-board-activity.json"
    ))
    .unwrap();
    let panel = AgentBoard {
        timeline: cases.iter().map(|case| case.event.clone()).collect(),
        ..AgentBoard::default()
    };
    let rows = activity_rows(&panel, &Board::default(), 900., 1.);
    for case in cases {
        assert!(
            rows.iter().flatten().any(|(label, _, action)| {
                label == &case.label
                    && if matches!(case.event.kind, EventKind::TaskFinished { .. }) {
                        *action == Some(Action::ResultDetails(case.event.sequence))
                    } else {
                        action.is_none()
                    }
            }),
            "missing Activity row: {}",
            case.label
        );
    }
    assert!(
        rows.iter()
            .flatten()
            .any(|(label, _, _)| label == "Suite failed")
    );
}
