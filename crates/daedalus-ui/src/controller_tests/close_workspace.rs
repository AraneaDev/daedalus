//! The close dialog's team part: the team stops first, and its clean worktrees can go with
//! the workspace.

use super::*;
use daedalus_proto::agent_team::{ReviewedWorktree, WorktreeStatus};
use daedalus_ui::layout::overlays::{
    close_dialog_rect, close_modal_cancel_rect, close_modal_team_rows,
    close_modal_team_worktrees_rect,
};
use daedalus_ui::state::CloseWorkspaceControl;

fn status(agent: &str, uncommitted: u32) -> WorktreeStatus {
    WorktreeStatus {
        registration_id: None,
        agent_pane: None,
        created_at_ms: 0,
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
        team_running: Some(team_running),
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
    assert_eq!(
        w.app.state.close_modal.team_note(),
        Some("Checking team status…")
    );
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
    assert!(CloseWorkspaceControl::Cancel.enabled(&w.app.state.close_modal, true));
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
    assert!(w.app.state.close_modal.reviewed_team_worktrees().is_empty());
    w.app
        .handle_ui_action(UiAction::CloseModalToggleTeamWorktrees);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    let UiCommand::CloseWorkspace {
        id: closed,
        reviewed_team_worktrees,
        ..
    } = close_command(&w)
    else {
        unreachable!()
    };
    assert_eq!(closed, id);
    assert_eq!(
        reviewed_team_worktrees,
        vec![
            ReviewedWorktree::from(&status("builder-1", 0)),
            ReviewedWorktree::from(&status("builder-2", 0))
        ]
    );
}

#[test]
fn closing_after_a_failed_team_read_warns_and_ignores_a_cancelled_review() {
    let mut w = Workbench::new();
    let ws = workspace("Unavailable");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let old = open_close_dialog(&mut w, id);
    w.app.handle_ui_action(UiAction::CloseModalCancel);
    assert!(!w.app.state.close_modal.open);
    let ticket = open_close_dialog(&mut w, id);
    answer(&mut w, id, old, false, vec![status("stale", 0)]);
    assert!(!CloseWorkspaceControl::Confirm.enabled(&w.app.state.close_modal, true));
    w.app.handle_daemon_event(UiEvent::CloseWorkspaceTeam {
        workspace_id: id,
        ticket,
        team_running: None,
        worktrees: Box::new(Err("Unavailable".into())),
    });
    let modal = &w.app.state.close_modal;
    assert_eq!(
        modal.team_note(),
        Some("Team status unavailable. Closing stops any running team.")
    );
    assert!(modal.reviewed_team_worktrees().is_empty());
    assert!(CloseWorkspaceControl::Confirm.enabled(modal, true));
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
        reviewed_team_worktrees,
        ..
    } = close_command(&w)
    else {
        unreachable!()
    };
    assert!(reviewed_team_worktrees.is_empty());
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

fn request_group(w: &mut Workbench) -> uuid::Uuid {
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    let UiCommand::PreviewCloseGroup { ticket, .. } = w.command() else {
        panic!("expected linked workspace inspection");
    };
    ticket
}

#[test]
fn close_linked_group_reviews_every_member_and_rejects_stale_replies() {
    use daedalus_proto::{CloseGroupMember, CloseGroupPane, CloseGroupPreview};
    use daedalus_ui::layout::overlays::close_modal_control_rect;
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    let mut ws = workspace("Primary");
    ws.compose_teardown_available = Some(true);
    let primary = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app
        .handle_daemon_event(UiEvent::CloseGroupCapability(true));
    while !w.idle() {}
    let stale = request_group(&mut w);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::CloseModalActivate);
    assert!(!w.app.state.close_modal.open);
    let ticket = request_group(&mut w);
    w.app.handle_daemon_event(UiEvent::CloseGroupPreview {
        ticket: stale,
        result: Ok(None),
    });
    assert_eq!(w.app.state.close_modal.group_read, Some(ticket));
    let preview = CloseGroupPreview {
        epoch: uuid::Uuid::new_v4(),
        primary,
        members: vec![
            CloseGroupMember {
                id: primary,
                name: "Primary".into(),
                root: "/main".into(),
                deferred: false,
                team: None,
                panes: vec![CloseGroupPane {
                    root_pid: Some(42),
                    id: PaneId::new(),
                    role: PaneRole::Runner,
                    status: PaneStatus::Busy,
                }],
            },
            CloseGroupMember {
                id: WorkspaceId::new(),
                name: "Other".into(),
                root: "/other".into(),
                deferred: true,
                team: None,
                panes: vec![],
            },
        ],
    };
    w.app.handle_daemon_event(UiEvent::CloseGroupPreview {
        ticket,
        result: Ok(Some(preview.clone())),
    });
    w.app.handle_ui_action(UiAction::CloseModalToggleCompose);
    w.app
        .handle_ui_action(UiAction::CloseModalToggleTeamWorktrees);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
    let modal = &w.app.state.close_modal;
    assert!(!modal.compose_down && !modal.remove_clean_team_worktrees);
    assert_eq!(
        modal.focused_control(true),
        Some(CloseWorkspaceControl::Cancel)
    );
    assert!(modal.group_lines().join(" ").contains("Busy: 1"));
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 400., 300., 1.25, &mut controls);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Next workspace")
                && node.supports_action(accesskit::Action::Click))
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Close group")
                && !node.supports_action(accesskit::Action::Click))
    );
    let dialog = close_dialog_rect(400., 300., 1.25, modal);
    let next = close_modal_control_rect(CloseWorkspaceControl::Next, dialog, modal, 1.25).unwrap();
    w.app.handle_cursor_moved(next.x + 3., next.y + 3.);
    w.app.click_at(ViewportMetrics {
        size: (400, 300).into(),
        scale_factor: 1.25,
        cell: (10., 20.),
    });
    assert!(
        w.app
            .state
            .close_modal
            .group_lines()
            .join(" ")
            .contains("/other")
    );
    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::ArrowLeft),
        &Key::Named(NamedKey::ArrowLeft),
        None,
        false,
    );
    assert!(!CloseWorkspaceControl::Confirm.enabled(&w.app.state.close_modal, true));
    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::ArrowRight),
        &Key::Named(NamedKey::ArrowRight),
        None,
        false,
    );
    w.app
        .handle_ui_action(UiAction::CloseModalCycleFocus(false));
    w.app.handle_ui_action(UiAction::CloseModalActivate);
    assert!(
        matches!(w.command(),UiCommand::CloseWorkspaceGroup {preview:reviewed} if reviewed == preview)
    );
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
}

#[test]
fn close_linked_group_failure_cannot_fall_back_to_ordinary_close() {
    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![workspace("Primary")]));
    w.app
        .handle_daemon_event(UiEvent::CloseGroupCapability(true));
    while !w.idle() {}
    let ticket = request_group(&mut w);
    w.app.handle_daemon_event(UiEvent::CloseGroupPreview {
        ticket,
        result: Err("Review failed".into()),
    });
    assert!(!w.app.state.close_modal.open);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
    let ticket = request_group(&mut w);
    w.app.handle_daemon_event(UiEvent::CloseGroupPreview {
        ticket,
        result: Ok(None),
    });
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(w.idle());
    let modal = &mut w.app.state.close_modal;
    assert!(modal.receive_team(modal.team_read.unwrap(), Some(false), Ok(vec![])));
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    close_command(&w);
}

#[test]
fn close_linked_group_stop_warning_survives_queued_commands_on_disconnect() {
    let mut w = Workbench::new();
    let warning = "Workspace group closed. A terminal stop could not be verified.";
    w.app.handle_daemon_event(UiEvent::Toast {
        message: warning.into(),
        is_error: true,
    });
    w.app.handle_daemon_event(UiEvent::UnsentCommands);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    let (message, is_error, _) = w.app.state.toast.current.as_ref().unwrap();
    assert!(*is_error);
    assert!(message.starts_with(warning));
    assert!(message.contains("Pending commands were not sent."));
}

#[test]
fn queued_terminal_input_warns_before_disconnect_without_an_existing_toast() {
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::UnsentCommands);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    let (message, is_error, _) = w.app.state.toast.current.as_ref().unwrap();
    assert!(*is_error);
    assert_eq!(message, "Connection lost. Pending commands were not sent.");
}
