//! The Worktrees section at the bottom of the Team column: every worktree a team made in
//! this workspace, collapsed while all of them are clean, and the removal confirmation.

use crate::agent_board::{
    Action, AgentBoard, Appearance, Rows, WorktreeAction, WorktreeRemoval, button, control, label,
};
use daedalus_proto::agent_team::{self, WorktreeStatus};
use daedalus_proto::board_copy;

/// The worktrees as last read; none before a read succeeds.
pub(in crate::agent_board) fn listed_worktrees(panel: &AgentBoard) -> &[WorktreeStatus] {
    panel.worktrees.as_deref().unwrap_or_default()
}

/// The worktrees Remove all clean removes: clean, and their agent off the board.
pub fn removable_worktrees(panel: &AgentBoard) -> usize {
    listed_worktrees(panel)
        .iter()
        .filter(|status| agent_team::is_clean(status) && !status.agent_on_board)
        .count()
}

/// The section: its heading, which opens and closes it, then each worktree with its folder
/// and buttons, and Remove all clean under the list. Nothing without worktrees.
pub(in crate::agent_board) fn worktree_rows(panel: &AgentBoard) -> Rows {
    let worktrees = listed_worktrees(panel);
    let error = panel.worktrees_error.as_deref();
    if worktrees.is_empty() {
        // A read that failed with nothing listed still says so, under the section's name.
        return error.map_or_else(Vec::new, |error| {
            vec![
                vec![label(agent_team::WORKTREES, Appearance::Section)],
                vec![label(
                    board_copy::worktrees_read_failed(error),
                    Appearance::SectionStatus { failed: true },
                )],
            ]
        });
    }
    let mut rows: Rows = vec![vec![
        label("", Appearance::LabelSized),
        control(
            agent_team::worktrees_heading(worktrees.len()),
            Action::Worktree(WorktreeAction::Toggle),
            Appearance::Button,
        ),
    ]];
    // The list shown is the last one read; a failed read since says so above it.
    if let Some(error) = error {
        rows.push(vec![label(
            board_copy::worktrees_read_failed(error),
            Appearance::SectionStatus { failed: true },
        )]);
    }
    if !panel.worktrees_open {
        return rows;
    }
    for status in worktrees {
        rows.push(vec![label(
            agent_team::worktree_detail(status),
            Appearance::Explanation,
        )]);
        rows.push(vec![label(
            agent_team::worktree_path(&status.path),
            Appearance::Mono,
        )]);
        rows.push(vec![
            label("", Appearance::LabelSized),
            button(
                agent_team::COPY_PATH,
                Action::Worktree(WorktreeAction::CopyPath(status.path.clone())),
            ),
            button(
                agent_team::REMOVE,
                Action::Worktree(WorktreeAction::Remove(status.path.clone())),
            ),
        ]);
    }
    let removable = removable_worktrees(panel);
    if panel.confirm_remove_clean && removable > 0 {
        // The second step names what goes and what else goes with it.
        rows.push(vec![label(
            agent_team::ignored_files_deleted(removable),
            Appearance::Explanation,
        )]);
        rows.push(vec![
            label("", Appearance::LabelSized),
            button(agent_team::CANCEL, Action::Worktree(WorktreeAction::Cancel)),
            control(
                agent_team::remove_clean_worktrees(removable),
                Action::Worktree(WorktreeAction::ConfirmRemoveAllClean),
                Appearance::Danger,
            ),
        ]);
    } else if removable > 0 {
        rows.push(vec![
            label("", Appearance::LabelSized),
            button(
                agent_team::REMOVE_ALL_CLEAN,
                Action::Worktree(WorktreeAction::RemoveAllClean),
            ),
        ]);
    }
    rows
}

/// The removal confirmation's rows: what goes, the branch choices, then Cancel and Remove.
/// `None` once the worktree is no longer listed.
pub(in crate::agent_board) fn removal_rows(panel: &AgentBoard) -> Option<Rows> {
    let WorktreeRemoval {
        reviewed,
        delete_branch,
        confirm_unmerged,
    } = panel.worktree_removal.as_ref()?;
    let status = listed_worktrees(panel)
        .iter()
        .find(|status| status.path == reviewed.path)?;
    let mut rows: Rows = vec![vec![label(
        agent_team::remove_worktree_title(&status.agent),
        Appearance::Section,
    )]];
    let lost = agent_team::uncommitted_lost(&status.changes);
    if !lost.is_empty() {
        rows.push(vec![label(lost, Appearance::Explanation)]);
    }
    if status.agent_on_board {
        rows.push(vec![label(
            agent_team::closes_agent_terminal(&status.agent),
            Appearance::Explanation,
        )]);
    }
    rows.push(vec![label(
        agent_team::ignored_files_deleted(1),
        Appearance::Explanation,
    )]);
    rows.push(vec![control(
        agent_team::ALSO_DELETE_BRANCH,
        Action::Worktree(WorktreeAction::DeleteBranch),
        Appearance::Checkbox {
            checked: *delete_branch,
        },
    )]);
    if *delete_branch && !status.merged {
        rows.push(vec![control(
            agent_team::unmerged_branch(&status.branch, &status.base_branch),
            Action::Worktree(WorktreeAction::ConfirmUnmerged),
            Appearance::Checkbox {
                checked: *confirm_unmerged,
            },
        )]);
    }
    rows.push(vec![
        label("", Appearance::LabelSized),
        button(agent_team::CANCEL, Action::Worktree(WorktreeAction::Cancel)),
        control(
            agent_team::REMOVE,
            Action::Worktree(WorktreeAction::ConfirmRemove {
                path: reviewed.path.clone(),
                // What the person saw is what the daemon checks: a list that changed since
                // is refused.
                confirmed_changes: status.changes.clone(),
                close_agent: status.agent_on_board,
                delete_branch: *delete_branch,
                confirm_unmerged: *confirm_unmerged,
            }),
            Appearance::Danger,
        ),
    ]);
    Some(rows)
}
