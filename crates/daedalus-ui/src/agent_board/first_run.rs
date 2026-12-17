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

/// Whether the board shows the first-run panel: it has been read, nobody is on it, no team
/// runs, and no live work waits: no proposals, tasks or agent requests, no active goal,
/// write holds or goal participants, and no worktrees a team left. History (recent events, the conversation) does not
/// count, so the panel comes back once a team stops and its work is done.
pub(super) fn shows_first_run(panel: &AgentBoard) -> bool {
    let goal = panel.plans.board.as_ref().is_some_and(|plans| {
        plans.active.is_some() || !plans.write_holds.is_empty() || !plans.participants.is_empty()
    });
    panel.snapshot.as_ref().is_some_and(|board| {
        board.participants.is_empty()
            && board.team.is_none()
            && board.proposals.is_empty()
            && board.tasks.is_empty()
            && board.agent_requests.is_empty()
    }) && !goal
        // Worktrees a team left stay reachable for cleanup.
        && super::rows::listed_worktrees(panel).is_empty()
        // Before the worktrees are read, the list is unknown, not empty: the panel waits
        // rather than flickering in and out. A failed read stands in for an empty list.
        && (panel.worktrees.is_some() || panel.worktrees_error.is_some())
}

/// The panel's rows. Step 1, Start a team, is the next step and the highlighted action.
/// `fits` says whether step 1 and its button share one line: the button follows the step's
/// words when they do, and goes under them when they do not.
pub(super) fn first_run_rows(state: &AppState, fits: impl Fn(&str, &str) -> bool) -> Rows {
    let mut rows: Rows = vec![
        vec![label(FIRST_RUN_TITLE, Appearance::Title)],
        vec![label(FIRST_RUN_BODY, Appearance::Explanation)],
    ];
    let step = first_run_step(1);
    let start = control(
        agent_team::START_A_TEAM,
        Action::Team(TeamAction::Open(DraftMode::Team)),
        Appearance::Primary,
    );
    if fits(&step, agent_team::START_A_TEAM) {
        rows.push(vec![
            label("", Appearance::LabelSized),
            label(step, Appearance::AttentionTitle),
            start,
        ]);
    } else {
        rows.push(vec![label(step, Appearance::Explanation)]);
        rows.push(vec![label("", Appearance::LabelSized), start]);
    }
    for step in 2..=FIRST_RUN_STEPS.len() {
        rows.push(vec![label(first_run_step(step), Appearance::Explanation)]);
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
