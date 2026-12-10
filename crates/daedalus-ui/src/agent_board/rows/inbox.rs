use crate::agent_board::label_layout::{board_label_width, with_board_label_layout};
use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, EditorKind, Rows, button, control, label,
};
use daedalus_proto::agent_bus::{Board, EventKind};

pub(in crate::agent_board) fn inbox_openers(
    panel: &AgentBoard,
    board: &Board,
    compact: bool,
) -> Rows {
    board
        .participants
        .iter()
        .map(|member| {
            let selected = panel.inbox_member.as_ref() == Some(&member.name);
            let appearance = if selected {
                Appearance::Selected
            } else {
                Appearance::Button
            };
            let offline = if member.online { "" } else { " · Offline" };
            if compact {
                vec![control(
                    format!("{}{offline}", member.name),
                    Action::Inbox(member.name.clone()),
                    appearance,
                )]
            } else {
                vec![
                    label(format!("{}{offline}", member.name), Appearance::Section),
                    control("Open inbox", Action::Inbox(member.name.clone()), appearance),
                ]
            }
        })
        .collect()
}

pub(in crate::agent_board) fn inbox_header(panel: &AgentBoard) -> Vec<Cell> {
    panel.inbox_member.as_ref().map_or_else(Vec::new, |name| {
        vec![
            label(format!("Inbox for {name}"), Appearance::Section),
            button("Refresh inbox", Action::RefreshInbox(name.clone())),
        ]
    })
}

pub(in crate::agent_board) fn inbox_compose(board: &Board) -> Option<Cell> {
    board
        .participants
        .iter()
        .any(|member| member.online)
        .then(|| button("Send a message", Action::Edit(EditorKind::Message)))
}

pub(in crate::agent_board) fn inbox_rows(
    panel: &AgentBoard,
    board: &Board,
    span: f32,
    scale: f32,
) -> Rows {
    if board.participants.is_empty() {
        return vec![
            vec![label("No participants are registered.", Appearance::Muted)],
            vec![label(
                "Start an Agent terminal and add it to the board from Team to give it an inbox.",
                Appearance::Explanation,
            )],
        ];
    }
    let mut rows = Vec::new();
    if let Some(name) = &panel.inbox_member {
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
            with_board_label_layout(|layout| {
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
                            &event.kind.describe(),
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
