use crate::agent_board::{Action, AgentBoard, Appearance, Rows, button, control, label};
use daedalus_proto::agent_bus::{ApprovalMode, Board};

/// The Team column's refresh status: progress while the roster is read, then the outcome.
pub(in crate::agent_board) fn team_feedback_rows(panel: &AgentBoard) -> Rows {
    let feedback = if panel.participant_refresh_pending() {
        Some((daedalus_proto::board_copy::TEAM_REFRESHING, false))
    } else {
        panel
            .participant_notice
            .as_ref()
            .map(|(text, failed)| (text.as_str(), *failed))
    };
    feedback
        .map(|(text, failed)| vec![label(text, Appearance::SectionStatus { failed })])
        .into_iter()
        .collect()
}

/// The approval policy box. It moves to the policy popover with the drawers.
pub(in crate::agent_board) fn policy_rows(panel: &AgentBoard, board: &Board) -> Rows {
    let draft = panel.approval_draft;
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
    rows
}
