//! The close dialog's team part: the team stops first, and its clean worktrees can go with
//! the workspace.

use super::*;
use daedalus_proto::agent_team::WorktreeStatus;
use daedalus_ui::layout::overlays::{
    close_dialog_rect, close_modal_cancel_rect, close_modal_team_rows,
    close_modal_team_worktrees_rect,
};
use daedalus_ui::state::CloseWorkspaceControl;

fn status(agent: &str, uncommitted: u32) -> WorktreeStatus {
    WorktreeStatus {
        path: format!("/w/{agent}").into(),
        branch: format!("team/{agent}"),
        base_branch: "master".into(),
        agent: agent.into(),
        agent_on_board: true,
        uncommitted,
        changes: (0..uncommitted).map(|n| format!("file-{n}.rs")).collect(),
        ahead: 0,
        merged: true,
        error: None,
    }
}

/// Opens the close dialog for the only workspace and returns the ticket of its team read.
fn open_close_dialog(w: &mut Workbench, id: WorkspaceId) -> uuid::Uuid {
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    let ticket = w.commands.try_iter().find_map(|command| match command {
        UiCommand::CloseWorkspaceTeam {
            workspace_id,
            ticket,
        } if workspace_id == id => Some(ticket),
        _ => None,
    });
    ticket.expect("the dialog reads the team of the workspace it closes")
}

fn answer(
    w: &mut Workbench,
    id: WorkspaceId,
    ticket: uuid::Uuid,
    team_running: bool,
    worktrees: Vec<WorktreeStatus>,
) {
    w.app.handle_daemon_event(UiEvent::CloseWorkspaceTeam {
        workspace_id: id,
        ticket,
        team_running,
        worktrees: Box::new(Ok(worktrees)),
    });
}

fn close_command(w: &Workbench) -> UiCommand {
    let command = w.command();
    assert!(
        matches!(command, UiCommand::CloseWorkspace { .. }),
        "{command:?}"
    );
    command
}

#[test]
fn closing_a_workspace_with_a_team_offers_to_remove_clean_worktrees() {
    let mut w = Workbench::new();
    let ws = workspace("Team workspace");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    while !w.idle() {}

    let ticket = open_close_dialog(&mut w, id);
    // Nothing about the team shows before the read answers.
    assert_eq!(w.app.state.close_modal.team_rows(), 0);
    answer(
        &mut w,
        id,
        ticket,
        true,
        vec![
            status("builder-1", 0),
            status("builder-2", 0),
            status("reviewer", 2),
        ],
    );

    let modal = &w.app.state.close_modal;
    let dialog = close_dialog_rect(1440., 900., 1., modal);
    let rows: Vec<(String, bool)> = close_modal_team_rows(dialog, modal, 1.)
        .into_iter()
        .map(|(_, text, checkbox)| (text, checkbox))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "Stops the team and closes its terminals first.".into(),
                false
            ),
            ("Remove 2 clean worktrees".into(), true),
            ("Ignored files in them are deleted too.".into(), false),
            (
                "reviewer's worktree has 2 uncommitted changes and is kept.".into(),
                false
            ),
        ]
    );
    // The checkbox is on by default, and every team row sits above the buttons.
    assert!(modal.remove_clean_team_worktrees);
    let cancel = close_modal_cancel_rect(dialog, 1.);
    for (rect, ..) in close_modal_team_rows(dialog, modal, 1.) {
        assert!(dialog.contains(rect.x, rect.y) && rect.bottom() < cancel.y);
    }
    assert!(CloseWorkspaceControl::TeamWorktrees.enabled(modal, true));
    let checkbox = close_modal_team_worktrees_rect(dialog, modal, 1.).unwrap();
    assert!(dialog.contains(checkbox.x, checkbox.bottom()));

    // A read that is not this dialog's changes nothing.
    answer(&mut w, id, uuid::Uuid::new_v4(), false, Vec::new());
    assert_eq!(w.app.state.close_modal.clean_team_worktrees(), 2);

    // Unticked, the close keeps them; ticked again, it removes them.
    w.app
        .handle_ui_action(UiAction::CloseModalToggleTeamWorktrees);
    assert!(!w.app.state.close_modal.removes_clean_team_worktrees());
    w.app
        .handle_ui_action(UiAction::CloseModalToggleTeamWorktrees);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    let UiCommand::CloseWorkspace {
        id: closed,
        remove_clean_team_worktrees,
        ..
    } = close_command(&w)
    else {
        unreachable!()
    };
    assert_eq!(closed, id);
    assert!(remove_clean_team_worktrees);
}

#[test]
fn closing_a_workspace_without_clean_team_worktrees_removes_none() {
    let mut w = Workbench::new();
    let ws = workspace("No team");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    while !w.idle() {}

    let ticket = open_close_dialog(&mut w, id);
    answer(&mut w, id, ticket, false, vec![status("builder-1", 1)]);
    let modal = &w.app.state.close_modal;
    assert_eq!(modal.team_note(), None);
    assert_eq!(modal.team_worktrees_label(), None);
    // Without the checkbox, nothing says ignored files go.
    let dialog = close_dialog_rect(1440., 900., 1., modal);
    assert!(
        close_modal_team_rows(dialog, modal, 1.)
            .iter()
            .all(|(_, text, _)| !text.starts_with("Ignored files"))
    );
    assert!(!CloseWorkspaceControl::TeamWorktrees.enabled(modal, true));
    // The checkbox is on, but there is nothing clean for it to remove.
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    let UiCommand::CloseWorkspace {
        remove_clean_team_worktrees,
        ..
    } = close_command(&w)
    else {
        unreachable!()
    };
    assert!(!remove_clean_team_worktrees);
}

#[test]
fn one_clean_team_worktree_says_its_ignored_files_go_too() {
    let mut w = Workbench::new();
    let ws = workspace("One worktree");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    while !w.idle() {}

    let ticket = open_close_dialog(&mut w, id);
    answer(&mut w, id, ticket, false, vec![status("builder-1", 0)]);
    let modal = &w.app.state.close_modal;
    let dialog = close_dialog_rect(1440., 900., 1., modal);
    let rows: Vec<(String, bool)> = close_modal_team_rows(dialog, modal, 1.)
        .into_iter()
        .map(|(_, text, checkbox)| (text, checkbox))
        .collect();
    assert_eq!(
        rows,
        [
            ("Remove 1 clean worktree".into(), true),
            ("Ignored files in it are deleted too.".into(), false),
        ]
    );
}

#[test]
fn close_dialog_lists_worktrees_ahead_of_base() {
    let mut w = Workbench::new();
    let ws = workspace("Ahead of base");
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    while !w.idle() {}
    let ticket = open_close_dialog(&mut w, id);
    let mut ahead = status("reviewer", 0);
    ahead.ahead = 3;
    answer(
        &mut w,
        id,
        ticket,
        false,
        vec![status("builder-1", 0), ahead, status("builder-2", 1)],
    );
    let modal = &w.app.state.close_modal;
    // Only the first is clean: it is the one the close removes.
    assert_eq!(modal.clean_team_worktrees(), 1);
    assert_eq!(
        modal.kept_team_worktrees(),
        [
            "reviewer's worktree has 3 commits ahead of master and is kept.",
            "builder-2's worktree has 1 uncommitted change and is kept.",
        ]
    );
}
