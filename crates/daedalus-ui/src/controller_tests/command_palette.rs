use super::*;

fn finish_close_review(w: &mut Workbench) {
    let modal = &mut w.app.state.close_modal;
    assert!(modal.receive_team(modal.team_read.unwrap(), Some(false), Ok(vec![])));
}

#[test]
fn command_palette_context_and_shortcuts_prioritize_the_current_view_and_confirm_closing() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    assert_eq!(
        w.app.state.action_palette.commands.first().unwrap().label(),
        "New workspace"
    );
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);

    let mut current = workspace("Command contexts");
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![current.clone()]));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    assert_eq!(
        w.app.state.action_palette.commands.first().unwrap().label(),
        "Search terminal"
    );
    let search = w.app.state.action_palette.commands[0];
    assert_eq!(search.group(), daedalus_ui::state::CommandGroup::Terminal);
    assert_eq!(search.shortcut(false, false), Some("Ctrl+Shift+F"));
    assert_eq!(search.shortcut(true, false), Some("Cmd+F"));
    w.app.handle_ui_action(UiAction::CommandPaletteSetQuery(
        "find terminal text".into(),
    ));
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.search.is_some());
    w.app.handle_ui_action(UiAction::ToggleSearch);

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.terminal_close_modal.target.is_some());
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Cancel,
    ));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    let layout =
        daedalus_ui::layout::picker::action_palette_choices_layout(800., 600., 1., &w.app.state);
    let Some((heading, daedalus_ui::layout::picker::PickerRow::Group(group))) =
        layout.visible_rows().next()
    else {
        panic!("expected terminal group before the close command");
    };
    assert_eq!(group.label(), "Terminal");
    let metrics = ViewportMetrics {
        size: (800, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let click = |app: &mut DaedalusApp, area: daedalus_ui::layout::Rect| {
        app.handle_cursor_moved(area.x + area.width / 2., area.y + area.height / 2.);
        app.click_at(metrics);
    };
    click(&mut w.app, heading);
    assert!(w.app.state.action_palette.open);
    assert!(w.app.state.terminal_close_modal.target.is_none());
    click(
        &mut w.app,
        layout.choice_rect(0).expect("close command visible"),
    );
    assert!(w.app.state.terminal_close_modal.target.is_some());
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Cancel,
    ));
    assert!(
        !w.commands
            .try_iter()
            .any(|message| matches!(message, UiCommand::ClosePaneFromDialog { .. }))
    );

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("agent board".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    let commands = &w.app.state.action_palette.commands;
    assert_eq!(commands[0].label(), "Terminals");
    assert_eq!(commands[0].shortcut(false, true), Some("Ctrl+Shift+G"));
    let settings = commands
        .iter()
        .find(|command| command.label() == "Workspace settings")
        .unwrap();
    assert_eq!(settings.shortcut(false, true), None);
    assert!(
        !w.app
            .state
            .action_palette
            .commands
            .iter()
            .any(|command| command.label() == "Close terminal")
    );
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(!daedalus_ui::agent_board::is_visible(&w.app.state));

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("close terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    assert!(!w.app.state.action_palette.query_focused);
    current.panes.clear();
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![current]));
    assert!(w.app.state.action_palette.open);
    assert!(w.app.state.action_palette.query_focused);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(w.app.state.terminal_close_modal.target.is_none());
}

#[test]
fn command_palette_query_focus_keeps_selected_commands_and_ime_routing() {
    use daedalus_ui::layout::picker::action_palette_choices_layout;
    use winit::keyboard::{KeyCode, PhysicalKey};

    let mut w = Workbench::new();
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCreated(workspace("Command query")));
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app.commit_text("検索".into());
    assert_eq!(w.app.state.action_palette.query, "検索");
    assert!(w.app.state.action_palette.query_focused);
    assert!(w.app.state.action_palette.commands.is_empty());
    assert!(w.idle());

    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    assert!(!w.app.state.action_palette.query_focused);
    let selected = w.app.state.action_palette.selected_index;
    let viewport = ViewportMetrics {
        size: (320, 460).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let query = action_palette_choices_layout(320., 460., 1., &w.app.state).query();
    w.app
        .handle_cursor_moved(query.x + 5., query.y + query.height * 0.5);
    w.app.click_at(viewport);
    assert!(w.app.state.action_palette.query_focused);
    assert_eq!(w.app.state.action_palette.selected_index, selected);

    w.app.key_pressed(
        PhysicalKey::Code(KeyCode::Tab),
        &Key::Named(NamedKey::Tab),
        None,
        false,
    );
    assert!(!w.app.state.action_palette.query_focused);
    assert_eq!(w.app.state.action_palette.selected_index, selected);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("Search terminal".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.app.state.search.is_some());
}

#[test]
fn terminal_close_confirms_the_original_pane_and_defaults_to_cancel() {
    use winit::keyboard::{KeyCode, PhysicalKey};
    let press = |app: &mut DaedalusApp, code, key, repeat| {
        app.key_pressed(PhysicalKey::Code(code), &Key::Named(key), None, repeat);
    };
    let mut w = Workbench::new();
    let ws = workspace("Terminal close");
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.state.connection = ConnectionState::Connected;
    w.app.handle_ui_action(UiAction::CloseTerminal);
    assert!(w.idle(), "opening confirmation must not stop the terminal");
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(
        w.idle(),
        "Enter on initial Cancel must not stop the terminal"
    );

    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab, false);
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, false);
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: id, .. } if id == agent)
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter, true);
    assert!(w.idle(), "held Enter must not reach the surviving terminal");
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: agent });
    assert!(w.app.state.terminal_close_modal.target.is_none());

    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: runner });
    press(&mut w.app, KeyCode::Escape, NamedKey::Escape, false);
    assert!(
        !w.commands
            .try_iter()
            .any(|message| matches!(message, UiCommand::ClosePaneFromDialog { .. }))
    );
}

#[test]
fn terminal_close_keeps_its_original_target_until_the_daemon_replies() {
    use daedalus_ui::input::TerminalCloseAction;

    let mut w = Workbench::new();
    let ws = workspace("Terminal close retry");
    let pane = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.open_terminal_close(pane);
    let session = w.app.state.terminal_close_modal.session();
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Confirm));
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: target, session: sent }
        if target == pane && sent == session)
    );
    assert_eq!(w.app.state.terminal_close_modal.target, Some(pane));
    assert_eq!(
        w.app.state.terminal_close_modal.submission_status(),
        Some(("Closing terminal…", false))
    );
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Activate));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::TerminalCloseFailed {
        pane_id: pane,
        session,
        message: "Could not stop terminal.".into(),
    });
    assert_eq!(w.app.state.terminal_close_modal.target, Some(pane));
    assert_eq!(
        w.app.state.terminal_close_modal.submission_status(),
        Some(("Could not stop terminal.", true))
    );
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    w.app
        .handle_ui_action(UiAction::TerminalClose(TerminalCloseAction::Activate));
    assert!(
        matches!(w.command(), UiCommand::ClosePaneFromDialog { pane_id: target, session: sent }
        if target == pane && sent == session)
    );
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: pane });
    assert!(w.app.state.terminal_close_modal.target.is_none());
    w.app.open_terminal_close(runner);
    w.app.handle_daemon_event(UiEvent::TerminalCloseFailed {
        pane_id: pane,
        session,
        message: "Stale failure.".into(),
    });
    assert_eq!(w.app.state.terminal_close_modal.target, Some(runner));
    assert!(
        w.app
            .state
            .terminal_close_modal
            .submission_status()
            .is_none()
    );
}

#[test]
fn local_approval_enter_uses_focused_choice_and_new_prompts_start_on_decline() {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::{ActionRequest, client_local::Prompt};
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    let prompt = |approval_id| {
        UiEvent::LocalPrompt(Some(Box::new(Prompt {
            approval_id,
            requester: ActionOrigin::DaemonRpc,
            request: ActionRequest::ClipboardReadText {},
            expires_in_ms: 1000,
        })))
    };
    let press = |app: &mut DaedalusApp, code: KeyCode, key| {
        app.key_pressed(code.into(), &Key::Named(key), None, false);
    };
    let first = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(first));
    let tree = accessibility::workbench_tree(&w.app.state, 720., 480., 1., &mut Default::default());
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("Read clipboard text")
            && node
                .description()
                .is_some_and(|text| text.contains("Requester details unavailable"))
    }));
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Share clipboard once"))
    );
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: false } if approval_id == first)
    );

    let second = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(second));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab);
    w.app.handle_daemon_event(prompt(second));
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: true } if approval_id == second)
    );

    let third = uuid::Uuid::new_v4();
    let fourth = uuid::Uuid::new_v4();
    w.app.handle_daemon_event(prompt(third));
    press(&mut w.app, KeyCode::Tab, NamedKey::Tab);
    w.app.state.local_prompt.scroll_limit = 10;
    press(&mut w.app, KeyCode::PageDown, NamedKey::PageDown);
    assert_eq!(w.app.state.local_prompt.scroll, 6);
    press(&mut w.app, KeyCode::End, NamedKey::End);
    assert_eq!(w.app.state.local_prompt.scroll, 10);
    assert!(w.idle(), "reviewing details must not decide the approval");
    w.app.handle_daemon_event(prompt(fourth));
    assert_eq!(w.app.state.local_prompt.scroll, 0);
    press(&mut w.app, KeyCode::Enter, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::DecideLocalAction { approval_id, approved: false } if approval_id == fourth)
    );
}

#[test]
fn palette_presets_worktrees_and_confirmation_send_the_selected_workspace_ids() {
    use daedalus_proto::{CustomAction, WorkspaceManifest};
    use daedalus_ui::state::AgentPickerChoice;
    let mut w = Workbench::new();
    let mut ws = workspace("Tools");
    let id = ws.id;
    let agent = ws.panes[0].id;
    ws.manifest = Some(WorkspaceManifest {
        actions: ["build", "lint"]
            .into_iter()
            .map(|id| CustomAction {
                id: id.into(),
                label: id.into(),
                command: id.into(),
                target: PaneRole::Runner,
                shortcut: None,
            })
            .collect(),
        ..Default::default()
    });
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::ToggleActionPalette);
    w.app.handle_ui_action(UiAction::ActionPaletteUp);
    assert_eq!(w.app.state.action_palette.selected_index, 1);
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::RunWorkspaceAction { workspace_id, action_id}
            if workspace_id == id && action_id == "build")
    );
    let choose_preset = |w: &mut Workbench, preset| {
        w.app.handle_ui_action(UiAction::ToggleAgentPicker);
        let picker = &mut w.app.state.picker;
        picker.selected_index = picker
            .choices()
            .iter()
            .position(|choice| *choice == AgentPickerChoice::Preset(preset))
            .unwrap();
    };
    let chosen = AgentPreset::ALL[0];
    choose_preset(&mut w, chosen);
    w.app.handle_ui_action(UiAction::PickerAdd);
    assert!(
        matches!(w.command(), UiCommand::AddAgent { workspace_id, preset, .. }
            if workspace_id == id && preset == chosen)
    );
    let chosen = AgentPreset::ALL[1];
    choose_preset(&mut w, chosen);
    w.app.handle_ui_action(UiAction::PickerConfirm);
    assert!(
        matches!(w.command(), UiCommand::ReplaceAgentPreset { workspace_id, preset, old_pane_id, .. }
            if workspace_id == id && preset == chosen && old_pane_id == Some(agent))
    );
    w.app.state.daemon_features.worktree_discovery = true;
    w.app.handle_ui_action(UiAction::ToggleWorktreeModal);
    assert!(
        matches!(w.command(), UiCommand::DiscoverWorktrees { session, repo_dir }
            if session == w.app.state.worktree_modal.session()
                && repo_dir == std::path::Path::new("/project"))
    );
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(w.app.state.worktree_modal.missing_branch());
    w.app
        .handle_ui_action(UiAction::WorktreeModalText("feature!".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalBackspace);
    w.app
        .handle_ui_action(UiAction::WorktreeModalSetText("topic".into()));
    w.app.handle_ui_action(UiAction::WorktreeModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CreateWorktreeWorkspace {repo_dir, branch, .. }
            if repo_dir == std::path::Path::new("/project") && branch == "topic")
    );
    assert!(w.app.state.worktree_modal.submitting);
    w.app.handle_ui_action(UiAction::WorktreeModalCancel);
    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app.handle_ui_action(UiAction::CloseModalToggleCompose);
    finish_close_review(&mut w);
    w.app.handle_ui_action(UiAction::CloseModalConfirm);
    assert!(
        matches!(w.command(), UiCommand::CloseWorkspace { id: closed, compose_down: true, .. } if closed == id)
    );
    w.app.handle_ui_action(UiAction::CloseModalCancel);
    assert!(w.app.state.close_modal.open);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceCloseFinished(id));
    w.app.handle_ui_action(UiAction::CloseModalCancel);
    assert!(!w.app.state.close_modal.open);
}

#[test]
fn workspace_close_keyboard_starts_on_cancel_and_requires_explicit_confirmation() {
    use winit::keyboard::{Key, KeyCode, NamedKey};

    let mut w = Workbench::new();
    let mut ws = workspace("Project");
    ws.compose_teardown_available = Some(false);
    let id = ws.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));

    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    assert!(!w.app.state.close_modal.open);
    assert!(
        w.idle(),
        "Cancel closes nothing; only the dialog's team read went out"
    );

    w.app.handle_ui_action(UiAction::OpenCloseWorkspaceModal);
    finish_close_review(&mut w);
    w.app
        .key_pressed(KeyCode::Tab.into(), &Key::Named(NamedKey::Tab), None, false);
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    assert!(matches!(w.command(), UiCommand::CloseWorkspace { id: closed, .. } if closed == id));
}

#[test]
fn dormant_workspaces_spawn_once_and_failure_forwarding_revalidates_agent_choices() {
    let mut w = Workbench::new();
    let mut dormant = workspace("Dormant");
    dormant.panes.clear();
    dormant.default_panes_pending = Some(true);
    let mut failed = workspace("Failed");
    let agent = failed.panes[0].id;
    let runner = failed.panes[2].id;
    failed.panes[2].has_failure_trace = true;
    failed.panes[2].last_exit_code = Some(1);
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        dormant.clone(),
        failed.clone(),
    ]));
    assert!(
        matches!(w.command(), UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == dormant.id)
    );
    w.app.ensure_active_workspace_panes();
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::WorkspacePanesEnsured {
        workspace_id: dormant.id,
        complete: true,
    });
    assert!(w.app.state.spawning_workspaces.is_empty());
    w.app.handle_ui_action(UiAction::OpenNextFailedRun);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    w.app.handle_ui_action(UiAction::ToggleZoom);
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    assert!(w.app.state.failure_recipients().is_some());
    assert!(
        w.idle(),
        "review must precede forwarding to the only eligible Agent"
    );
    w.app.handle_ui_action(UiAction::FailureRecipientConfirm);
    assert!(
        matches!(w.command(), UiCommand::ForwardRunnerFailureToAgent { runner_pane_id, agent_pane_id}
            if (runner_pane_id, agent_pane_id) == (runner, agent))
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
    let mut second = failed.panes[0].clone();
    second.id = PaneId::new();
    second.launch_preset = Some("claude".into());
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: second,
        select_tab: PaneSelection::Select,
    });
    w.app.handle_ui_action(UiAction::ForwardFailureToAgent);
    let choices = w.app.state.take_failure_recipients().unwrap();
    w.app.handle_ui_action(UiAction::SwitchWorkspacePrev);
    w.app.state.open_failure_recipients(choices);
    w.app.handle_ui_action(UiAction::FailureRecipientConfirm);
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("changed")
    );
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::SwitchWorkspaceNext);
    assert_eq!(w.app.state.active_workspace_id, Some(failed.id));
}

#[test]
fn worktree_intent_and_close_impact() {
    let mut w = Workbench::new();
    let mut ws = workspace("Branch checkout");
    ws.root_dir = "/repo/linked/feature".into();
    ws.git_branch = Some("feature".into());
    ws.compose_teardown_available = Some(true);
    ws.git_status = Some(daedalus_proto::GitWorkspaceStatus {
        is_worktree: true,
        dirty: false,
        ahead: 0,
        behind: 0,
    });
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    w.app.handle_ui_action(UiAction::CloseModalToggleWorktree);

    fn sees(app: &DaedalusApp, label: &str) -> bool {
        accessibility::workbench_tree(&app.state, 320., 262., 1., &mut Default::default())
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label))
    }
    assert!(sees(&w.app, "Stop Compose · Remove checkout"));
    assert!(sees(&w.app, "feature · /repo/linked/feature"));
    ws.git_status.as_mut().unwrap().dirty = true;
    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws]);
    assert!(sees(
        &w.app,
        "Compose unchanged · Removal needs confirmation"
    ));
    finish_close_review(&mut w);
    w.app.confirm_close_workspace();
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::CloseModalToggleForce);
    assert!(sees(&w.app, "Compose unchanged · Remove dirty checkout"));
    w.app.confirm_close_workspace();
    assert!(matches!(w.command(), UiCommand::CloseWorkspace {
        id: target, compose_down: false, remove_worktree: true, force_remove_worktree: true,
        reviewed_team_worktrees,
    } if target == id && reviewed_team_worktrees.is_empty()));
}

#[test]
fn covering_surfaces_preserve_unread_terminal_attention() {
    use daedalus_proto::{GridDelta, GridSnapshot, ServerEvent, types::TerminalActivity};

    for surface in ["terminal", "board", "recipients", "local"] {
        let mut w = Workbench::new();
        let mut ws = workspace("Unread");
        let pane_id = ws.panes[0].id;
        ws.panes[2].has_failure_trace = true;
        let mut other_agent = ws.panes[0].clone();
        other_agent.id = PaneId::new();
        ws.panes.push(other_agent);
        w.app.state.set_workspaces(vec![ws]);
        w.app.state.select_session(
            w.app.state.active_workspace_id.unwrap(),
            PaneRole::Agent,
            pane_id,
        );
        w.app.focused = true;
        let activity = |attention_seq| {
            Some(TerminalActivity {
                title: "Test agent".into(),
                attention_seq,
            })
        };
        w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
            pane_id,
            seq: 1,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: vec![],
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: activity(0),
            insight: None,
        }));
        match surface {
            "board" => w.app.open_agent_board(),
            "recipients" => w.app.handle_ui_action(UiAction::ForwardFailureToAgent),
            "local" => {
                use daedalus_proto::actions::ActionOrigin;
                use daedalus_proto::actions_v2::{ActionRequest, client_local::Prompt};
                w.app.state.local_prompt.prompt = Some(Box::new(Prompt {
                    approval_id: uuid::Uuid::new_v4(),
                    requester: ActionOrigin::DaemonRpc,
                    request: ActionRequest::ClipboardReadText {},
                    expires_in_ms: 1000,
                }));
            }
            _ => {}
        }
        w.app
            .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                pane_id,
                seq: 2,
                cols: 80,
                rows: 24,
                cursor: Default::default(),
                dirty_rows: vec![],
                history_generation: 0,
                scrollback_len: None,
                terminal_modes: Default::default(),
                activity: activity(1),
                insight: None,
            })));
        assert_eq!(
            w.app.state.panes[&pane_id].unread_attention,
            surface != "terminal",
            "{surface}"
        );
    }
}

#[test]
fn close_uses_authoritative_compose_availability_on_open_and_submit() {
    use accesskit::Action;

    let mut w = Workbench::new();
    let mut ws = workspace("External Compose");
    let id = ws.id;
    ws.compose_project_name = Some("external".into());
    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    assert!(!w.app.state.close_modal.compose_down);
    w.app.handle_ui_action(UiAction::CloseModalToggleCompose);
    assert!(!w.app.state.close_modal.compose_down);

    let mut controls = accessibility::TerminalControls::default();
    let rendered = accessibility::workbench_tree(&w.app.state, 960., 640., 1., &mut controls);
    let compose = rendered
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Stop Docker Compose"));
    assert!(
        compose.is_none_or(|(_, node)| node.is_disabled() && !node.supports_action(Action::Click))
    );

    w.app.state.close_modal.close();
    ws.compose_teardown_available = None;
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.open_close_modal_for_workspace(id);
    assert!(w.app.state.close_modal.compose_down);

    ws.compose_teardown_available = Some(false);
    w.app.state.set_workspaces(vec![ws]);
    finish_close_review(&mut w);
    w.app.confirm_close_workspace();
    assert!(
        matches!(w.command(), UiCommand::CloseWorkspace { id: target, compose_down: false, .. } if target == id)
    );
}

#[test]
fn stopping_and_starting_a_workspace_follows_its_running_state() {
    use daedalus_ui::state::GlobalCommand;
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    let running = workspace("Hotel");
    let id = running.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![running.clone()]));
    while !w.idle() {}
    let labels = |w: &mut Workbench| {
        w.app.handle_ui_action(UiAction::ToggleCommandPalette);
        let labels: Vec<_> = w
            .app
            .state
            .action_palette
            .commands
            .iter()
            .map(|command| command.label())
            .filter(|label| label.ends_with(" workspace") && label.starts_with("St"))
            .collect();
        w.app.handle_ui_action(UiAction::ActionPaletteCancel);
        labels
    };
    assert_eq!(labels(&mut w), ["Stop workspace"]);
    assert_eq!(
        GlobalCommand::StopWorkspace.shortcut(false, false),
        Some("Ctrl+Shift+O")
    );
    assert_eq!(
        GlobalCommand::StartWorkspace.shortcut(true, false),
        Some("Cmd+Shift+O")
    );
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("stop workspace".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle(), "Stop workspace asks for confirmation first");
    w.app.handle_ui_action(UiAction::WorkspaceStop(
        daedalus_ui::input::StopWorkspaceAction::Confirm,
    ));
    assert!(
        matches!(w.command(), UiCommand::StopWorkspace { workspace_id, .. } if workspace_id == id)
    );

    // The daemon keeps the workspace listed, stopped and without terminals.
    let mut stopped = running.clone();
    stopped.panes.clear();
    stopped.stopped = true;
    stopped.default_panes_pending = Some(false);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![stopped]));
    assert!(
        w.idle(),
        "a stopped workspace does not start its terminals by itself"
    );
    let ws = w.app.state.active_workspace().unwrap();
    assert_eq!(
        daedalus_ui::presentation::workspace_rail_status(&w.app.state, ws).label,
        "Stopped"
    );
    assert_eq!(labels(&mut w), ["Start workspace"]);

    w.app.handle_ui_action(UiAction::ToggleWorkspaceRunning);
    assert!(
        matches!(w.command(), UiCommand::StartWorkspace { workspace_id, .. } if workspace_id == id)
    );
    assert!(w.app.state.spawning_workspaces.contains(&id));

    w.app.state.connection = ConnectionState::Reconnecting;
    assert!(labels(&mut w).is_empty());
    w.app.handle_ui_action(UiAction::ToggleWorkspaceRunning);
    assert!(w.idle());
}

#[test]
fn a_workspace_whose_terminals_all_exited_offers_start_instead_of_stop() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    let mut exited = workspace("Hotel");
    for pane in &mut exited.panes {
        pane.status = PaneStatus::Exited { code: Some(0) };
    }
    exited.default_panes_pending = Some(false);
    let id = exited.id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![exited]));
    while !w.idle() {}
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    let labels: Vec<_> = w
        .app
        .state
        .action_palette
        .commands
        .iter()
        .map(|command| command.label())
        .collect();
    assert!(labels.contains(&"Start workspace"), "{labels:?}");
    assert!(!labels.contains(&"Stop workspace"), "{labels:?}");
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);
    w.app.handle_ui_action(UiAction::ToggleWorkspaceRunning);
    assert!(
        matches!(w.command(), UiCommand::StartWorkspace { workspace_id, .. } if workspace_id == id)
    );
}

#[test]
fn moving_a_project_sends_the_full_repository_order_and_stops_at_the_edges() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connected;
    let mut first = workspace("First");
    first.project.repository = Some("/src/first".into());
    let mut second = workspace("Second");
    second.project.repository = Some("/src/second".into());
    let loose = workspace("Loose");
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        first.clone(),
        second.clone(),
        loose.clone(),
    ]));
    w.app.handle_ui_action(UiAction::SelectWorkspace(second.id));
    while !w.idle() {}

    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    let labels: Vec<_> = w
        .app
        .state
        .action_palette
        .commands
        .iter()
        .map(|command| command.label())
        .collect();
    assert!(labels.contains(&"Move project up"), "{labels:?}");
    assert!(!labels.contains(&"Move project down"), "{labels:?}");
    use daedalus_ui::state::GlobalCommand;
    let up = GlobalCommand::MoveProjectUp;
    assert_eq!(up.shortcut(false, false), Some("Ctrl+Shift+PageUp"));
    assert_eq!(
        GlobalCommand::MoveProjectDown.shortcut(true, false),
        Some("Ctrl+Shift+PageDown")
    );
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("move project up".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::SetProjectOrder { repositories }
        if repositories == [std::path::PathBuf::from("/src/second"), "/src/first".into()])
    );

    // The bottom repository and a folder outside any repository stay put.
    w.app.handle_ui_action(UiAction::MoveProject { up: false });
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::SelectWorkspace(loose.id));
    while !w.idle() {}
    w.app.handle_ui_action(UiAction::MoveProject { up: true });
    assert!(w.idle());

    w.app.handle_ui_action(UiAction::SelectWorkspace(first.id));
    while !w.idle() {}
    w.app.handle_ui_action(UiAction::MoveProject { up: false });
    assert!(
        matches!(w.command(), UiCommand::SetProjectOrder { repositories }
        if repositories == [std::path::PathBuf::from("/src/second"), "/src/first".into()])
    );
}

#[test]
fn release_notes_once_replays_offline_without_sending_input() {
    use winit::keyboard::KeyCode;

    let mut w = Workbench::new();
    for _ in 0..2 {
        w.app.handle_ui_action(UiAction::ToggleCommandPalette);
        w.app
            .handle_ui_action(UiAction::CommandPaletteSetQuery("what changed".into()));
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        let notes = w
            .app
            .state
            .release_notes
            .as_mut()
            .expect("offline release notes");
        assert!(notes.title.contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(notes.scroll, 0);
        notes.scroll_limit = 5;
        w.app.key_pressed(
            KeyCode::PageDown.into(),
            &Key::Named(NamedKey::PageDown),
            None,
            false,
        );
        assert_eq!(w.app.state.release_notes.as_ref().unwrap().scroll, 5);
        w.app.key_pressed(
            KeyCode::Escape.into(),
            &Key::Named(NamedKey::Escape),
            None,
            false,
        );
        assert!(w.app.state.release_notes.is_none());
        assert!(w.idle());
    }
}
