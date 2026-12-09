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

pub(in crate::agent_board) fn participants_rows(
    state: &AppState,
    board: &Board,
    columns: usize,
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
        let primary = if member.online {
            control(
                "Open terminal",
                Action::Focus(member.pane),
                Appearance::Primary,
            )
        } else {
            control(
                "Reconnect participant",
                Action::Edit(EditorKind::Reconnect(member.name.clone())),
                Appearance::Primary,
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
        actions.push(if let Some(blocker) = removal_blocker {
            label(
                format!("Remove participant {}", member.name),
                Appearance::DisabledRemove(blocker),
            )
        } else {
            button(
                "Leave participant",
                Action::Request(Request::Leave {
                    name: member.name.clone(),
                }),
            )
        });
        while !actions.is_empty() {
            rows.push(actions.drain(..actions.len().min(columns)).collect());
        }
        if let Some(blocker) = removal_blocker {
            rows.push(vec![label(blocker.message(), Appearance::Explanation)]);
        }
    }
    rows
}
