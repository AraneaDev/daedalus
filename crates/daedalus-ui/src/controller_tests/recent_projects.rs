use super::*;

fn recent_project(name: &str, root: &str, has_setup: bool) -> daedalus_proto::RecentProject {
    daedalus_proto::RecentProject {
        name: name.into(),
        root_dir: root.into(),
        last_used: 1,
        has_setup,
    }
}

fn form_folder(w: &Workbench) -> String {
    w.app
        .state
        .workspace_form
        .value(daedalus_ui::workspace_form::Control::Folder)
        .unwrap()
        .to_owned()
}

#[test]
fn startup_without_dir_never_uses_working_directory() {
    // The workbench config carries a folder, as a stale working directory would.
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    assert!(w.app.state.workspace_form.open);
    assert_eq!(form_folder(&w), "");
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert_eq!(form_folder(&w), "/home/dev");
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));

    let mut w = Workbench::new();
    w.app.config.bootstrap_explicit_dir = true;
    w.app.config.initial_dir = "/p".into();
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert_eq!(form_folder(&w), "/p");
}

#[test]
fn recent_refresh_preserves_the_workspace_draft_and_ignores_a_stale_dialog_reply() {
    use daedalus_ui::workspace_form::Control;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    let mut w = Workbench::new();
    let cached = recent_project("Cached project", "/cached", false);
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![cached.clone()]));
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let earlier = w.app.state.workspace_form.session();
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session }) if session == earlier)
    );
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let session = w.app.state.workspace_form.session();
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session: queued }) if queued == session)
    );
    w.app
        .state
        .workspace_form
        .set_value(Control::Folder, "/draft");
    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session: earlier,
        result: Ok(vec![recent_project("Stale project", "/stale", false)]),
    });
    assert_eq!(
        w.app.state.workspace_form.recent_message(),
        Some("Loading recent projects…")
    );
    assert_eq!(
        w.app.state.workspace_form.recent(),
        std::slice::from_ref(&cached)
    );

    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session,
        result: Err("Fixture unavailable".into()),
    });
    let form = &mut w.app.state.workspace_form;
    assert_eq!(
        form.recent_message(),
        Some("Could not load recent projects.")
    );
    assert!(form.error.is_none());
    assert_eq!(form.recent(), std::slice::from_ref(&cached));
    form.set_focus(Control::RetryRecent);
    let retry = form.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
    w.app.handle_workspace_form(retry);
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::RefreshRecentProjects { session: queued }) if queued == session)
    );
    assert_eq!(w.app.state.workspace_form.focus, Control::Folder);
    assert_eq!(form_folder(&w), "/draft");
    assert_eq!(
        w.app.state.workspace_form.recent(),
        std::slice::from_ref(&cached)
    );

    let fresh = recent_project("Fresh project", "/fresh", false);
    w.app.handle_daemon_event(UiEvent::RecentProjectsFinished {
        session,
        result: Ok(vec![fresh.clone()]),
    });
    assert_eq!(w.app.state.workspace_form.recent_message(), None);
    assert_eq!(w.app.state.workspace_form.recent(), &[fresh]);
    assert_eq!(form_folder(&w), "/draft");
}

#[test]
fn workspace_recent_projects_scroll_with_wheel_and_thumb() {
    use daedalus_ui::workspace_form::Control;

    let mut w = Workbench::new();
    let form = &mut w.app.state.workspace_form;
    form.begin(std::path::Path::new("/projects"));
    form.set_recent(
        (0..8)
            .map(|i| daedalus_proto::RecentProject {
                name: format!("Project {i}"),
                root_dir: format!("/projects/{i}").into(),
                last_used: 100 - i,
                has_setup: false,
            })
            .collect(),
    );
    let metrics = ViewportMetrics {
        size: (800, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let modal = form.modal_rect(800., 600., 1.);
    let visible = |app: &DaedalusApp, index| {
        app.state
            .workspace_form
            .controls(modal)
            .into_iter()
            .any(|(control, _)| control == Control::Recent(index))
    };
    let viewport = form.recent_viewport(modal).unwrap();
    w.app.pointer.position = (viewport.x + 10., viewport.y + 10.);
    w.app
        .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
    assert!(!visible(&w.app, 0));
    assert!(visible(&w.app, 5));
    let (track, thumb) = w.app.state.workspace_form.recent_scrollbar(modal).unwrap();
    let x = track.x - 2.;
    w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
    w.app.click_at(metrics);
    w.app.move_pointer(x, track.bottom(), Some(metrics));
    assert!(visible(&w.app, 7));
    w.app.pointer.end_drag();
    w.app.pointer.position = (x, track.y + 1.);
    w.app.click_at(metrics);
    assert!(visible(&w.app, 0));
    assert_eq!(w.app.state.workspace_form.focus, Control::Folder);
}

#[test]
fn worktree_checkouts_scroll_and_open_the_clicked_path() {
    for (height, capacity) in [(493, 3), (600, 4)] {
        let mut w = Workbench::new();
        w.app.state.daemon_features.worktree_discovery = true;
        w.app.state.worktree_modal.open();
        let session = w.app.state.worktree_modal.session();
        w.app.handle_daemon_event(UiEvent::WorktreesDiscovered {
            session,
            result: Ok((0..7)
                .map(|index| daedalus_proto::GitWorktreeInfo {
                    path: format!("/project/checkouts/{index}").into(),
                    branch: Some(format!("topic-{index}")),
                    head: "revision".into(),
                    is_primary: index == 0,
                    is_detached: false,
                })
                .collect()),
        });
        let metrics = ViewportMetrics {
            size: (816, height).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let list = w.app.worktree_list_layout(metrics);
        assert_eq!(list.visible, 0..capacity);
        w.app.pointer.position = (list.viewport.x + 3., list.viewport.y + 3.);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
        let list = w.app.worktree_list_layout(metrics);
        assert_eq!(list.visible, 1..1 + capacity);
        let (track, thumb) = list.scrollbar.unwrap();
        w.app.pointer.position = (track.x + 1., thumb.y + thumb.height / 2.);
        w.app.click_at(metrics);
        w.app
            .move_pointer(track.x + 1., track.bottom(), Some(metrics));
        w.app.pointer.end_drag();
        let list = w.app.worktree_list_layout(metrics);
        assert_eq!(list.visible, 7 - capacity..7);
        let row = list.row(6);
        w.app.pointer.position = (row.x + 3., row.y + 3.);
        w.app.click_at(metrics);
        assert!(
            matches!(w.command(), UiCommand::CreateWorkspace { root_dir, .. }
        if root_dir == std::path::Path::new("/project/checkouts/6"))
        );
    }
}

#[test]
fn worktree_tab_reaches_the_checkout_list_and_reverse_tab_reaches_cancel() {
    use winit::keyboard::ModifiersState;

    let mut w = Workbench::new();
    w.app.state.daemon_features.worktree_discovery = true;
    let modal = &mut w.app.state.worktree_modal;
    modal.open();
    modal.repository = Some("/project".into());
    modal.worktrees = (1..=2)
        .map(|index| daedalus_proto::GitWorktreeInfo {
            path: format!("/project/checkouts/{index}").into(),
            branch: Some(format!("topic-{index}")),
            head: "revision".into(),
            is_primary: false,
            is_detached: false,
        })
        .collect();
    let press = |w: &mut Workbench, key, mods| {
        w.app.handle_ui_action(daedalus_ui::input::translate_key(
            &Key::Named(key),
            None,
            mods,
            false,
            true,
            false,
            false,
            false,
        ));
    };
    press(&mut w, NamedKey::Tab, ModifiersState::empty());
    press(&mut w, NamedKey::Tab, ModifiersState::empty());
    press(&mut w, NamedKey::ArrowDown, ModifiersState::empty());
    press(&mut w, NamedKey::Enter, ModifiersState::empty());
    assert!(
        matches!(w.commands.try_recv(), Ok(UiCommand::CreateWorkspace { root_dir, .. })
        if root_dir == std::path::Path::new("/project/checkouts/2"))
    );

    w.app.state.worktree_modal.open();
    press(&mut w, NamedKey::Tab, ModifiersState::SHIFT);
    press(&mut w, NamedKey::Enter, ModifiersState::empty());
    assert!(!w.app.state.worktree_modal.open);
}

#[test]
fn worktree_submission_waits_for_the_daemon_and_preserves_the_branch() {
    let mut w = Workbench::new();
    let modal = &mut w.app.state.worktree_modal;
    modal.open();
    let session = modal.session();
    modal.repository = Some("/project".into());
    modal.branch_input = "feature/health".into();
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace { session: queued, branch, .. }
        if queued == session && branch == "feature/health")
    );
    assert!(w.app.state.worktree_modal.open);
    assert!(!w.app.state.can_create_worktree());
    assert_eq!(
        w.app.state.worktree_modal.submission_status(),
        Some(("Creating worktree…", false))
    );
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(w.commands.try_recv().is_err());
    w.app.handle_daemon_event(UiEvent::WorktreeSubmission {
        session,
        result: Err("Branch already exists.".into()),
    });
    assert!(w.app.state.worktree_modal.open);
    assert_eq!(w.app.state.worktree_modal.branch_input, "feature/health");
    assert_eq!(
        w.app.state.worktree_modal.submission_status(),
        Some(("Branch already exists.", true))
    );
    w.app.handle_ui_action(UiAction::WorktreeSelectBranch(
        daedalus_proto::actions_v2::BranchIntent::Existing,
    ));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace { session: queued, branch, intent, .. }
        if queued == session && branch == "feature/health" && intent == Some(daedalus_proto::actions_v2::BranchIntent::Existing))
    );
    let mut created = workspace("Health checkout");
    created.root_dir = "/repo/feature-health".into();
    let id = created.id;
    w.app.handle_daemon_event(UiEvent::WorktreeSubmission {
        session,
        result: Ok(created),
    });
    assert!(!w.app.state.worktree_modal.open);
    assert_eq!(w.app.state.active_workspace_id, Some(id));
    assert!(
        matches!(&w.app.state.toast.current, Some((message, false, _)) if message == "Worktree opened · /repo/feature-health")
    );
}

#[test]
fn worktree_fallback_uses_folder_suggestion() {
    let mut w = Workbench::new();
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: Some("/home/dev".into()),
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("topic".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::CreateWorktreeWorkspace { repo_dir, branch, intent, .. }
            if repo_dir == std::path::Path::new("/home/dev")
                && branch == "topic"
                && intent.is_none()
    ));
    w.app.handle_ui_action(UiAction::WorktreeModalCancel);
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    assert_eq!(
        w.app.state.worktree_modal.repository_context().as_deref(),
        Some("/home/dev")
    );
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("main".into()));
    w.app.handle_ui_action(UiAction::WorktreeCycleFocus(false));
    w.app.handle_ui_action(UiAction::WorktreeMoveBranch(1));
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("a".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(matches!(
        w.command(),
        UiCommand::CreateWorktreeWorkspace { branch, intent, .. }
            if branch == "main" && intent == Some(daedalus_proto::actions_v2::BranchIntent::Existing)
    ));
}

/// A freshly started UI: it never saw `/project` open, and the daemon lists it as recent.
fn start_screen_with_recent(w: &mut Workbench, has_setup: bool) {
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: None,
        project_setups: true,
        recent_projects: true,
        agent_board: false,
    });
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![]));
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![
            recent_project("Project", "/project", has_setup),
            recent_project("Other", "/other", false),
        ]));
    assert!(matches!(
        w.commands.try_recv(),
        Ok(UiCommand::RefreshRecentProjects { .. })
    ));
    assert_eq!(w.app.state.workspace_form.recent().len(), 2);
}

/// Reopens the first recent project and answers with the workspace the daemon created.
fn reopen_first(
    w: &mut Workbench,
    setup: Option<Vec<daedalus_ui::assignments::Assignment>>,
) -> WorkspaceInfo {
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace {
        session,
        name,
        root_dir,
    } = w.command()
    else {
        panic!("expected workspace creation")
    };
    assert_eq!(
        (name.as_str(), root_dir.as_path()),
        ("Project", std::path::Path::new("/project"))
    );
    assert!(w.app.state.workspace_form.submitting());
    assert!(!w.app.state.setup_review.open);
    let mut ws = workspace("Project");
    ws.setup = setup;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    ws
}

#[test]
fn reopen_with_setup_creates_and_launches_agents_only() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    // The setup only arrives on the workspace the daemon creates.
    let ws = reopen_first(&mut w, Some(stored_setup()));
    assert!(!w.app.state.workspace_form.open);
    let UiCommand::LaunchStoredSetup { workspace_id, .. } = w.command() else {
        panic!("expected a launch without saving setup")
    };
    assert_eq!(workspace_id, ws.id);
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    assert_eq!(w.app.state.active_workspace_id, Some(ws.id));
    assert!(!w.app.state.setup_review.open);
}

#[test]
fn dismissed_recent_reopen_registers_the_workspace_without_launching_or_selecting_it() {
    for setup in [Some(stored_setup()), None] {
        use daedalus_ui::workspace_form::Control;
        let mut w = Workbench::new();
        start_screen_with_recent(&mut w, true);
        let current = workspace("Current");
        let current_id = current.id;
        w.app
            .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![current]));
        w.commands.try_iter().for_each(drop);
        w.app.state.workspace_form.set_focus(Control::Recent(0));
        w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
        let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
            panic!("expected workspace creation");
        };
        w.app.workspace_form_key(&Key::Named(NamedKey::Escape));
        w.app.open_workspace_settings();
        assert!(w.app.state.settings.open);
        w.commands.try_iter().for_each(drop);

        let mut created = workspace("Project");
        let new_id = created.id;
        created.setup = setup;
        w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
            session,
            workspace: created,
        });
        assert!(
            w.app
                .state
                .workspaces
                .iter()
                .any(|workspace| workspace.id == new_id)
        );
        assert_eq!(w.app.state.active_workspace_id, Some(current_id));
        assert!(w.app.state.settings.open);
        assert!(w.idle());
    }
}

#[test]
fn recent_setup_reply_preserves_navigation_after_a_current_reopen() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let reopened = reopen_first(&mut w, Some(stored_setup()));
    let UiCommand::LaunchStoredSetup { workspace_id, .. } = w.command() else {
        panic!("expected reviewed launch");
    };
    assert_eq!(workspace_id, reopened.id);
    let other = workspace("Other");
    let other_id = other.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![reopened, other]));
    w.app.activate_workspace(other_id);
    w.app.open_workspace_settings();
    assert!(w.app.state.settings.open);
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert!(w.app.state.settings.open);
}

#[test]
fn reopen_whose_created_workspace_has_no_setup_reviews_that_workspace() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_first(&mut w, None);
    let UiCommand::InspectSetup {
        session, root_dir, ..
    } = w.command()
    else {
        panic!("expected the environment review")
    };
    assert_eq!(root_dir, std::path::Path::new("/project"));
    w.app.handle_daemon_event(UiEvent::SetupInspected {
        session,
        result: Ok(inspection()),
    });
    assert!(w.app.state.setup_review.open);
    assert!(!w.app.state.workspace_form.open);
    assert_eq!(w.app.state.setup_review.name, "Project");
    // Opening the review applies to the workspace that already exists.
    w.app.handle_setup_action(SetupAction::Open);
    assert!(matches!(
        w.command(),
        UiCommand::ApplySetup { workspace_id, .. } if workspace_id == ws.id
    ));
}

#[test]
fn reopen_without_setup_opens_review() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, false);
    let projects = w.app.state.workspace_form.recent().to_vec();
    for project in projects {
        w.app
            .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
        let UiCommand::InspectSetup {
            session, root_dir, ..
        } = w.command()
        else {
            panic!("expected the environment review for {}", project.name)
        };
        assert_eq!(root_dir, project.root_dir);
        w.app.handle_daemon_event(UiEvent::SetupInspected {
            session,
            result: Ok(inspection()),
        });
        assert!(w.app.state.setup_review.open);
        assert_eq!(w.app.state.setup_review.name, project.name);
        w.app.handle_setup_action(SetupAction::Cancel);
        w.app.handle_ui_action(UiAction::NewWorkspace);
        assert!(matches!(
            w.commands.try_recv(),
            Ok(UiCommand::RefreshRecentProjects { .. })
        ));
    }
}

#[test]
fn reopen_failures_are_reported_where_the_user_is() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let project = w.app.state.workspace_form.recent()[0].clone();
    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceFailed {
        session,
        message: "occupied".into(),
    });
    let form = &w.app.state.workspace_form;
    assert!(form.open && !form.submitting());
    assert_eq!(form.error.as_deref(), Some("occupied"));
    assert!(form.enabled(Control::Recent(0)));

    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project.clone()));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    let mut ws = workspace("Project");
    ws.setup = Some(stored_setup());
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    assert!(matches!(w.command(), UiCommand::LaunchStoredSetup { .. }));
    w.app.handle_daemon_event(UiEvent::SetupApplied {
        workspace_id: ws.id,
        error: Some("agent missing".into()),
    });
    assert!(!w.app.state.setup_review.open);
    assert!(
        matches!(&w.app.state.toast.current, Some((message, true, _)) if message == "agent missing")
    );

    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.bridge = None;
    w.app
        .handle_workspace_form(WorkspaceFormAction::Reopen(project));
    assert_eq!(
        w.app.state.workspace_form.error.as_deref(),
        Some("Reconnect to open this project.")
    );
}

/// Reopens the first recent project, dismisses the form and opens it again before the
/// daemon answers, then answers with the created workspace.
fn reopen_dismissed_then_form_reopened(
    w: &mut Workbench,
    setup: Option<Vec<daedalus_ui::assignments::Assignment>>,
) -> WorkspaceInfo {
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    assert!(w.app.state.workspace_form.open);
    w.app
        .state
        .workspace_form
        .set_value(Control::Folder, "/newer");
    let mut ws = workspace("Project");
    ws.setup = setup;
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceCreated {
        session,
        workspace: ws.clone(),
    });
    ws
}

#[test]
fn dismissed_reopen_with_setup_leaves_the_newer_form_and_skips_launch() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_dismissed_then_form_reopened(&mut w, Some(stored_setup()));
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == ws.id)
    );
    assert!(w.app.state.workspace_form.open);
    assert_eq!(
        w.app.state.workspace_form.value(Control::Folder),
        Some("/newer")
    );
    assert!(w.idle());
}

#[test]
fn dismissed_reopen_without_setup_does_not_reuse_the_newer_form() {
    use daedalus_ui::workspace_form::Control;
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    let ws = reopen_dismissed_then_form_reopened(&mut w, None);
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == ws.id)
    );
    assert!(w.app.state.workspace_form.open);
    assert!(!w.app.state.workspace_form.submitting());
    assert_eq!(
        w.app.state.workspace_form.value(Control::Folder),
        Some("/newer")
    );
    assert!(!w.app.state.setup_review.open);
    assert!(w.idle());
}

#[test]
fn dismissed_reopen_failure_is_still_reported() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    use daedalus_ui::workspace_form::Control;
    w.app.state.workspace_form.set_focus(Control::Recent(0));
    w.app.workspace_form_key(&Key::Named(NamedKey::Enter));
    let UiCommand::CreateManualWorkspace { session, .. } = w.command() else {
        panic!("expected workspace creation")
    };
    w.app.handle_workspace_form(WorkspaceFormAction::Cancel);
    w.app.handle_ui_action(UiAction::NewWorkspace);
    w.app.handle_daemon_event(UiEvent::ManualWorkspaceFailed {
        session,
        message: "occupied".into(),
    });
    assert!(
        matches!(&w.app.state.toast.current, Some((message, true, _)) if message == "occupied")
    );
}

#[test]
fn reopened_project_is_not_offered_again_while_the_refresh_is_pending() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    reopen_first(&mut w, Some(stored_setup()));
    // Opening the form again keeps the old list until the daemon answers.
    w.app.handle_ui_action(UiAction::NewWorkspace);
    let listed: Vec<_> = w
        .app
        .state
        .workspace_form
        .recent()
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    assert_eq!(listed, ["Other"]);
    // A late answer that still lists the open project cannot bring it back.
    w.app
        .handle_daemon_event(UiEvent::RecentProjectsLoaded(vec![
            recent_project("Project", "/project", true),
            recent_project("Other", "/other", false),
        ]));
    assert_eq!(w.app.state.workspace_form.recent().len(), 1);
}

#[test]
fn recent_list_is_cleared_when_the_daemon_has_no_recent_projects() {
    let mut w = Workbench::new();
    start_screen_with_recent(&mut w, true);
    assert_eq!(w.app.state.workspace_form.recent().len(), 2);
    w.app.handle_daemon_event(UiEvent::DaemonCapabilities {
        persistence_health: None,
        home_dir: None,
        project_setups: false,
        recent_projects: false,
        agent_board: false,
    });
    assert!(w.app.state.workspace_form.recent().is_empty());
}

#[test]
fn worktree_confirmation_requires_current_preview_and_saved_parent() {
    use daedalus_ui::bridge::WorktreeReview;
    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorktreePreviewCapability(true));
    let parent = w.root.path().join("my trees");
    w.app.set_worktree_parent(Some(&parent));
    w.app.state.worktree_modal.open();
    w.app.state.worktree_modal.repository = Some("/project".into());
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("topic".into()));
    let UiCommand::PreviewWorktree {
        ticket,
        parent: saved,
        ..
    } = w.command()
    else {
        panic!("expected preview")
    };
    assert_eq!(saved.as_ref(), Some(&parent));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket,
        result: Ok(WorktreeReview::Destination(
            daedalus_proto::WorktreeDestination {
                parent: Some(parent.clone()),
                expected: parent.join("project/topic"),
            },
        )),
    });
    assert!(w.app.state.can_create_worktree());
    w.app.set_worktree_parent(None);
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    let UiCommand::PreviewWorktree {
        ticket,
        parent: None,
        ..
    } = w.command()
    else {
        panic!("changed preference requires a fresh preview")
    };
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket,
        result: Err("Destination already exists".into()),
    });
    assert!(!w.app.state.can_create_worktree());
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("other".into()));
    let UiCommand::PreviewWorktree { ticket, .. } = w.command() else {
        panic!("expected preview")
    };
    let expected = w.root.path().join("project/other");
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket,
        result: Ok(WorktreeReview::Destination(
            daedalus_proto::WorktreeDestination {
                parent: None,
                expected: expected.clone(),
            },
        )),
    });
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(),UiCommand::CreateWorktreeWorkspace {preview:Some(WorktreeReview::Destination(preview)),..} if preview.parent.is_none() && preview.expected == expected)
    );
    let session = w.app.state.worktree_modal.session();
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("changed".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalBackspace);
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("suffix".into()));
    assert_eq!(w.app.state.worktree_modal.branch_input, "other");
    w.app.handle_daemon_event(UiEvent::WorktreeSubmission {
        session,
        result: Err("Destination changed".into()),
    });
    assert!(!w.app.state.can_create_worktree());
    assert!(matches!(w.command(), UiCommand::PreviewWorktree { branch, .. } if branch == "other"));
}

#[test]
fn worktree_exact_target_uses_host_paths_and_submits_only_the_latest_review() {
    use daedalus_proto::actions_v2::BranchIntent;
    use daedalus_ui::{bridge::WorktreeReview, state::WorktreeControl};
    let mut w = Workbench::new();
    let local_parent = w.root.path().join("local trees");
    w.app.set_worktree_parent(Some(&local_parent));
    w.app
        .handle_daemon_event(UiEvent::WorktreeTargetCapability(true));
    w.app.state.worktree_modal.open();
    w.app.state.worktree_modal.repository = Some(r"C:\project".into());
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("topic".into()));
    assert!(
        matches!(w.command(), UiCommand::PreviewWorktree {target:Some(target), ..} if target.parent.is_none() && target.base.is_none() && target.path.is_none())
    );
    for _ in 0..2 {
        w.app.handle_ui_action(UiAction::WorktreeCycleFocus(false));
    }
    assert_eq!(w.app.state.worktree_modal.focus, WorktreeControl::Base);
    w.app.commit_text("release".into());
    let UiCommand::PreviewWorktree {
        ticket: old,
        target: Some(previous),
        ..
    } = w.command()
    else {
        panic!("missing base preview")
    };
    w.app.handle_ui_action(UiAction::WorktreeCycleFocus(false));
    assert_eq!(w.app.state.worktree_modal.focus, WorktreeControl::Path);
    let path = r"C:\my trees\topic";
    w.app.commit_text(r"C:\my".into());
    assert!(matches!(w.command(), UiCommand::PreviewWorktree { .. }));
    w.app.key_pressed(
        winit::keyboard::KeyCode::Space.into(),
        &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Space),
        Some(" "),
        false,
    );
    assert!(matches!(w.command(), UiCommand::PreviewWorktree { .. }));
    w.app.commit_text(r"trees\topic".into());
    let UiCommand::PreviewWorktree {
        ticket,
        target: Some(target),
        ..
    } = w.command()
    else {
        panic!("missing path preview")
    };
    assert_eq!(target.base.as_deref(), Some("release"));
    assert_eq!(target.path.as_deref(), Some(std::path::Path::new(path)));
    assert_eq!(target.intent, BranchIntent::Create);
    assert!(target.parent.is_none());
    let preview = daedalus_proto::WorktreeTargetPreview {
        source_root: r"C:\project".into(),
        path: path.into(),
        commit: "abcd".repeat(10),
    };
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket: old,
        result: Ok(WorktreeReview::Target {
            target: previous,
            preview: preview.clone(),
        }),
    });
    w.app.handle_ui_action(UiAction::WorktreeActivateFocus);
    assert!(w.idle());
    let review = WorktreeReview::Target {
        target,
        preview: preview.clone(),
    };
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket,
        result: Ok(review.clone()),
    });
    assert_eq!(
        w.app.state.worktree_modal.commit(),
        Some(preview.commit.as_str())
    );
    assert!(w.app.state.can_create_worktree());
    w.app
        .handle_ui_action(UiAction::WorktreeSelectBranch(BranchIntent::Existing));
    assert!(!w.app.state.can_create_worktree());
    assert!(
        matches!(w.command(), UiCommand::PreviewWorktree {target:Some(target),..} if target.intent == BranchIntent::Existing && target.base.is_some())
    );
    w.app.handle_ui_action(UiAction::WorktreeMoveBranch(-1));
    let UiCommand::PreviewWorktree { ticket, .. } = w.command() else {
        panic!("missing intent preview")
    };
    w.app.handle_daemon_event(UiEvent::WorktreePreview {
        ticket,
        result: Ok(review.clone()),
    });
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace {preview:Some(sent), ..} if sent == review)
    );
}
