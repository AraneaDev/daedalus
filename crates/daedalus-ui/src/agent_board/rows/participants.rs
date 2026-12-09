use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, EditorKind, Rows, button, control, eligible_panes, label,
    pane_name,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Participant, Request};

pub(in crate::agent_board) fn participant_refresh_rows(panel: &AgentBoard) -> Rows {
    let mut rows = vec![vec![
        label("Participants", Appearance::Section),
        button("Refresh participants", Action::Request(Request::List)),
    ]];
    let feedback = if panel.participant_refresh_pending() {
        Some(("Refreshing participants…", false))
    } else {
        panel
            .participant_notice
            .as_ref()
            .map(|(text, failed)| (text.as_str(), *failed))
    };
    if let Some((text, failed)) = feedback {
        rows.push(vec![label(text, Appearance::SectionStatus { failed })]);
    }
    rows
}

pub(in crate::agent_board) fn participant_heading(
    member: &Participant,
    orchestrator: Option<&str>,
    separated: bool,
    workload: Option<&str>,
) -> Vec<Cell> {
    let presence = if member.online { "Online" } else { "Offline" };
    let role = if orchestrator == Some(member.name.as_str()) {
        "Orchestrator"
    } else {
        "Participant"
    };
    let mut heading = format!("{} · {role} · {presence}", member.name);
    if let Some(workload) = workload {
        heading.push_str(" · ");
        heading.push_str(workload);
    }
    vec![label(
        heading,
        Appearance::ParticipantHeading {
            name_len: member.name.len(),
            separated,
        },
    )]
}

/// Width, in logical pixels and including the gap after it, of a participant action button
/// sized to its icon and label.
pub(in crate::agent_board) fn participant_action_width(cell: &Cell) -> Option<f32> {
    if matches!(cell.1, Appearance::DisabledRemove(_)) {
        return Some(112.);
    }
    Some(match cell.2.as_ref()? {
        Action::Focus(_) => 152.,
        Action::Edit(EditorKind::Reconnect(_)) => 204.,
        Action::ParticipantTasks(_) => 112.,
        Action::Inbox(_) => 136.,
        Action::Lead(_) => 168.,
        Action::ConfirmLeave(Some(_)) => 112.,
        Action::ConfirmLeave(None) => 168.,
        Action::Request(Request::Leave { .. }) => 184.,
        _ => return None,
    })
}

/// Splits participant actions into as few rows as fit `span` logical pixels.
fn pack_actions(rows: &mut Rows, actions: Vec<Cell>, span: f32) {
    let mut line: Vec<Cell> = Vec::new();
    let mut used = 0.;
    for cell in actions {
        let width = participant_action_width(&cell).unwrap_or(152.);
        if !line.is_empty() && used + width > span {
            rows.push(std::mem::take(&mut line));
            used = 0.;
        }
        used += width;
        line.push(cell);
    }
    if !line.is_empty() {
        rows.push(line);
    }
}

pub(in crate::agent_board) fn participants_rows(
    state: &AppState,
    board: &Board,
    span: f32,
) -> Rows {
    let draft = state.agent_board.approval_draft;
    let mut rows = vec![
        vec![label("Approval policy", Appearance::Section)],
        [ApprovalMode::RequireApproval, ApprovalMode::AutoStart]
            .into_iter()
            .map(|mode| {
                control(
                    mode.label(),
                    Action::Mode(mode),
                    if board.mode == mode {
                        Appearance::Selected
                    } else if draft.is_some_and(|draft| draft.mode == mode) {
                        Appearance::PendingChoice
                    } else {
                        Appearance::Button
                    },
                )
            })
            .collect(),
    ];
    if let Some(draft) = draft {
        rows.push(vec![label(
            format!("Unsaved: {}", draft.mode.label()),
            Appearance::Explanation,
        )]);
        rows.push(vec![button("Save approval mode", Action::SaveMode)]);
    }
    rows.extend(participant_refresh_rows(&state.agent_board));
    let mut unregistered = eligible_panes(state, board, None).peekable();
    let has_unregistered = unregistered.peek().is_some();
    for pane in unregistered {
        rows.push(vec![
            label(pane_name(state, pane), Appearance::Section),
            button("Register participant", Action::Edit(EditorKind::Join(pane))),
        ]);
    }
    if board.participants.is_empty() {
        let notice = if has_unregistered {
            "No participants are registered."
        } else {
            "Start an Agent terminal to register a participant."
        };
        rows.push(vec![label(notice, Appearance::Muted)]);
    }
    for (index, member) in board.participants.iter().enumerate() {
        let queued = board
            .tasks
            .iter()
            .filter(|task| task.to == member.name && !task.claimed)
            .count();
        let working = board
            .tasks
            .iter()
            .filter(|task| task.to == member.name && task.claimed)
            .count();
        let proposed = board
            .proposals
            .iter()
            .filter(|task| task.to == member.name)
            .count();
        let mut workload = [
            (queued, "queued"),
            (working, "in progress"),
            (proposed, "awaiting approval"),
        ]
        .into_iter()
        .filter(|(count, _)| *count != 0)
        .map(|(count, state)| format!("{count} {state}"))
        .collect::<Vec<_>>()
        .join(" · ");
        if workload.is_empty() {
            workload = "No assigned tasks".into();
        }
        rows.push(participant_heading(
            member,
            board.orchestrator.as_deref(),
            index > 0,
            Some(&workload),
        ));
        // Each participant row repeats these, so none of them is the screen's primary.
        let primary = if member.online {
            control(
                "Open terminal",
                Action::Focus(member.pane),
                Appearance::Button,
            )
        } else {
            control(
                "Reconnect participant",
                Action::Edit(EditorKind::Reconnect(member.name.clone())),
                Appearance::Button,
            )
        };
        let mut actions = vec![
            primary,
            button(
                format!("Tasks · {}", queued + working),
                Action::ParticipantTasks(member.name.clone()),
            ),
            button("Open inbox", Action::Inbox(member.name.clone())),
        ];
        if member.online && board.orchestrator.as_ref() != Some(&member.name) {
            actions.push(button(
                "Set orchestrator",
                Action::Lead(member.name.clone()),
            ));
        }
        let removal_blocker = state.agent_board.participant_removal_blocker(&member.name);
        if removal_blocker.is_none()
            && state.agent_board.confirm_leave.as_ref() == Some(&member.name)
        {
            // Removing is the one participant action that cannot be undone from the board,
            // so it asks first, in place, with the choice to keep the participant focused
            // second.
            rows.push(vec![label(
                format!(
                    "Remove {} from the board? It stops receiving tasks until it registers again.",
                    member.name
                ),
                Appearance::Explanation,
            )]);
            rows.push(vec![
                control(
                    "Remove participant",
                    Action::Request(Request::Leave {
                        name: member.name.clone(),
                    }),
                    Appearance::Danger,
                ),
                button("Keep participant", Action::ConfirmLeave(None)),
            ]);
            continue;
        }
        actions.push(if let Some(blocker) = removal_blocker {
            label(
                format!("Remove participant {}", member.name),
                Appearance::DisabledRemove(blocker),
            )
        } else {
            control(
                "Leave participant",
                Action::ConfirmLeave(Some(member.name.clone())),
                Appearance::Danger,
            )
        });
        pack_actions(&mut rows, actions, span);
        if let Some(blocker) = removal_blocker {
            rows.push(vec![label(blocker.message(), Appearance::Explanation)]);
        }
    }
    rows
}
