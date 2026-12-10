use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, EditorKind, Rows, button, control, eligible_panes, label,
    pane_name,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Participant, Request, agent_client_label};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// "active 12s ago", "active 4m ago" or "active 2h ago", or `None` when the pane has not
/// produced output since the daemon started. Output stamped after `now_ms` counts as now.
pub(in crate::agent_board) fn last_activity_label(
    last_output_at: Option<u64>,
    now_ms: u64,
) -> Option<String> {
    let seconds = now_ms.saturating_sub(last_output_at?) / 1000;
    Some(match seconds {
        0..60 => format!("active {seconds}s ago"),
        60..3600 => format!("active {}m ago", seconds / 60),
        _ => format!("active {}h ago", seconds / 3600),
    })
}

fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub(in crate::agent_board) fn participant_heading(
    member: &Participant,
    orchestrator: Option<&str>,
    separated: bool,
    workload: Option<&str>,
) -> Vec<Cell> {
    participant_heading_at(member, orchestrator, separated, workload, wall_clock_ms())
}

fn participant_heading_at(
    member: &Participant,
    orchestrator: Option<&str>,
    separated: bool,
    workload: Option<&str>,
    now_ms: u64,
) -> Vec<Cell> {
    let presence = if member.online { "Online" } else { "Offline" };
    let role = if orchestrator == Some(member.name.as_str()) {
        "Orchestrator"
    } else {
        "Participant"
    };
    let mut heading = member.name.clone();
    if let Some(client) = &member.client {
        heading.push_str(" · ");
        heading.push_str(agent_client_label(client));
        heading.push_str(" · ");
        heading.push_str(member.model.as_deref().unwrap_or("model unknown"));
    }
    heading.push_str(&format!(" · {role} · {presence}"));
    if !member.nudges {
        heading.push_str(" · Nudges off");
    }
    if let Some(active) = last_activity_label(member.last_output_at, now_ms) {
        heading.push_str(" · ");
        heading.push_str(&active);
    }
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
        Action::SetNudges { enabled: false, .. } => 160.,
        Action::SetNudges { enabled: true, .. } => 168.,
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
        // The switch sits with the admin actions, and its label names what a click does.
        actions.push(if member.nudges {
            button(
                "Pause nudges",
                Action::SetNudges {
                    name: member.name.clone(),
                    enabled: false,
                },
            )
        } else {
            button(
                "Resume nudges",
                Action::SetNudges {
                    name: member.name.clone(),
                    enabled: true,
                },
            )
        });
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
