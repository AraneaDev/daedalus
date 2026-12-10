//! The Team column: one card per agent, the link that adds an open terminal, and the
//! approval policy until it moves to its popover.

use super::participants::{policy_rows, team_feedback_rows};
use crate::agent_board::{
    Action, Appearance, Cell, EditorKind, Rows, button, control, eligible_panes, label,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::{Board, Event, Participant, Request};
use daedalus_proto::agent_plan::Plan;
use daedalus_proto::board_copy::{self, ADD_AN_OPEN_TERMINAL};

/// The column's heading: the running team, or how many agents there are. The header's
/// Refresh board refreshes the column too.
pub(in crate::agent_board) fn team_heading_row(heading: String) -> Vec<Cell> {
    vec![label(heading, Appearance::Section)]
}

/// The agents in card order: the orchestrator first, then board order.
fn card_order<'a>(
    participants: &'a [Participant],
    orchestrator: Option<&str>,
) -> impl Iterator<Item = &'a Participant> {
    let lead = participants
        .iter()
        .filter(move |member| Some(member.name.as_str()) == orchestrator);
    lead.chain(
        participants
            .iter()
            .filter(move |member| Some(member.name.as_str()) != orchestrator),
    )
}

pub(in crate::agent_board) fn team_rows(
    state: &AppState,
    board: &Board,
    events: &[Event],
    plan: Option<&Plan>,
    now_ms: u64,
) -> Rows {
    let panel = &state.agent_board;
    let mut rows = team_feedback_rows(panel);
    for member in card_order(&board.participants, board.orchestrator.as_deref()) {
        rows.extend(agent_card(state, member, board, events, plan, now_ms));
    }
    let open_terminal = eligible_panes(state, board, None).next();
    if board.participants.is_empty() {
        rows.push(vec![label(board_copy::NO_AGENTS, Appearance::Muted)]);
        if open_terminal.is_none() {
            rows.push(vec![label(
                board_copy::START_AN_AGENT_TERMINAL,
                Appearance::Explanation,
            )]);
        }
    }
    if let Some(pane) = open_terminal {
        rows.push(vec![button(
            ADD_AN_OPEN_TERMINAL,
            Action::Edit(EditorKind::Join(pane)),
        )]);
    }
    rows.extend(policy_rows(panel, board));
    rows
}

/// Cards for a roster read before the first board, with what the roster knows.
pub(in crate::agent_board) fn roster_rows(
    state: &AppState,
    participants: &[Participant],
    orchestrator: Option<&str>,
    now_ms: u64,
) -> Rows {
    let board = Board {
        participants: participants.to_vec(),
        orchestrator: orchestrator.map(str::to_string),
        ..Board::default()
    };
    let mut rows = team_feedback_rows(&state.agent_board);
    for member in card_order(&board.participants, orchestrator) {
        rows.push(card_text(state, member, &board, &[], None, now_ms));
    }
    rows
}

/// The card's surface and text: mark, name, state and badges, identity, role and the live
/// line.
fn card_text(
    state: &AppState,
    member: &Participant,
    board: &Board,
    events: &[Event],
    plan: Option<&Plan>,
    now_ms: u64,
) -> Vec<Cell> {
    let name = member.name.clone();
    let selected = state.agent_board.work_filter.as_ref() == Some(&name);
    let (letter, client) = board_copy::client_mark(member.client.as_deref());
    let card_state = board_copy::card_state(member, board, events);
    let mut cells = vec![
        control(
            board_copy::show_tasks_for(&name),
            Action::FilterWork(Some(name.clone())),
            Appearance::AgentCard { selected },
        ),
        label(client, Appearance::ClientMark(letter)),
        label(name, Appearance::Section),
        label(card_state.label, Appearance::StatePill(card_state.tone)),
    ];
    cells.extend(
        board_copy::pills(member)
            .into_iter()
            .map(|pill| label(pill, Appearance::Pill)),
    );
    cells.push(label(board_copy::identity(member), Appearance::Muted));
    let role = board_copy::role_line(member, board, plan, now_ms);
    if !role.is_empty() {
        cells.push(label(role, Appearance::Muted));
    }
    if member.online {
        let active = board_copy::active_ago(now_ms, member.last_output_at);
        match board_copy::live_line(member.last_line.as_deref()) {
            Some(line) => {
                cells.push(label(line, Appearance::LastLine));
                cells.extend(active.map(|age| label(age, Appearance::BoardMeta)));
            }
            None => cells.extend(active.map(|age| label(age, Appearance::Muted))),
        }
    }
    cells
}

/// One agent's card with its buttons, and the removal question or blocker under it.
fn agent_card(
    state: &AppState,
    member: &Participant,
    board: &Board,
    events: &[Event],
    plan: Option<&Plan>,
    now_ms: u64,
) -> Rows {
    let panel = &state.agent_board;
    let name = &member.name;
    let mut card = card_text(state, member, board, events, plan, now_ms);
    card.push(if member.online {
        button(board_copy::OPEN_TERMINAL, Action::Focus(member.pane))
    } else {
        button(
            board_copy::RECONNECT,
            Action::Edit(EditorKind::Reconnect(name.clone())),
        )
    });
    // Until the agent drawer opens here, Details shows the agent's thread: the
    // conversation narrowed to its messages both ways and its results.
    card.push(button(
        board_copy::DETAILS,
        Action::Conversation(crate::agent_board::ConversationFilter {
            kind: panel.conversation.kind,
            agent: Some(name.clone()),
        }),
    ));
    if member.online && board.orchestrator.as_ref() != Some(name) {
        card.push(button("Set orchestrator", Action::Lead(name.clone())));
    }
    // The switch's label names what a click does.
    card.push(button(
        if member.nudges {
            "Pause nudges"
        } else {
            "Resume nudges"
        },
        Action::SetNudges {
            name: name.clone(),
            enabled: !member.nudges,
        },
    ));
    let blocker = panel.participant_removal_blocker(name);
    let mut rows = Vec::new();
    if blocker.is_none() && panel.confirm_leave.as_ref() == Some(name) {
        // Removing is the one action that cannot be undone from the board, so it asks
        // first, in place, with the choice to keep the agent focused second.
        card.push(control(
            "Remove participant",
            Action::Request(Request::Leave { name: name.clone() }),
            Appearance::Danger,
        ));
        card.push(button("Keep participant", Action::ConfirmLeave(None)));
        rows.push(card);
        rows.push(vec![label(
            format!(
                "Remove {name} from the board? It stops receiving tasks until it registers again."
            ),
            Appearance::Explanation,
        )]);
        return rows;
    }
    card.push(match blocker {
        Some(blocker) => label(
            format!("Remove participant {name}"),
            Appearance::DisabledRemove(blocker),
        ),
        None => control(
            "Leave participant",
            Action::ConfirmLeave(Some(name.clone())),
            Appearance::Danger,
        ),
    });
    rows.push(card);
    if let Some(blocker) = blocker {
        rows.push(vec![label(blocker.message(), Appearance::Explanation)]);
    }
    rows
}
