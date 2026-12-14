use super::*;
use daedalus_proto::AgentState;
use daedalus_ui::settings::SidePanel::{Lower, Upper};
use daedalus_ui::state::FocusDirection;

fn panels() -> (WorkspaceInfo, WorkbenchState) {
    let mut ws = workspace("Three agents");
    let mut snapshot = workbench_snapshot(4);
    snapshot.document.layout.split_view = true;
    for id in ["first", "second"] {
        snapshot
            .document
            .assignments
            .push(daedalus_proto::Assignment {
                id: id.into(),
                name: "Same label".into(),
                role: PaneRole::Agent,
                argv: vec!["sh".into()],
            });
        let mut pane = ws.panes[0].clone();
        pane.id = PaneId::new();
        pane.session_name = Some("Renamed session".into());
        pane.assignment_id = Some(id.into());
        pane.agent_state = Some(AgentState::WaitingForApproval);
        ws.panes.push(pane);
    }
    (ws, snapshot)
}

fn load(w: &mut Workbench, state: WorkbenchState) {
    let id = w.app.state.active_workspace_id.unwrap();
    daemon_workbench_reply(
        w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
}

#[test]
fn side_panels_save_both_by_id_reject_duplicates_and_reset_independently() {
    let (ws, snapshot) = panels();
    let mut w = modern_client(ws.clone());
    load(&mut w, snapshot);
    apply_control(&mut w, Control::WorkspacePage);
    w.commands.try_iter().for_each(drop);
    let pick = |w: &mut Workbench, side, index| {
        apply_control(w, Control::PanelPreset(side));
        assert!(
            w.app
                .state
                .settings
                .enabled(Control::ChoosePanelPreset(side, index))
        );
        apply_control(w, Control::ChoosePanelPreset(side, index));
    };
    pick(&mut w, Upper, Some(0));
    pick(&mut w, Lower, Some(0));
    apply_control(&mut w, Control::Save);
    assert!(w.idle());
    assert!(w.app.state.settings.error.is_some());
    pick(&mut w, Lower, Some(1));
    apply_control(&mut w, Control::Save);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected settings update")
    };
    let ClientMessage::UpdateWorkbench {
        document,
        layout_only: false,
        ..
    } = *request
    else {
        panic!("unexpected command")
    };
    assert_eq!(document.layout.upper_preset.as_deref(), Some("first"));
    assert_eq!(document.layout.lower_preset.as_deref(), Some("second"));
    assert!(w.idle());
    let saved = WorkbenchState {
        revision: 5,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        ws.id,
        operation,
        Ok(ResponsePayload::Workbench(saved.clone())),
    );
    let mut reopened = modern_client(ws);
    load(&mut reopened, saved.clone());
    apply_control(&mut reopened, Control::WorkspacePage);
    pick(&mut reopened, Lower, None);
    let updated = reopened
        .app
        .state
        .settings
        .workspace_settings_update(&saved.document)
        .unwrap();
    assert_eq!(
        updated.layout.upper_preset,
        saved.document.layout.upper_preset
    );
    assert_eq!(updated.layout.lower_preset, None);
}

#[test]
fn side_panels_route_resize_inbox_and_typing_by_id_even_across_remote_edits() {
    let (ws, mut snapshot) = panels();
    let [lead, service, runner, first, second] = std::array::from_fn(|i| ws.panes[i].id);
    let mut w = modern_client(ws.clone());
    w.app.state.settings.close();
    w.app.state.select_session(ws.id, PaneRole::Agent, lead);
    snapshot.document.layout.upper_preset = Some("first".into());
    snapshot.document.layout.lower_preset = Some("second".into());
    load(&mut w, snapshot.clone());
    let visible = |w: &Workbench| {
        [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
            .map(|slot| w.app.state.pane_id_at(slot).unwrap())
    };
    assert_eq!(visible(&w), [lead, first, second]);
    let layout = w.app.layout_for(ViewportMetrics {
        size: (1280, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    });
    assert!(
        layout
            .panes
            .iter()
            .all(|rect| rect.process_role == PaneRole::Agent)
    );
    w.commands.try_iter().for_each(drop);
    w.app.resize_panes(&layout);
    let resized: Vec<_> = w
        .commands
        .try_iter()
        .filter_map(|cmd| match cmd {
            UiCommand::ResizePane { pane_id, .. } => Some(pane_id),
            _ => None,
        })
        .collect();
    assert_eq!(resized, [lead, first, second]);
    let target = w
        .app
        .state
        .urgent_agents()
        .into_iter()
        .find(|row| row.pane == first)
        .unwrap();
    assert!(w.app.state.open_inbox_pane(&target));
    assert_eq!(w.app.state.focused_pane_id(), Some(first));
    w.app.state.focus_direction(FocusDirection::Down, false);
    assert_eq!(w.app.state.focused_pane_id(), Some(second));
    w.app.state.toggle_search(second);
    snapshot.revision += 1;
    snapshot.document.layout.upper_preset = Some("second".into());
    snapshot.document.layout.lower_preset = Some("first".into());
    load(&mut w, snapshot.clone());
    assert_eq!(visible(&w), [lead, second, first]);
    assert_eq!(w.app.state.focused_pane_id(), Some(second));
    assert_eq!(w.app.state.search.as_ref().unwrap().pane_id, second);
    w.app.state.close_search();
    w.commands.try_iter().for_each(drop);
    w.app
        .handle_ui_action(UiAction::SendBytes(b"only second".to_vec()));
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, .. } if pane_id == second));
    w.app
        .state
        .select_session(ws.id, PaneRole::Service, service);
    assert_eq!(visible(&w), [service, second, first]);
    w.app.state.select_session(ws.id, PaneRole::Runner, runner);
    assert_eq!(visible(&w), [runner, second, first]);
    snapshot.revision += 1;
    snapshot.document.layout.lower_preset = None;
    load(&mut w, snapshot.clone());
    assert_eq!(visible(&w), [lead, second, runner]);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    snapshot.revision += 1;
    snapshot.document.layout.lower_preset = Some("first".into());
    load(&mut w, snapshot);
    assert_eq!(visible(&w), [runner, second, first]);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
}

#[test]
fn side_panels_show_actionable_missing_state_and_keep_default_role_distinct() {
    let (mut ws, mut snapshot) = panels();
    let first = ws.panes[3].id;
    let service = ws.panes[1].id;
    ws.panes[3].role = PaneRole::Service;
    snapshot.document.assignments[0].role = PaneRole::Service;
    snapshot.document.layout.lower_preset = Some("first".into());
    let mut w = modern_client(ws);
    load(&mut w, snapshot.clone());
    assert_eq!(w.app.state.pane_id_at(PaneRole::Service), Some(service));
    assert_eq!(w.app.state.pane_id_at(PaneRole::Runner), Some(first));
    w.app.state.remove_session(first);
    assert_eq!(w.app.state.pane_id_at(PaneRole::Runner), None);
    assert!(
        w.app
            .state
            .terminal_guidance(PaneRole::Runner)
            .unwrap()
            .1
            .unwrap()
            .contains("Save & launch")
    );
    snapshot.document.assignments.remove(0);
    snapshot.revision += 1;
    load(&mut w, snapshot);
    assert!(
        w.app
            .state
            .terminal_guidance(PaneRole::Runner)
            .unwrap()
            .1
            .unwrap()
            .contains("Workspace settings")
    );
}

#[test]
fn side_panels_forward_the_clicked_runner_to_the_designated_side_agent() {
    let (mut ws, mut snapshot) = panels();
    let runner = ws.panes[3].id;
    let agent = ws.panes[4].id;
    ws.panes[3].role = PaneRole::Runner;
    ws.panes[3].has_failure_trace = true;
    ws.panes[3].agent_state = None;
    snapshot.document.assignments[0].role = PaneRole::Runner;
    snapshot.document.layout.upper_preset = Some("first".into());
    snapshot.document.layout.lower_preset = Some("second".into());
    let mut w = modern_client(ws);
    load(&mut w, snapshot);
    w.app.state.settings.close();
    let metrics = ViewportMetrics {
        size: (1280, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let upper = layout.pane(PaneRole::Service).unwrap();
    let lower = layout.pane(PaneRole::Runner).unwrap();
    assert_eq!(upper.process_role, PaneRole::Runner);
    assert_eq!(lower.process_role, PaneRole::Agent);
    assert!(lower.action_pill.is_none());
    let pill = upper.action_pill.unwrap();
    w.app.pointer.position = (pill.x + pill.width / 2., pill.y + pill.height / 2.);
    w.app.click_at(metrics);
    let mut recipients = w.app.state.take_failure_recipients().unwrap();
    assert_eq!(recipients.runner, runner);
    recipients.selected = recipients
        .agents
        .iter()
        .position(|&id| id == agent)
        .unwrap();
    w.commands.try_iter().for_each(drop);
    w.app.send_failure_to_recipient(recipients).unwrap();
    assert!(
        matches!(w.command(), UiCommand::ForwardRunnerFailureToAgent { runner_pane_id, agent_pane_id } if (runner_pane_id, agent_pane_id) == (runner, agent))
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1280.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    let terminal = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == accesskit::Role::Terminal)
        .unwrap();
    assert!(terminal.1.label().unwrap().contains("Agent pane"));
    assert_eq!(terminal.1.bounds().unwrap().y0, f64::from(lower.viewport.y));
}

#[test]
fn side_panels_keep_the_exact_focused_terminal_across_relaunch_exit_and_absent_role_shortcuts() {
    let (mut ws, mut snapshot) = panels();
    ws.panes.retain(|pane| pane.role == PaneRole::Agent);
    let mut sibling = ws.panes[1].clone();
    let original = sibling.id;
    sibling.id = PaneId::new();
    let newest = sibling.id;
    snapshot.document.layout.upper_preset = Some("first".into());
    snapshot.document.layout.lower_preset = Some("second".into());
    let mut w = modern_client(ws);
    load(&mut w, snapshot);
    w.app.state.settings.close();
    w.app.state.focus_clicked_pane(PaneRole::Service);
    w.app.state.focus_role_shortcut(PaneRole::Runner);
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    w.app.handle_daemon_event(UiEvent::PaneSpawned {
        summary: sibling,
        select_tab: PaneSelection::Preserve,
    });
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    assert_eq!(w.app.state.pane_id_at(PaneRole::Service), Some(newest));
    w.app.state.focus_clicked_pane(PaneRole::Service);
    w.app.handle_daemon_event(UiEvent::ServerEvent(
        daedalus_proto::ServerEvent::PaneExited {
            pane_id: newest,
            exit_code: Some(0),
        },
    ));
    assert_eq!(w.app.state.focused_pane_id(), Some(newest));
    assert_eq!(w.app.state.pane_id_at(PaneRole::Service), Some(original));
}

#[test]
fn side_panels_absent_agent_shortcut_cannot_redirect_input_to_a_displaced_service() {
    let (mut ws, mut snapshot) = panels();
    ws.panes.retain(|pane| pane.assignment_id.is_some());
    for pane in &mut ws.panes {
        pane.role = PaneRole::Service;
        pane.agent_state = None;
    }
    for preset in &mut snapshot.document.assignments {
        preset.role = PaneRole::Service;
    }
    let pinned = ws.panes[0].id;
    let displaced = ws.panes[1].id;
    snapshot.document.layout.upper_preset = Some("first".into());
    let mut w = modern_client(ws);
    load(&mut w, snapshot);
    w.app.state.settings.close();
    w.app
        .activate_session(daedalus_ui::layout::HitTarget::SelectSession(displaced));
    assert_eq!(w.app.state.pane_id_at(PaneRole::Agent), Some(displaced));
    w.app.state.focus_clicked_pane(PaneRole::Service);
    assert_eq!(w.app.state.focused_pane_id(), Some(pinned));
    w.app.handle_ui_action(UiAction::FocusRole(PaneRole::Agent));
    assert_eq!(w.app.state.focused_pane_id(), Some(pinned));
    w.commands.try_iter().for_each(drop);
    w.app
        .handle_ui_action(UiAction::SendBytes(b"still pinned".to_vec()));
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, .. } if pane_id == pinned));
}
