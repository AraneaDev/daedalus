//! The first-run panel: with no agents on the board and no team running, it stands in for
//! the regions and names the first step.

use super::{
    Action, AgentBoard, Appearance, DraftMode, EditorKind, Rows, TeamAction, button, control,
    eligible_panes, label,
};
use crate::state::AppState;
use daedalus_proto::agent_team;
use daedalus_proto::board_copy::{
    ADD_AN_OPEN_TERMINAL, FIRST_RUN_ALREADY, FIRST_RUN_BODY, FIRST_RUN_STEPS, FIRST_RUN_TITLE,
    START_AN_AGENT_TERMINAL, first_run_step,
};

/// Whether the board shows the first-run panel: it has been read, nobody is on it and no
/// team runs. It goes as soon as an agent is on the board.
pub(super) fn shows_first_run(panel: &AgentBoard) -> bool {
    panel
        .snapshot
        .as_ref()
        .is_some_and(|board| board.participants.is_empty() && board.team.is_none())
}

/// The panel's rows. Step 1, Start a team, is the next step and the highlighted action.
pub(super) fn first_run_rows(state: &AppState) -> Rows {
    let mut rows: Rows = vec![
        vec![label(FIRST_RUN_TITLE, Appearance::Title)],
        vec![label(FIRST_RUN_BODY, Appearance::Explanation)],
    ];
    rows.push(vec![
        label(first_run_step(1), Appearance::AttentionTitle),
        control(
            agent_team::START_A_TEAM,
            Action::Team(TeamAction::Open(DraftMode::Team)),
            Appearance::Primary,
        ),
    ]);
    for step in 2..=FIRST_RUN_STEPS.len() {
        rows.push(vec![label(first_run_step(step), Appearance::Muted)]);
    }
    rows.push(vec![label(FIRST_RUN_ALREADY, Appearance::Section)]);
    let open = state
        .agent_board
        .snapshot
        .as_ref()
        .and_then(|board| eligible_panes(state, board, None).next());
    match open {
        Some(pane) => rows.push(vec![button(
            ADD_AN_OPEN_TERMINAL,
            Action::Edit(EditorKind::Join(pane)),
        )]),
        None => rows.push(vec![label(
            START_AN_AGENT_TERMINAL,
            Appearance::Explanation,
        )]),
    }
    rows
}
