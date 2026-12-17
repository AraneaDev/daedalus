//! Answers to a lead's agent requests, and the Worktrees section: its read with every board
//! refresh, its removals, and the replies that come back.

use super::DaedalusApp;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_team::{self, Reply, WorktreeStatus};
use daedalus_proto::board_copy;
use daedalus_ui::agent_board::{
    self, Action, ComposeBox, Popover, RequestAction, WorktreeAction, WorktreeRemoval,
};
use daedalus_ui::bridge::UiCommand;
use uuid::Uuid;

/// The terminal size a requested agent's terminal opens at, as for any started agent.
const TERMINAL_COLS: u16 = 80;
const TERMINAL_ROWS: u16 = 24;

impl DaedalusApp {
    pub(super) fn activate_request(&mut self, action: RequestAction, visible: bool) {
        if !visible {
            return;
        }
        let panel = &mut self.state.agent_board;
        match action {
            RequestAction::Start(id) => {
                // One answer at a time from the rows, none to a request the Start dialog is
                // answering, and only to a request the board still lists.
                if panel.request_answer.is_some()
                    || panel.answering_request(id)
                    || !panel.request_waits(id)
                {
                    return;
                }
                let Some(workspace_id) = panel.workspace else {
                    return;
                };
                self.answer_request(
                    id,
                    ActionRequest::AgentRequestStart {
                        workspace_id,
                        request: id,
                        agent: None,
                        cols: TERMINAL_COLS,
                        rows: TERMINAL_ROWS,
                    },
                );
            }
            RequestAction::Decline(id) => {
                if panel.answering_request(id) || !panel.request_waits(id) {
                    return;
                }
                panel.decline_draft = Some((id, String::new()));
                panel.decline_error = None;
                panel.set_box(ComposeBox::Decline, String::new());
                panel.focused = Some(Action::AgentRequest(RequestAction::ReasonField));
            }
            RequestAction::ReasonField => {
                if panel.decline_draft.is_some() {
                    panel.focused = Some(Action::AgentRequest(RequestAction::ReasonField));
                }
            }
            RequestAction::SetReason(text) => {
                if panel.decline_draft.is_some() {
                    panel.set_box(ComposeBox::Decline, String::new());
                    panel.compose_insert(ComposeBox::Decline, &text);
                    panel.focused = Some(Action::AgentRequest(RequestAction::ReasonField));
                }
            }
            RequestAction::SendDecline => {
                let Some((id, reason)) = panel.decline_draft.clone() else {
                    return;
                };
                if panel.request_answer.is_some() || panel.answering_request(id) {
                    return;
                }
                if !panel.request_waits(id) {
                    panel.decline_draft = None;
                    panel.focused = Some(panel.region_focus());
                    return;
                }
                let Some(workspace_id) = panel.workspace else {
                    return;
                };
                let reason = Some(reason.trim().to_string()).filter(|reason| !reason.is_empty());
                self.answer_request(
                    id,
                    ActionRequest::AgentRequestDecline {
                        workspace_id,
                        request: id,
                        reason,
                    },
                );
            }
            RequestAction::CancelDecline => {
                if let Some((id, _)) = panel.decline_draft.take() {
                    panel.decline_error = None;
                    panel.focused = Some(Action::AgentRequest(RequestAction::Decline(id)));
                }
            }
        }
    }

    fn answer_request(&mut self, request: Uuid, action: ActionRequest) {
        if let Some(ticket) = self.send_team(action) {
            self.state.agent_board.request_answer = Some((ticket, request));
        }
    }

    pub(super) fn activate_worktree(&mut self, action: WorktreeAction, visible: bool) {
        if !visible {
            return;
        }
        let panel = &mut self.state.agent_board;
        match action {
            WorktreeAction::Toggle => {
                panel.worktrees_open = !panel.worktrees_open;
                panel.focused = Some(Action::Worktree(WorktreeAction::Toggle));
            }
            WorktreeAction::Remove(path) => {
                let Some(status) = listed_at(panel, &path) else {
                    return;
                };
                panel.worktree_removal = Some(WorktreeRemoval {
                    reviewed: (&status).into(),
                    delete_branch: false,
                    confirm_unmerged: false,
                });
                panel.popover = Some(Popover::RemoveWorktree);
                // Cancel first, so a second Enter removes nothing.
                panel.focused = Some(Action::Worktree(WorktreeAction::Cancel));
            }
            WorktreeAction::DeleteBranch => {
                if let Some(removal) = removal(panel) {
                    removal.delete_branch = !removal.delete_branch;
                    removal.confirm_unmerged &= removal.delete_branch;
                    panel.focused = Some(Action::Worktree(WorktreeAction::DeleteBranch));
                }
            }
            WorktreeAction::ConfirmUnmerged => {
                if let Some(removal) = removal(panel).filter(|removal| removal.delete_branch) {
                    removal.confirm_unmerged = !removal.confirm_unmerged;
                    panel.focused = Some(Action::Worktree(WorktreeAction::ConfirmUnmerged));
                }
            }
            WorktreeAction::Cancel => {
                if let Some(removal) = removal(panel) {
                    let path = removal.reviewed.path.clone();
                    panel.worktree_removal = None;
                    panel.popover = None;
                    panel.focused = Some(Action::Worktree(WorktreeAction::Remove(path)));
                } else if std::mem::take(&mut panel.confirm_remove_clean) {
                    panel.focused = Some(Action::Worktree(WorktreeAction::RemoveAllClean));
                }
            }
            WorktreeAction::ConfirmRemove {
                path,
                confirmed_changes,
                close_agent,
                delete_branch,
                confirm_unmerged,
            } => {
                let Some(status) = listed_at(panel, &path) else {
                    return;
                };
                let reviewed = agent_team::ReviewedWorktree::from(&status);
                if removal(panel).is_none_or(|removal| removal.reviewed != reviewed) {
                    return;
                }
                // An unmerged branch goes only once the person ticked that it may.
                if delete_branch && !status.merged && !confirm_unmerged {
                    panel.focused = Some(Action::Worktree(WorktreeAction::ConfirmUnmerged));
                    return;
                }
                let Some(workspace_id) = panel.workspace.filter(|_| panel.worktree_write.is_none())
                else {
                    return;
                };
                panel.popover = None;
                panel.worktree_removal = None;
                panel.focused = Some(Action::Worktree(WorktreeAction::Toggle));
                self.state.agent_board.worktree_write =
                    self.send_team(ActionRequest::TeamWorktreeRemove {
                        workspace_id,
                        path,
                        reviewed_worktree: Some(reviewed),
                        confirmed_changes,
                        close_agent,
                        delete_branch,
                        confirm_unmerged,
                    });
            }
            WorktreeAction::RemoveAllClean => {
                if agent_board::removable_worktrees(panel) > 0 {
                    panel.confirm_remove_clean = true;
                    panel.focused = Some(Action::Worktree(WorktreeAction::Cancel));
                }
            }
            WorktreeAction::ConfirmRemoveAllClean => {
                if !panel.confirm_remove_clean || panel.worktree_write.is_some() {
                    return;
                }
                let Some(workspace_id) = panel.workspace else {
                    return;
                };
                panel.confirm_remove_clean = false;
                panel.focused = Some(Action::Worktree(WorktreeAction::Toggle));
                self.state.agent_board.worktree_write =
                    self.send_team(ActionRequest::TeamWorktreeRemoveClean { workspace_id });
            }
            WorktreeAction::CopyPath(path) => {
                self.copy_board_text(path.display().to_string(), agent_team::PATH_COPIED);
            }
        }
    }

    /// Reads the team's worktrees, quietly: with every board refresh, one read at a time.
    pub(super) fn read_team_worktrees(&mut self) {
        let panel = &self.state.agent_board;
        let Some(workspace_id) = panel.workspace else {
            return;
        };
        if panel.worktrees_pending.is_some() {
            return;
        }
        let ticket = Uuid::new_v4();
        let scope = panel.scope.clone();
        if self.send_command(UiCommand::AgentTeam {
            workspace_id,
            ticket,
            request: ActionRequest::TeamWorktrees { workspace_id },
            scope,
        }) {
            self.state.agent_board.worktrees_pending = Some(ticket);
        }
    }

    /// Takes in a reply this module asked for. Returns whether `ticket` was one of them.
    pub(super) fn receive_team_answer(
        &mut self,
        ticket: Uuid,
        result: &Result<Reply, String>,
    ) -> bool {
        let panel = &mut self.state.agent_board;
        if panel.worktrees_pending == Some(ticket) {
            panel.worktrees_pending = None;
            match result {
                Ok(Reply::Worktrees { worktrees }) => self.apply_worktrees(worktrees.clone()),
                Ok(_) => {}
                // A failed read keeps the list shown and says why; the same failure again
                // changes nothing.
                Err(error) => {
                    if panel.worktrees_error.as_ref() != Some(error) {
                        panel.worktrees_error = Some(error.clone());
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if panel.worktree_write == Some(ticket) {
            panel.worktree_write = None;
            match result {
                Err(error) => panel.notice = Some((error.clone(), true)),
                // Remove all clean says what it kept, and why.
                Ok(Reply::Removed { kept, .. }) => {
                    if let Some(kept) = board_copy::worktrees_kept(kept) {
                        panel.notice = Some((kept, false));
                    }
                }
                Ok(_) => {}
            }
            // Removed or refused, the list and the board may have changed.
            self.read_team_worktrees();
            self.refresh_after_team_change();
            self.request_redraw();
            return true;
        }
        let Some((_, request)) = panel.request_answer.filter(|(sent, _)| *sent == ticket) else {
            return false;
        };
        panel.request_answer = None;
        // A start that failed leaves the request waiting, with why. One that started but
        // could not record the team or send the goal still says so.
        let (failed, note) = match result {
            Ok(Reply::Started {
                outcomes,
                goal_error,
                team_error,
                ..
            }) => (
                outcomes
                    .iter()
                    .find(|outcome| outcome.error.is_some())
                    .map(|outcome| agent_team::outcome_line(outcome, false)),
                {
                    let notes: Vec<String> = goal_error
                        .as_deref()
                        .map(agent_team::goal_not_sent)
                        .into_iter()
                        .chain(team_error.clone())
                        .collect();
                    (!notes.is_empty()).then(|| notes.join(" "))
                },
            ),
            Ok(_) => (None, None),
            Err(error) => (Some(error.clone()), None),
        };
        match failed {
            Some(error) => panel.notice = Some((error, true)),
            None => {
                self.forget_request(request);
                if let Some(note) = note {
                    self.state.agent_board.notice = Some((note, true));
                }
            }
        }
        // Answered or not, the late reply still brings the board up to date.
        self.refresh_after_team_change();
        self.request_redraw();
        true
    }

    /// Takes an answered request off the board until the next read confirms it, moving
    /// focus that was on its row to the next row, else the one before, else the region.
    pub(super) fn forget_request(&mut self, request: Uuid) {
        let panel = &self.state.agent_board;
        let on_row = panel
            .focused
            .as_ref()
            .is_some_and(|focused| panel.on_request_row(request, focused));
        let next = panel
            .request_row_control(request)
            .and_then(|control| agent_board::needs_you_neighbour(&self.state, &control));
        let panel = &mut self.state.agent_board;
        if let Some(board) = panel.snapshot.as_mut() {
            board.agent_requests.retain(|asked| asked.id != request);
        }
        if panel
            .decline_draft
            .as_ref()
            .is_some_and(|(asked, _)| *asked == request)
        {
            panel.decline_draft = None;
        }
        if on_row {
            panel.focused = Some(next.unwrap_or_else(|| panel.region_focus()));
        }
    }

    /// Shows a newly read list. The section opens by itself when a worktree has changes and
    /// closes when all are clean again; otherwise it stays as the person left it. An
    /// unchanged list changes nothing.
    fn apply_worktrees(&mut self, worktrees: Vec<WorktreeStatus>) {
        let panel = &mut self.state.agent_board;
        let recovered = panel.worktrees_error.take().is_some();
        let shown = panel.worktrees.as_ref();
        if shown == Some(&worktrees) {
            if recovered {
                self.request_redraw();
            }
            return;
        }
        let all_clean = |list: &[WorktreeStatus]| list.iter().all(agent_team::is_clean);
        if shown.map(|shown| all_clean(shown)) != Some(all_clean(&worktrees)) {
            panel.worktrees_open = !all_clean(&worktrees);
        }
        // A new registration at the same path needs its own confirmation.
        if let Some(removal) = panel.worktree_removal.as_ref()
            && !worktrees.iter().any(|status| {
                status.path == removal.reviewed.path
                    && agent_team::ReviewedWorktree::from(status) == removal.reviewed
            })
        {
            panel.worktree_removal = None;
            if panel.popover == Some(Popover::RemoveWorktree) {
                panel.popover = None;
                panel.focused = Some(Action::Worktree(WorktreeAction::Toggle));
            }
        }
        if worktrees.is_empty() {
            panel.confirm_remove_clean = false;
        }
        panel.worktrees = Some(worktrees);
        self.request_redraw();
    }
}

fn listed_at(panel: &agent_board::AgentBoard, path: &std::path::Path) -> Option<WorktreeStatus> {
    listed(panel)
        .iter()
        .find(|status| status.path == path)
        .cloned()
}

fn listed(panel: &agent_board::AgentBoard) -> &[WorktreeStatus] {
    panel.worktrees.as_deref().unwrap_or_default()
}

/// The removal the open confirmation asks about.
fn removal(panel: &mut agent_board::AgentBoard) -> Option<&mut WorktreeRemoval> {
    if panel.popover == Some(Popover::RemoveWorktree) {
        panel.worktree_removal.as_mut()
    } else {
        None
    }
}
