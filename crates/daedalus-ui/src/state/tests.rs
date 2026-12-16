use super::daemon_updates::MAX_EXTERNAL_STATUSES;
use super::test_support::*;
use super::*;
use daedalus_proto::{
    AgentState, CursorState, ExternalStatus, GitWorkspaceStatus, GridDelta, GridSnapshot,
    SearchMatch, ServerEvent, WorkspaceInfo,
};
use std::path::PathBuf;

#[test]
fn recap_targets_named_siblings_independently_and_handles_closed_panes() {
    use daedalus_proto::{ActivityCursor, ActivityEntry, ActivityKind, ActivityPage};
    let (mut ws, first, _, _) = make_workspace_with_three_panes();
    let second = make_pane_summary(ws.id, PaneRole::Agent);
    let second_id = second.id;
    let workspace = ws.id;
    ws.panes.push(second);
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.recap.select(Some(workspace));
    state.session_names.insert(first, "Reviewer".into());
    let page = ActivityPage {
        workspace_id: workspace,
        cursor: ActivityCursor {
            epoch: workspace,
            seq: 2,
        },
        gap: false,
        entries: [first, second_id]
            .into_iter()
            .enumerate()
            .map(|(index, pane_id)| ActivityEntry {
                seq: index as u64 + 1,
                at_ms: 0,
                kind: ActivityKind::Command {
                    pane_id,
                    role: PaneRole::Agent,
                    exit_code: 0,
                },
            })
            .collect(),
    };
    state.recap.journal(&page, false, false, &state.panes);
    let rows = state.recap_rows(state.active_workspace().unwrap());
    assert_eq!(rows.len(), 2);
    assert!(rows[0].label.starts_with("Agent 2 ·"));
    assert!(rows[1].label.starts_with("Reviewer ·"));
    for (row, id) in rows.iter().zip([second_id, first]) {
        assert!(state.focus_recap_row(row));
        assert_eq!(state.focused_pane_id(), Some(id));
    }
    state.remove_session(second_id);
    assert!(!state.focus_recap_row(&rows[0]));
    assert!(
        state.recap_rows(state.active_workspace().unwrap())[0]
            .pane
            .is_none()
    );
    assert_eq!(state.focused_pane_id(), Some(first));
}

#[test]
fn terminal_tab_names_count_named_siblings_and_keep_workspace_order() {
    let (mut ws, first, service, runner) = make_workspace_with_three_panes();
    let mut second = make_pane_summary(ws.id, PaneRole::Agent);
    second.status = PaneStatus::Exited { code: Some(5) };
    let second_id = second.id;
    ws.panes.push(second);
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.session_names.insert(first, "Reviewer".into());
    assert_eq!(
        state.terminal_tabs(state.active_workspace().unwrap()),
        vec![
            (first, "Reviewer".into()),
            (service, "Service".into()),
            (runner, "Runner".into()),
            (second_id, "Exited 5 · Agent 2".into())
        ]
    );
}

#[test]
fn daemon_session_names_override_local_names_and_survive_membership_refresh() {
    let (mut workspace, agent, service, runner) = make_workspace_with_three_panes();
    workspace.panes[0].session_name = Some("Saved Reviewer".into());
    workspace.panes[1].session_name = Some("Named Service".into());
    workspace.panes[2].session_name = Some("   ".into());
    let mut state = AppState::new();
    state.set_workspaces(vec![workspace.clone()]);
    state.session_names.insert(agent, "Old Reviewer".into());
    state.session_names.insert(runner, "Legacy Runner".into());
    state.set_workspaces(vec![workspace]);

    assert_eq!(state.recipient_name(agent), "Saved Reviewer");
    assert_eq!(
        state.terminal_tabs(state.active_workspace().unwrap()),
        vec![
            (agent, "Saved Reviewer".into()),
            (service, "Named Service".into()),
            (runner, "Legacy Runner".into()),
        ]
    );
}

#[test]
fn membership_refresh_updates_agent_identity_without_selecting_its_tab() {
    let (mut workspace, first, _, _) = make_workspace_with_three_panes();
    let mut second = make_pane_summary(workspace.id, PaneRole::Agent);
    workspace.panes.push(second.clone());
    let mut state = AppState::new();
    state.set_workspaces(vec![workspace.clone()]);
    state.select_session(workspace.id, PaneRole::Agent, first);

    second.launch_preset = Some("claude".into());
    *workspace.panes.last_mut().unwrap() = second.clone();
    state.set_workspaces(vec![workspace]);

    assert_eq!(state.focused_pane_id(), Some(first));
    assert_eq!(
        state.panes[&second.id].agent_preset,
        Some(AgentPreset::Claude)
    );
    assert!(
        state
            .terminal_tabs(state.active_workspace().unwrap())
            .contains(&(second.id, "Claude".into()))
    );
}

#[test]
fn refresh_recovers_focus_when_a_terminal_closed_in_another_client() {
    let (mut ws, agent, _, runner) = make_workspace_with_three_panes();
    let mut state = AppState::new();
    state.set_workspaces(vec![ws.clone()]);
    state.select_session(ws.id, PaneRole::Runner, runner);
    ws.panes.retain(|pane| pane.id != runner);
    state.set_workspaces(vec![ws.clone()]);
    assert_eq!(state.focused_pane_id(), Some(agent));
    // An explicit visit to an empty role stays there across an unrelated refresh.
    state.focused_role = PaneRole::Runner;
    state.set_workspaces(vec![ws]);
    assert_eq!(state.focused_role, PaneRole::Runner);
}

#[test]
fn removing_last_workspace_dismisses_its_settings() {
    let (ws, _, _, _) = make_workspace_with_three_panes();
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.settings.begin(Vec::new());
    state.set_workspaces(Vec::new());
    assert!(!state.settings.open);
    assert!(state.active_workspace_id.is_none());
}

#[test]
fn closing_middle_tab_selects_its_right_neighbor_across_roles() {
    let (mut ws, first, service, runner) = make_workspace_with_three_panes();
    let extra = make_pane_summary(ws.id, PaneRole::Service);
    let extra_id = extra.id;
    ws.panes.push(extra);
    let mut state = AppState::new();
    state.set_workspaces(vec![ws.clone()]);
    state.select_session(ws.id, PaneRole::Service, service);
    state.remove_session(first);
    assert_eq!(state.focused_pane_id(), Some(service));
    state.remove_session(service);
    assert_eq!(state.focused_pane_id(), Some(runner));
    state.remove_session(runner);
    assert_eq!(state.focused_pane_id(), Some(extra_id));
}

#[test]
fn closing_sessions_preserves_siblings_and_handles_the_last_pane() {
    let (workspace, agent, service, runner) = make_workspace_with_three_panes();
    let id = workspace.id;
    let mut state = AppState::new();
    state.set_workspaces(vec![workspace]);
    state.select_session(id, PaneRole::Runner, runner);
    state.toggle_search(runner);
    state.remove_session(runner);
    assert!(state.search.is_none());
    // The final tab now steps left to its visible neighbor.
    assert_eq!(state.focused_pane_id(), Some(service));
    state.remove_session(service);
    assert_eq!(state.focused_pane_id(), Some(agent));
    state.remove_session(agent);
    assert_eq!(state.focused_pane_id(), None);
    assert_eq!(state.active_workspace_id, Some(id));
}

#[test]
fn forwarding_checks_source_and_selected_agent_again_at_confirmation() {
    let (mut ws, first, _, runner) = make_workspace_with_three_panes();
    ws.panes
        .iter_mut()
        .find(|p| p.id == runner)
        .unwrap()
        .has_failure_trace = true;
    let mut state = AppState::new();
    state.set_workspaces(vec![ws.clone()]);
    let single = state.failure_recipient_choices().unwrap();
    assert_eq!(single.agents, [first]);
    let other = make_pane_summary(ws.id, PaneRole::Agent);
    ws.panes.push(other.clone());
    state.set_workspaces(vec![ws.clone()]);
    state.select_session(ws.id, PaneRole::Agent, first);
    let mut choices = state.failure_recipient_choices().unwrap();
    assert_eq!(state.validate_failure_recipient(&choices), Ok(first));
    choices.advance(1);
    assert_eq!(state.validate_failure_recipient(&choices), Ok(other.id));
    ws.panes.last_mut().unwrap().status = PaneStatus::Exited { code: Some(0) };
    state.set_workspaces(vec![ws.clone()]);
    assert!(state.validate_failure_recipient(&choices).is_err());
    choices.advance(-1);
    ws.panes.retain(|p| p.id != runner);
    state.set_workspaces(vec![ws]);
    assert!(state.validate_failure_recipient(&choices).is_err());
    state.active_workspace_id = None;
    assert!(state.validate_failure_recipient(&choices).is_err());
}

#[test]
fn workspace_refresh_keeps_live_grid_and_selected_pane_metadata() {
    let (mut ws, first, _, _) = make_workspace_with_three_panes();
    let extra = make_pane_summary(ws.id, PaneRole::Agent);
    let id = extra.id;
    ws.panes.push(extra);
    let mut state = AppState::new();
    state.set_workspaces(vec![ws.clone()]);
    state.select_session(ws.id, PaneRole::Agent, id);
    state.apply_grid_snapshot(GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: id,
        seq: 0,
        cols: 99,
        rows: 2,
        cursor: CursorState::default(),
        rows_data: vec![make_row(0, 0, "ready")],
        history_generation: 0,
        scrollback_len: 0,
    });
    state.set_workspaces(vec![ws.clone()]);
    assert_eq!(state.panes[&id].summary.cols, 99);

    state.apply_server_event(ServerEvent::GridDelta(GridDelta {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: id,
        seq: 1,
        cols: 100,
        rows: 3,
        cursor: CursorState::default(),
        dirty_rows: vec![make_row(1, 1, "resized")],
        history_generation: 0,
        scrollback_len: None,
    }));
    state.set_workspaces(vec![ws]);
    state.apply_server_event(ServerEvent::PaneExited {
        pane_id: id,
        exit_code: Some(7),
    });
    let workspace = state.active_workspace().unwrap();
    let selected = state.pane_for_role(PaneRole::Agent).unwrap();
    let listed = state
        .workspace_panes(workspace)
        .find(|p| p.id == id)
        .unwrap();
    assert!(std::ptr::eq(listed, &selected.summary));
    assert_eq!((listed.cols, listed.rows), (100, 3));
    assert_eq!(row_text(&selected.viewport_rows[0]), "ready");
    assert_eq!(row_text(&selected.viewport_rows[1]), "resized");
    assert_eq!(
        state.terminal_tabs(workspace).last().unwrap().1,
        "Exited 7 · Agent 2"
    );
    state.focus_role_shortcut(PaneRole::Agent);
    assert_eq!(state.focused_pane_id(), Some(first));
}

#[test]
fn snapshot_and_delta_patching_tracks_dirty_rows() {
    let mut state = AppState::new();
    let (ws, agent_id, _, _) = make_workspace_with_three_panes();
    state.set_workspaces(vec![ws]);

    let snapshot = GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: agent_id,
        seq: 1,
        cols: 10,
        rows: 3,
        cursor: CursorState {
            col: 2,
            row: 1,
            visible: true,
        },
        rows_data: vec![
            make_row(0, 10, "line zero"),
            make_row(1, 11, "line one"),
            make_row(2, 12, "line two"),
        ],
        history_generation: 0,
        scrollback_len: 10,
    };

    let pane = state.panes.get_mut(&agent_id).unwrap();
    pane.apply_snapshot(snapshot);
    assert_eq!(pane.dirty_rows_since(0), vec![0, 1, 2]);
    assert_eq!(pane.scrollback_len, 10);
    let drawn = pane.row_generation();
    assert!(pane.dirty_rows_since(drawn).is_empty());

    let delta = GridDelta {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: agent_id,
        seq: 2,
        cols: 10,
        rows: 3,
        cursor: CursorState {
            col: 5,
            row: 1,
            visible: true,
        },
        history_generation: 0,
        scrollback_len: None,
        dirty_rows: vec![make_row(1, 11, "PATCHED!")],
    };
    assert_eq!(
        state.apply_server_event(ServerEvent::GridDelta(delta)),
        None
    );

    let pane = state.panes.get(&agent_id).unwrap();
    assert_eq!(pane.dirty_rows_since(drawn), vec![1]);
    assert_eq!(row_text(&pane.visible_rows()[0]), "line zero");
    assert_eq!(row_text(&pane.visible_rows()[1]), "PATCHED!");
    assert_eq!(row_text(&pane.visible_rows()[2]), "line two");
    assert_eq!(pane.cursor.col, 5);
}

#[test]
fn resync_required_signals_pane_id() {
    let mut state = AppState::new();
    let pane_id = PaneId::new();
    let resync = state.apply_server_event(ServerEvent::ResyncRequired { pane_id });
    assert_eq!(resync, Some(pane_id));
}

#[test]
fn history_reset_discards_displayed_rows_inflight_reads_and_search_results() {
    let mut app = AppState::new();
    let (ws, pane_id, _, _) = make_workspace_with_three_panes();
    app.set_workspaces(vec![ws]);
    app.toggle_search(pane_id);
    let search = app.search.as_mut().unwrap();
    search.push_text("hit");
    let stale_search = search.generation;
    search.set_results(
        12,
        vec![SearchMatch {
            continuations: Vec::new(),
            abs_row: 1,
            start_col: 0,
            end_col: 3,
        }],
    );
    let pane = app.panes.get_mut(&pane_id).unwrap();
    pane.viewport_rows = vec![make_row(0, 12, "live")];
    pane.set_scroll_offset(4);
    let initial = pane.begin_scrollback_request().unwrap();
    pane.apply_scrollback(initial, 12, vec![make_row(0, 8, "old")], None);
    pane.set_scroll_offset(5);
    let late = pane.begin_scrollback_request().unwrap();
    let reset = GridDelta {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id,
        seq: 10,
        cols: pane.summary.cols,
        rows: pane.summary.rows,
        cursor: pane.cursor,
        dirty_rows: vec![],
        history_generation: 1,
        scrollback_len: Some(0),
    };
    app.apply_server_event(ServerEvent::GridDelta(reset));
    let pane = app.panes.get_mut(&pane_id).unwrap();
    pane.apply_scrollback(late, 12, vec![make_row(0, 7, "wrong")], None);
    assert_eq!(pane.requested_scroll_offset, 0);
    assert_eq!(pane.scroll_offset, 0);
    assert_eq!(pane.scrollback_len, 0);
    assert_eq!(row_text(&pane.visible_rows()[0]), "live");
    assert!(!app.apply_search_results(pane_id, stale_search, 12, vec![]));
    assert!(app.search.as_ref().unwrap().matches.is_empty());
}

#[test]
fn switching_screens_resets_the_view_but_keeps_the_history_generation() {
    let mut app = AppState::new();
    let (ws, pane_id, _, _) = make_workspace_with_three_panes();
    app.set_workspaces(vec![ws]);
    app.toggle_search(pane_id);
    let search = app.search.as_mut().unwrap();
    search.push_text("hit");
    let stale_search = search.generation;
    let pane = app.panes.get_mut(&pane_id).unwrap();
    pane.viewport_rows = vec![make_row(0, 12, "live")];
    pane.scrollback_len = 12;
    pane.set_scroll_offset(4);
    let pending = pane.begin_scrollback_request().unwrap();
    let mut switch = GridDelta {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id,
        seq: 10,
        cols: pane.summary.cols,
        rows: pane.summary.rows,
        cursor: pane.cursor,
        dirty_rows: vec![make_row(0, 20, "alternate")],
        history_generation: 0,
        scrollback_len: Some(0),
    };
    switch.terminal_modes.alternate_screen = true;
    app.apply_server_event(ServerEvent::GridDelta(switch.clone()));
    assert!(!app.apply_search_results(pane_id, stale_search, 12, vec![]));
    let pane = app.panes.get_mut(&pane_id).unwrap();
    pane.apply_scrollback(pending, 12, vec![make_row(0, 8, "old")], None);
    assert_eq!(pane.history_generation(), 0);
    assert_eq!(pane.requested_scroll_offset, 0);
    assert_eq!(pane.scroll_offset, 0);
    assert_eq!(row_text(&pane.visible_rows()[0]), "alternate");

    pane.set_scroll_offset(0);
    switch.seq = 11;
    switch.terminal_modes.alternate_screen = false;
    switch.scrollback_len = Some(12);
    switch.dirty_rows = vec![make_row(0, 12, "live")];
    assert!(pane.apply_delta(switch.clone()));
    switch.seq = 12;
    assert!(!pane.apply_delta(switch));
    assert_eq!(pane.history_generation(), 0);
}

#[test]
fn resync_snapshot_invalidates_erased_history_even_if_new_lines_already_accumulated() {
    let mut app = AppState::new();
    let (ws, id, _, _) = make_workspace_with_three_panes();
    app.set_workspaces(vec![ws]);
    app.toggle_search(id);
    let search = app.search.as_mut().unwrap();
    search.push_text("old");
    let generation = search.generation;
    let pane = app.panes.get_mut(&id).unwrap();
    pane.set_scroll_offset(2);
    let pending = pane.begin_scrollback_request().unwrap();
    let reset = GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: id,
        seq: 4,
        cols: pane.summary.cols,
        rows: pane.summary.rows,
        cursor: pane.cursor,
        rows_data: vec![make_row(0, 50, "live")],
        scrollback_len: 5,
        history_generation: 1,
    };
    let mut stale = reset.clone();
    stale.history_generation = 0;
    stale.scrollback_len = 20;
    assert_eq!(app.apply_grid_snapshot(reset), None);
    assert_eq!(app.apply_grid_snapshot(stale), Some(id));
    assert!(!app.apply_search_results(id, generation, 20, vec![]));
    let pane = app.panes.get_mut(&id).unwrap();
    pane.apply_scrollback(pending, 20, vec![make_row(0, 1, "old")], None);
    assert_eq!(pane.scrollback_len, 5);
    assert_eq!(pane.requested_scroll_offset, 0);
    assert_eq!(row_text(&pane.visible_rows()[0]), "live");
}

#[test]
fn failed_runner_tracks_each_workspaces_last_completed_runner_results() {
    let (mut ws, agent, _, first) = make_workspace_with_three_panes();
    let second = make_pane_summary(ws.id, PaneRole::Runner);
    let second_id = second.id;
    ws.panes.push(second);
    let (mut other, _, _, other_runner) = make_workspace_with_three_panes();
    other.panes.last_mut().unwrap().status = PaneStatus::Exited { code: Some(4) };
    let mut state = AppState::new();
    state.set_workspaces(vec![ws, other]);
    assert_eq!(
        state.failed_runner(&state.workspaces[1]),
        Some(other_runner)
    );
    for id in [agent, first, second_id] {
        state.apply_server_event(ServerEvent::CommandFinished {
            pane_id: id,
            command: None,
            exit_code: 1,
            has_failure_trace: true,
        });
    }
    assert_eq!(state.failed_runner(&state.workspaces[0]), Some(second_id));
    assert!(!state.sidebar_runner_passed(&state.workspaces[0]));
    // Reconnected daemon summaries may retain a trace from before a successful run.
    state
        .panes
        .get_mut(&second_id)
        .unwrap()
        .summary
        .last_exit_code = Some(0);
    assert_eq!(state.failed_runner(&state.workspaces[0]), Some(first));
    assert!(state.sidebar_runner_passed(&state.workspaces[0]));
    state.remove_session(first);
    assert_eq!(state.failed_runner(&state.workspaces[0]), None);
}

#[test]
fn command_finished_updates_runner_failure_badge_and_workspace_summary() {
    let mut state = AppState::new();
    let (ws, _, _, runner_id) = make_workspace_with_three_panes();
    state.set_workspaces(vec![ws]);
    assert!(!state.runner_has_failure());

    state.apply_server_event(ServerEvent::CommandFinished {
        pane_id: runner_id,
        command: Some("cargo test".to_string()),
        exit_code: 101,
        has_failure_trace: true,
    });

    assert!(state.runner_has_failure());
    let runner = state.panes.get(&runner_id).unwrap();
    assert_eq!(runner.summary.last_exit_code, Some(101));
    assert!(runner.summary.has_failure_trace);

    let ws_runner = state
        .workspace_panes(state.active_workspace().unwrap())
        .find(|p| p.id == runner_id)
        .unwrap();
    assert_eq!(ws_runner.last_exit_code, Some(101));
    assert!(ws_runner.has_failure_trace);

    // Subsequent passing command clears failure badge
    state.apply_server_event(ServerEvent::CommandFinished {
        pane_id: runner_id,
        command: Some("cargo test".to_string()),
        exit_code: 0,
        has_failure_trace: false,
    });
    assert!(!state.runner_has_failure());
    assert_eq!(
        state.panes.get(&runner_id).unwrap().summary.last_exit_code,
        Some(0)
    );
}

#[test]
fn stacked_pane_focus_follows_vertical_order() {
    let mut state = AppState::new();
    assert_eq!(
        state.focus_direction(FocusDirection::Down, true),
        PaneRole::Service
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Down, true),
        PaneRole::Runner
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Up, true),
        PaneRole::Service
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Up, true),
        PaneRole::Agent
    );
}

#[test]
fn directional_focus_navigates_three_pane_layout() {
    let mut state = AppState::new();
    assert_eq!(state.focused_role, PaneRole::Agent);

    assert_eq!(
        state.focus_direction(FocusDirection::Right, false),
        PaneRole::Service
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Down, false),
        PaneRole::Runner
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Up, false),
        PaneRole::Service
    );
    assert_eq!(
        state.focus_direction(FocusDirection::Left, false),
        PaneRole::Agent
    );
    // Moving left from Agent is a no-op
    assert_eq!(
        state.focus_direction(FocusDirection::Left, false),
        PaneRole::Agent
    );
}

#[test]
fn workspace_runtime_updated_replaces_bound_ports_and_containers() {
    use daedalus_proto::{ContainerHealth, PortMapping, PortSource};

    let mut state = AppState::new();
    let (ws, _, _, _) = make_workspace_with_three_panes();
    let ws_id = ws.id;
    state.set_workspaces(vec![ws]);

    let ports = vec![
        PortMapping {
            host_port: 3100,
            container_port: Some(3000),
            service: Some("web".to_string()),
            source: PortSource::Docker,
        },
        PortMapping {
            host_port: 5532,
            container_port: None,
            service: None,
            source: PortSource::LocalProcess,
        },
    ];
    let containers = vec![ContainerHealth {
        name: "demo-wt1-web-1".to_string(),
        service: Some("web".to_string()),
        state: "running".to_string(),
        health: Some("healthy".to_string()),
        ports: vec![3100],
    }];

    assert_eq!(
        state.apply_server_event(ServerEvent::WorkspaceRuntimeUpdated {
            workspace_id: ws_id,
            bound_ports: ports.clone(),
            containers: containers.clone(),
            git_status: None,
            git_branch: None,
        }),
        None
    );

    let updated = state.active_workspace().unwrap();
    assert_eq!(updated.bound_ports, ports);
    assert_eq!(updated.containers, containers);

    // Unknown workspace ID is safely ignored
    assert_eq!(
        state.apply_server_event(ServerEvent::WorkspaceRuntimeUpdated {
            workspace_id: WorkspaceId::new(),
            bound_ports: Vec::new(),
            containers: Vec::new(),
            git_status: None,
            git_branch: None,
        }),
        None
    );
    assert_eq!(state.active_workspace().unwrap().bound_ports.len(), 2);
}

#[test]
fn external_status_updated_upserts_by_source_and_caps_at_limit() {
    use daedalus_proto::StatusLevel;

    let mut state = AppState::new();
    let (ws, _, _, _) = make_workspace_with_three_panes();
    let ws_id = ws.id;
    state.set_workspaces(vec![ws]);

    let mk_status = |source: &str, level: StatusLevel, label: &str| ExternalStatus {
        pane_id: None,
        sequence: None,
        source: source.to_string(),
        level,
        label: label.to_string(),
        detail: None,
        updated_at_ms: 1,
    };

    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("phrourion", StatusLevel::Warn, "3 dirty"),
    });
    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("cassandra", StatusLevel::Error, "retry"),
    });
    assert_eq!(state.active_workspace().unwrap().external_statuses.len(), 2);

    // Upsert existing source updates it without duplicating
    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("phrourion", StatusLevel::Ok, "clean"),
    });
    let statuses = &state.active_workspace().unwrap().external_statuses;
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0].source, "cassandra");
    assert_eq!(statuses[1].source, "phrourion");
    assert_eq!(statuses[1].label, "clean");
    assert_eq!(statuses[1].level, StatusLevel::Ok);

    // Exceeding MAX_EXTERNAL_STATUSES evicts oldest
    for i in 0..MAX_EXTERNAL_STATUSES {
        state.apply_server_event(ServerEvent::ExternalStatusUpdated {
            workspace_id: ws_id,
            status: mk_status(&format!("src-{i}"), StatusLevel::Info, "ok"),
        });
    }
    assert_eq!(
        state.active_workspace().unwrap().external_statuses.len(),
        MAX_EXTERNAL_STATUSES
    );
}

#[test]
fn external_status_updated_clears_matching_source_on_empty_label() {
    use daedalus_proto::StatusLevel;

    let mut state = AppState::new();
    let (ws, _, _, _) = make_workspace_with_three_panes();
    let ws_id = ws.id;
    state.set_workspaces(vec![ws]);

    let mk_status = |source: &str, label: &str| ExternalStatus {
        pane_id: None,
        sequence: None,
        source: source.to_string(),
        level: StatusLevel::Info,
        label: label.to_string(),
        detail: None,
        updated_at_ms: 1,
    };

    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("phrourion", "3 dirty"),
    });
    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("cassandra", "ok"),
    });
    assert_eq!(state.active_workspace().unwrap().external_statuses.len(), 2);

    // Empty-label clear signal removes matching source without leaving a blank badge
    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("phrourion", ""),
    });
    let statuses = &state.active_workspace().unwrap().external_statuses;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].source, "cassandra");

    // Clearing an unknown source with whitespace label is a no-op
    state.apply_server_event(ServerEvent::ExternalStatusUpdated {
        workspace_id: ws_id,
        status: mk_status("unknown", "   "),
    });
    assert_eq!(state.active_workspace().unwrap().external_statuses.len(), 1);
}

#[test]
fn worktree_modal_and_picker_are_mutually_exclusive() {
    let mut state = AppState::new();
    assert!(!state.picker.open);
    assert!(!state.worktree_modal.open);

    state.open_picker_with(AgentPreset::Claude);
    assert!(state.picker.open);
    assert!(!state.worktree_modal.open);

    // Opening worktree modal closes picker and resets branch input
    state.open_worktree_modal();
    assert!(!state.picker.open);
    assert!(state.worktree_modal.open);
    state.worktree_modal.push_char('f');
    state.worktree_modal.push_char('e');
    state.worktree_modal.pop_char();
    assert_eq!(state.worktree_modal.branch_input, "f");

    // Opening picker closes worktree modal and clears input
    state.open_picker_with(AgentPreset::Agy);
    assert!(state.picker.open);
    assert!(!state.worktree_modal.open);
    assert!(state.worktree_modal.branch_input.is_empty());

    state.toggle_worktree_modal();
    assert!(!state.picker.open);
    assert!(state.worktree_modal.open);
    state.toggle_worktree_modal();
    assert!(!state.worktree_modal.open);
}

#[test]
fn dormant_workspace_helpers_prevent_double_spawning() {
    let mut state = AppState::new();
    let ws_id = WorkspaceId::new();
    let dormant = WorkspaceInfo {
        project: Default::default(),
        setup: None,
        default_panes_pending: None,
        stopped: false,
        id: ws_id,
        name: "dormant".to_string(),
        root_dir: PathBuf::from("/tmp/dormant"),
        slot_index: 0,
        injected_env: HashMap::new(),
        panes: Vec::new(),
        port_offset: 0,
        compose_project_name: None,
        compose_teardown_available: None,
        git_branch: None,
        git_status: None,
        bound_ports: Vec::new(),
        containers: Vec::new(),
        external_statuses: Vec::new(),
        manifest: None,
    };
    state.set_workspaces(vec![dormant]);

    // Dormant active workspace is detected before spawning begins
    assert_eq!(state.active_dormant_workspace().map(|w| w.id), Some(ws_id));
    assert!(state.mark_workspace_spawning(ws_id));
    // Second mark returns false and active_dormant_workspace suppresses double-spawn
    assert!(!state.mark_workspace_spawning(ws_id));
    assert!(state.active_dormant_workspace().is_none());

    // Clearing spawning flag without panes still sees it as dormant again
    state.finish_workspace_spawning(ws_id, false);
    assert_eq!(state.active_dormant_workspace().map(|w| w.id), Some(ws_id));

    // Legacy daemons infer completion from the first pane.
    assert!(state.mark_workspace_spawning(ws_id));
    state.register_pane(make_pane_summary(ws_id, PaneRole::Agent), false);
    state.finish_workspace_spawning(ws_id, false);
    assert!(state.active_dormant_workspace().is_none());

    // A newer daemon can explicitly report a partially provisioned workspace.
    state.active_workspace_mut().unwrap().default_panes_pending = Some(true);
    assert_eq!(state.active_dormant_workspace().map(|w| w.id), Some(ws_id));
    state.mark_workspace_spawning(ws_id);
    state.finish_workspace_spawning(ws_id, false);
    assert!(state.active_dormant_workspace().is_some());
    state.finish_workspace_spawning(ws_id, true);
    state.active_workspace_mut().unwrap().panes.clear();
    assert!(state.active_dormant_workspace().is_none());
}

#[test]
fn stale_search_results_are_ignored_when_generation_or_pane_mismatches() {
    let mut state = AppState::new();
    let (ws, agent_id, service_id, _) = make_workspace_with_three_panes();
    state.set_workspaces(vec![ws]);
    state.toggle_search(agent_id);

    let search = state.search.as_mut().unwrap();
    let gen_init = search.generation;
    search.push_text("err");
    let gen_err = search.generation;
    assert!(gen_err > gen_init);

    // User keeps typing before the response for "err" comes back
    search.push_text("or");
    let gen_error = search.generation;
    assert!(gen_error > gen_err);

    let stale_match = vec![SearchMatch {
        continuations: Vec::new(),
        abs_row: 3,
        start_col: 0,
        end_col: 3,
    }];
    let fresh_match = vec![SearchMatch {
        continuations: Vec::new(),
        abs_row: 8,
        start_col: 1,
        end_col: 6,
    }];

    // Stale generation from "err" is dropped
    assert!(!state.apply_search_results(agent_id, gen_err, 20, stale_match.clone()));
    assert!(state.search.as_ref().unwrap().matches.is_empty());

    // Results for a different pane are dropped
    assert!(!state.apply_search_results(service_id, gen_error, 20, fresh_match.clone()));
    assert!(state.search.as_ref().unwrap().matches.is_empty());

    // Matching pane_id + current generation applies cleanly
    assert!(state.apply_search_results(agent_id, gen_error, 20, fresh_match.clone()));
    assert_eq!(state.search.as_ref().unwrap().matches, fresh_match);

    // If user backspaces back to empty query, any in-flight response for earlier gen is dropped
    for _ in 0..5 {
        state.search.as_mut().unwrap().pop_char();
    }
    assert!(state.search.as_ref().unwrap().query.is_empty());
    assert!(!state.apply_search_results(agent_id, gen_error, 20, fresh_match));
    assert!(state.search.as_ref().unwrap().matches.is_empty());
}

#[test]
fn backspace_removes_one_grapheme_in_search_and_branch_fields() {
    let mut search = SearchState::new(PaneId::new());
    let mut branch = WorktreeModalState::default();
    // Some input methods deliver a base and its combining mark separately.
    for committed in ["e", "\u{301}", "🇳🇱", "👩🏽‍💻"] {
        search.push_text(committed);
        branch.push_text(committed);
    }
    for expected in ["e\u{301}🇳🇱", "e\u{301}", ""] {
        let generation = search.generation;
        search.set_results(0, Vec::new());
        assert!(search.pop_char());
        branch.pop_char();
        assert_eq!(search.query, expected);
        assert_eq!(branch.branch_input, expected);
        assert_ne!(search.generation, generation);
        assert!(!search.apply_results(generation, 0, Vec::new()));
    }
    let empty_generation = search.generation;
    assert!(!search.pop_char());
    branch.pop_char();
    assert!(branch.branch_input.is_empty());
    assert_eq!(search.generation, empty_generation);
}

#[test]
fn closing_and_reopening_search_rejects_earlier_session_results() {
    let mut state = AppState::new();
    let (ws, agent_id, _, _) = make_workspace_with_three_panes();
    state.set_workspaces(vec![ws]);

    // Session 1: open search, type "a", then close
    state.toggle_search(agent_id);
    state.search.as_mut().unwrap().push_text("a");
    let gen_session1 = state.search.as_ref().unwrap().generation;
    state.close_search();

    // Session 2: reopen search on same pane and type "z"
    state.toggle_search(agent_id);
    state.search.as_mut().unwrap().push_text("z");
    let gen_session2 = state.search.as_ref().unwrap().generation;
    assert_ne!(gen_session1, gen_session2);

    let old_match = vec![SearchMatch {
        continuations: Vec::new(),
        abs_row: 1,
        start_col: 0,
        end_col: 1,
    }];
    let new_match = vec![SearchMatch {
        continuations: Vec::new(),
        abs_row: 4,
        start_col: 2,
        end_col: 3,
    }];

    // Late response from session 1 is rejected even though query length matches
    assert!(!state.apply_search_results(agent_id, gen_session1, 10, old_match));
    assert!(state.search.as_ref().unwrap().matches.is_empty());

    // Current session 2 response applies cleanly
    assert!(state.apply_search_results(agent_id, gen_session2, 10, new_match.clone()));
    assert_eq!(state.search.as_ref().unwrap().matches, new_match);
}

#[test]
fn pending_close_retains_options_until_workspace_disappears() {
    let mut state = AppState::new();
    let (mut workspace, _, _, _) = make_workspace_with_three_panes();
    workspace.compose_project_name = Some("test".into());
    let id = workspace.id;
    state.set_workspaces(vec![workspace.clone()]);
    assert!(state.open_close_modal_for_workspace(id));
    state.close_modal.toggle_compose();
    state.close_modal.submitting = true;
    state.close_modal.toggle_compose();
    state.set_workspaces(vec![workspace]);
    assert!(state.close_modal.open);
    assert!(!state.close_modal.compose_down);
    state.set_workspaces(Vec::new());
    assert!(!state.close_modal.open);
    assert!(!state.close_modal.submitting);
}

#[test]
fn close_workspace_modal_defaults_toggles_and_mutual_exclusion() {
    let mut state = AppState::new();
    let (mut primary_ws, agent_id, _, _) = make_workspace_with_three_panes();
    primary_ws.name = "primary".to_string();
    primary_ws.git_branch = Some("master".to_string());
    primary_ws.git_status = Some(GitWorkspaceStatus {
        is_worktree: false,
        dirty: false,
        ahead: 0,
        behind: 0,
    });

    let (mut wt_ws, _, _, _) = make_workspace_with_three_panes();
    wt_ws.name = "feat-wt".to_string();
    wt_ws.compose_project_name = Some("daedalus-wt1".to_string());
    wt_ws.git_branch = Some("feat/wt".to_string());
    wt_ws.git_status = Some(GitWorkspaceStatus {
        is_worktree: true,
        dirty: true,
        ahead: 2,
        behind: 1,
    });
    let primary_id = primary_ws.id;
    let wt_id = wt_ws.id;

    state.set_workspaces(vec![primary_ws, wt_ws]);
    state.open_picker_with(AgentPreset::Claude);
    state.toggle_search(agent_id);

    // Opening close modal for worktree workspace closes search/modals and sets defaults
    assert!(state.open_close_modal_for_workspace(wt_id));
    assert!(!state.picker.open);
    assert!(state.search.is_none());
    assert!(state.close_modal.open);
    assert_eq!(state.close_modal.workspace_id, Some(wt_id));
    assert_eq!(state.close_modal.workspace_name, "feat-wt");
    assert_eq!(state.close_modal.branch.as_deref(), Some("feat/wt"));
    assert!(state.close_modal.is_worktree);
    assert!(state.close_modal.is_dirty);
    assert!(state.close_modal.has_compose);
    assert!(state.close_modal.compose_down);
    assert!(!state.close_modal.remove_worktree);
    assert!(!state.close_modal.force_remove_worktree);

    // Force cannot be toggled before remove_worktree is enabled
    state.close_modal.toggle_force();
    assert!(!state.close_modal.force_remove_worktree);

    // Enable remove_worktree, then enable force
    state.close_modal.toggle_worktree();
    assert!(state.close_modal.remove_worktree);
    state.close_modal.toggle_force();
    assert!(state.close_modal.force_remove_worktree);

    // Disabling remove_worktree also clears force_remove_worktree
    state.close_modal.toggle_worktree();
    assert!(!state.close_modal.remove_worktree);
    assert!(!state.close_modal.force_remove_worktree);

    // Toggle compose off/on
    state.close_modal.toggle_compose();
    assert!(!state.close_modal.compose_down);
    state.close_modal.toggle_compose();
    assert!(state.close_modal.compose_down);

    // Clean worktree can toggle remove_worktree, but cannot enable force_remove_worktree
    let (mut clean_wt, _, _, _) = make_workspace_with_three_panes();
    clean_wt.name = "clean-wt".to_string();
    clean_wt.git_status = Some(GitWorkspaceStatus {
        is_worktree: true,
        dirty: false,
        ahead: 0,
        behind: 0,
    });
    let clean_wt_id = clean_wt.id;
    state.upsert_workspace(clean_wt);
    assert!(state.open_close_modal_for_workspace(clean_wt_id));
    assert!(state.close_modal.is_worktree);
    assert!(!state.close_modal.is_dirty);
    state.close_modal.toggle_worktree();
    assert!(state.close_modal.remove_worktree);
    state.close_modal.toggle_force();
    assert!(!state.close_modal.force_remove_worktree);

    // Primary checkout cannot enable remove_worktree or force
    assert!(state.open_close_modal_for_workspace(primary_id));
    assert!(!state.close_modal.is_worktree);
    assert!(!state.close_modal.has_compose);
    assert!(!state.close_modal.compose_down);
    state.close_modal.toggle_worktree();
    assert!(!state.close_modal.remove_worktree);
    state.close_modal.toggle_force();
    assert!(!state.close_modal.force_remove_worktree);
}

#[test]
fn close_workspace_refreshes_dirty_consent_without_losing_reviewed_choices() {
    let (mut workspace, _, _, _) = make_workspace_with_three_panes();
    workspace.git_status = Some(GitWorkspaceStatus {
        is_worktree: true,
        dirty: false,
        ahead: 0,
        behind: 0,
    });
    let mut state = AppState::new();
    state.set_workspaces(vec![workspace.clone()]);
    assert!(state.open_close_modal_for_workspace(workspace.id));
    state.close_modal.toggle_worktree();
    let session = state.close_modal.session();

    workspace.git_status.as_mut().unwrap().dirty = true;
    state.upsert_workspace(workspace.clone());
    assert_eq!(state.close_modal.session(), session);
    assert!(state.close_modal.is_dirty && state.close_modal.remove_worktree);
    assert!(!state.close_modal.force_remove_worktree);
    state.close_modal.toggle_force();

    state.apply_workspace_runtime(
        workspace.id,
        Vec::new(),
        Vec::new(),
        workspace.git_status,
        Some("updated".into()),
    );
    assert_eq!(state.close_modal.branch.as_deref(), Some("updated"));
    assert!(state.close_modal.is_dirty && state.close_modal.remove_worktree);
    assert!(!state.close_modal.force_remove_worktree);

    workspace.git_status.as_mut().unwrap().dirty = false;
    state.set_workspaces(vec![workspace]);
    assert!(state.close_modal.remove_worktree);
    assert!(!state.close_modal.force_remove_worktree);
}

#[test]
fn a_waiting_agent_has_priority_in_its_background_workspace() {
    let (active, _, _, _) = make_workspace_with_three_panes();
    let (mut background, waiting, _, _) = make_workspace_with_three_panes();
    let mut later = background.panes[0].clone();
    later.id = PaneId::new();
    later.agent_state = Some(AgentState::Thinking);
    background.panes.push(later);
    let id = background.id;
    let mut state = AppState::new();
    state.set_workspaces(vec![active, background]);
    state.apply_agent_state(id, waiting, AgentState::WaitingForApproval);
    assert_eq!(
        state.workspace_agent_state(&state.workspaces[1]),
        Some(inbox::InboxStatus::Agent(AgentState::WaitingForApproval))
    );
    state.panes.get_mut(&waiting).unwrap().summary.status = PaneStatus::Exited { code: None };
    assert_eq!(
        state.workspace_agent_state(&state.workspaces[1]),
        Some(inbox::InboxStatus::Agent(AgentState::Thinking))
    );
}

#[test]
fn agent_state_and_workspace_runtime_updates_sync_state() {
    let mut state = AppState::new();
    let (ws, agent_id, _, _) = make_workspace_with_three_panes();
    let ws_id = ws.id;
    state.set_workspaces(vec![ws]);

    assert_eq!(
        state.workspace_agent_state(state.active_workspace().unwrap()),
        None
    );

    state.apply_server_event(ServerEvent::AgentStateChanged {
        workspace_id: ws_id,
        pane_id: agent_id,
        state: AgentState::WaitingForApproval,
    });

    assert_eq!(
        state.panes.get(&agent_id).unwrap().summary.agent_state,
        Some(AgentState::WaitingForApproval)
    );
    assert_eq!(
        state.workspace_agent_state(state.active_workspace().unwrap()),
        Some(inbox::InboxStatus::Agent(AgentState::WaitingForApproval))
    );

    let gs = GitWorkspaceStatus {
        is_worktree: true,
        dirty: true,
        ahead: 3,
        behind: 1,
    };
    state.apply_server_event(ServerEvent::WorkspaceRuntimeUpdated {
        workspace_id: ws_id,
        bound_ports: Vec::new(),
        containers: Vec::new(),
        git_status: Some(gs),
        git_branch: Some("feat/v0.0.3".to_string()),
    });
    let updated = state.active_workspace().unwrap();
    assert_eq!(updated.git_status, Some(gs));
    assert_eq!(updated.git_branch.as_deref(), Some("feat/v0.0.3"));
}

#[test]
fn repeated_role_shortcut_selects_a_specific_session_and_restores_it() {
    let mut state = AppState::new();
    let (mut first, original, _, _) = make_workspace_with_three_panes();
    let second_agent = make_pane_summary(first.id, PaneRole::Agent);
    let newest = second_agent.id;
    first.panes.push(second_agent);
    let (other, _, _, _) = make_workspace_with_three_panes();
    state.set_workspaces(vec![first, other]);
    assert_eq!(state.focused_pane_id(), Some(newest));
    state.focus_role_shortcut(PaneRole::Agent);
    assert_eq!(state.focused_pane_id(), Some(original));
    state.cycle_workspace(1);
    state.focus_role_shortcut(PaneRole::Runner);
    state.cycle_workspace(-1);
    assert_eq!(state.focused_pane_id(), Some(original));
    state.focus_role_shortcut(PaneRole::Agent);
    assert_eq!(state.focused_pane_id(), Some(newest));
    state.cycle_workspace(1);
    assert_eq!(state.focused_role, PaneRole::Runner);
}

#[test]
fn clicking_a_different_pane_releases_keyboard_input_from_search() {
    let (workspace, agent, _, _) = make_workspace_with_three_panes();
    let mut state = AppState::new();
    state.set_workspaces(vec![workspace]);
    state.toggle_search(agent);
    state.focus_clicked_pane(PaneRole::Agent);
    assert_eq!(state.search.as_ref().unwrap().pane_id, agent);
    state.focus_clicked_pane(PaneRole::Service);
    assert_eq!(state.focused_role, PaneRole::Service);
    assert!(state.search.is_none());
}

#[test]
fn next_failed_workspace_visits_current_then_wraps_in_sidebar_order() {
    let (mut primary, _, _, first) = make_workspace_with_three_panes();
    let (mut unrelated, _, _, second) = make_workspace_with_three_panes();
    let (mut linked, _, _, third) = make_workspace_with_three_panes();
    primary.project.repository = Some("/one".into());
    linked.project.repository = primary.project.repository.clone();
    unrelated.project.repository = Some("/two".into());
    let expected = [
        (primary.id, first),
        (linked.id, third),
        (unrelated.id, second),
    ];
    let mut state = AppState::new();
    state.set_workspaces(vec![primary, unrelated, linked]);
    assert_eq!(state.next_failed_workspace(), None);
    for (_, id) in expected {
        state.panes.get_mut(&id).unwrap().summary.last_exit_code = Some(1);
    }
    for (ws, pane) in expected {
        assert_eq!(state.next_failed_workspace(), Some(ws));
        state.select_workspace(ws);
        state.select_session(ws, PaneRole::Runner, pane);
    }
    assert_eq!(state.next_failed_workspace(), Some(expected[0].0));
}

#[test]
fn workspace_shortcuts_follow_repository_groups_in_sidebar_order() {
    let (mut primary, _, _, _) = make_workspace_with_three_panes();
    let (mut unrelated, _, _, _) = make_workspace_with_three_panes();
    let (mut linked, _, _, _) = make_workspace_with_three_panes();
    primary.project.repository = Some("/one".into());
    linked.project.repository = primary.project.repository.clone();
    unrelated.project.repository = Some("/two".into());
    let expected = [primary.id, linked.id, unrelated.id];
    let mut state = AppState::new();
    state.set_workspaces(vec![primary, unrelated, linked]);
    assert_eq!(state.cycle_workspace(1), Some(expected[1]));
    assert_eq!(state.cycle_workspace(1), Some(expected[2]));
    assert_eq!(state.cycle_workspace(1), Some(expected[0]));
    assert_eq!(state.cycle_workspace(-1), Some(expected[2]));
}

#[test]
fn cycle_workspace_wraps_cleanly_forward_and_backward() {
    let mut state = AppState::new();
    assert_eq!(state.cycle_workspace(1), None);
    assert_eq!(state.cycle_workspace(-1), None);

    let (ws1, _, _, _) = make_workspace_with_three_panes();
    let (ws2, _, _, _) = make_workspace_with_three_panes();
    let (ws3, _, _, _) = make_workspace_with_three_panes();
    let id1 = ws1.id;
    let id2 = ws2.id;
    let id3 = ws3.id;
    state.set_workspaces(vec![ws1, ws2, ws3]);
    assert_eq!(state.active_workspace_id, Some(id1));

    assert_eq!(state.cycle_workspace(1), Some(id2));
    assert_eq!(state.cycle_workspace(1), Some(id3));
    assert_eq!(state.cycle_workspace(1), Some(id1));
    assert_eq!(state.cycle_workspace(-1), Some(id3));
    assert_eq!(state.cycle_workspace(-1), Some(id2));
    assert_eq!(state.cycle_workspace(-1), Some(id1));
}

#[test]
fn runner_overrides_and_failure_details_leave_agent_selected() {
    let (mut ws, agent, _, runner) = make_workspace_with_three_panes();
    let id = ws.id;
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        runner_widget: Some(daedalus_proto::WidgetConfig {
            label: Some("Compiler".into()),
            preset: Some("cargo-check".into()),
            show_duration: Some(false),
            show_warnings: Some(false),
        }),
        ..Default::default()
    });
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.panes.get_mut(&runner).unwrap().insight = Some(daedalus_proto::RunnerInsight {
        phase: "Failed".into(),
        elapsed_secs: 42,
        warnings: 2,
        diagnostic: Some("error[E0308]".into()),
        ..Default::default()
    });
    assert_eq!(
        state.focused_widget_label(PaneRole::Runner).as_deref(),
        Some("Compiler · Failed · View failure ›")
    );
    state.panes.get_mut(&runner).unwrap().show_diagnostic = true;
    assert_eq!(
        state.focused_widget_label(PaneRole::Runner).as_deref(),
        Some("‹  error[E0308]")
    );
    assert_eq!(state.focused_pane_id(), Some(agent));
    state.workspace_widgets.insert(
        id,
        crate::workspace_widgets::WorkspaceWidgets {
            runner: daedalus_proto::WidgetConfig {
                label: Some("Type check".into()),
                show_warnings: Some(true),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    // The local name and warnings override the manifest while its duration setting stays in effect.
    assert_eq!(
        state.widget_label(PaneRole::Runner).as_deref(),
        Some("Type check · Failed · 2 warnings")
    );
}

#[test]
fn cargo_widget_fallback_recognizes_the_toolchain_selector() {
    let (mut ws, _, _, runner) = make_workspace_with_three_panes();
    ws.manifest = Some(daedalus_proto::WorkspaceManifest {
        runner_command: Some(vec!["cargo".into(), "test".into()]),
        ..Default::default()
    });
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.session_names.remove(&runner);
    let pane = state.panes.get_mut(&runner).unwrap();
    pane.summary.status = PaneStatus::Busy;
    pane.insight = Some(daedalus_proto::RunnerInsight {
        phase: "Testing".into(),
        passed: 3,
        failed: 1,
        warnings: 2,
        elapsed_secs: 7,
        ..Default::default()
    });
    assert_eq!(
        state.widget_label(PaneRole::Runner).unwrap(),
        "Workspace tests · Testing · 3 passed · 1 failed · 7s"
    );
    state.workspaces[0]
        .manifest
        .as_mut()
        .unwrap()
        .runner_command
        .as_mut()
        .unwrap()[1] = "check".into();
    assert_eq!(
        state.widget_label(PaneRole::Runner).unwrap(),
        "Compiler · Testing · 3 passed · 1 failed · 2 warnings · 7s"
    );
    state.workspaces[0]
        .manifest
        .as_mut()
        .unwrap()
        .runner_command
        .as_mut()
        .unwrap()
        .insert(1, "+stable".into());
    assert_eq!(
        state.widget_label(PaneRole::Runner).unwrap(),
        "Compiler · Testing · 3 passed · 1 failed · 2 warnings · 7s"
    );
    state.workspaces[0].manifest.as_mut().unwrap().runner_widget =
        Some(daedalus_proto::WidgetConfig {
            preset: Some("command".into()),
            ..Default::default()
        });
    assert_eq!(
        state.widget_label(PaneRole::Runner).unwrap(),
        "Runner · Running · 7s"
    );
    assert!(state.widget_diagnostic().is_none());
}

#[test]
fn service_widget_only_advertises_ports_while_live() {
    let (mut ws, _, service, _) = make_workspace_with_three_panes();
    ws.bound_ports.push(daedalus_proto::PortMapping {
        host_port: 3141,
        container_port: None,
        service: None,
        source: daedalus_proto::PortSource::LocalProcess,
    });
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.session_names.remove(&service);
    state.panes.get_mut(&service).unwrap().summary.status = PaneStatus::Busy;
    assert_eq!(
        state.widget_label(PaneRole::Service).unwrap(),
        "Service · Running · workspace :3141"
    );
    for (code, label) in [
        (Some(0), "Completed"),
        (Some(1), "Failed"),
        (None, "Stopped"),
    ] {
        state.panes.get_mut(&service).unwrap().summary.status = PaneStatus::Exited { code };
        assert_eq!(
            state.widget_label(PaneRole::Service).unwrap(),
            format!("Service · {label}")
        );
    }
}

#[test]
fn bottom_bar_cargo_runs_use_the_launched_presets_warning_defaults() {
    use crate::assignments::CargoPreset;
    let (ws, _, _, runner) = make_workspace_with_three_panes();
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    for (preset, expected) in [
        (CargoPreset::Test, "Cargo Test · Compiling · 4s"),
        (
            CargoPreset::Check,
            "Cargo Check · Compiling · 2 warnings · 4s",
        ),
    ] {
        let pane = state.panes.get_mut(&runner).unwrap();
        pane.cargo_preset = Some(preset);
        pane.summary.status = PaneStatus::Busy;
        pane.insight = Some(daedalus_proto::RunnerInsight {
            phase: "Compiling".into(),
            warnings: 2,
            elapsed_secs: 4,
            ..Default::default()
        });
        assert_eq!(
            state.widget_label(PaneRole::Runner).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn cargo_runner_launch_identity_survives_refresh_and_new_clients() {
    use crate::assignments::CargoPreset;

    for preset in CargoPreset::ALL {
        let (mut ws, _, _, runner) = make_workspace_with_three_panes();
        ws.panes
            .iter_mut()
            .find(|pane| pane.id == runner)
            .unwrap()
            .launch_preset = Some(preset.launch_tag().into());
        let mut first_client = AppState::new();
        let mut second_client = AppState::new();
        first_client.set_workspaces(vec![ws.clone()]);
        first_client.set_workspaces(vec![ws.clone()]);
        second_client.set_workspaces(vec![ws]);
        for client in [&first_client, &second_client] {
            let active = client.active_workspace().unwrap();
            assert!(
                client
                    .terminal_tabs(active)
                    .iter()
                    .any(|(id, name)| *id == runner && name == preset.label())
            );
            assert_eq!(client.panes[&runner].cargo_preset, Some(preset));
        }
    }
}

#[test]
fn active_overlay_matches_visible_dialog_precedence_and_keeps_search_last() {
    let mut state = AppState::new();
    state.search = Some(SearchState::new(PaneId::new()));
    assert_eq!(state.active_overlay(), Some(ActiveOverlay::Search));
    state.picker.open = true;
    state.action_palette.open = true;
    assert_eq!(state.active_overlay(), Some(ActiveOverlay::ActionPalette));
    state.settings.open = true;
    state.workspace_form.open = true;
    assert_eq!(state.active_overlay(), Some(ActiveOverlay::WorkspaceForm));
    state.setup_review.open = true;
    assert_eq!(state.active_overlay(), Some(ActiveOverlay::SetupReview));
}

#[test]
fn global_palette_filters_commands_and_resets_selection() {
    let mut state = AppState::new();
    state.open_action_palette();
    state.action_palette.global = true;
    assert!(
        state
            .global_palette_commands()
            .iter()
            .any(|action| action.label() == "New workspace")
    );
    assert!(
        !state
            .global_palette_commands()
            .iter()
            .any(|action| action.label() == "Close terminal")
    );

    state.action_palette.selected_index = 4;
    state.action_palette.set_query("WORK SPACE".into());
    assert_eq!(state.action_palette.selected_index, 0);
    assert!(state.global_palette_commands().is_empty());
    state.action_palette.set_query("NEW work".into());
    assert_eq!(
        state
            .global_palette_commands()
            .iter()
            .map(|action| action.label())
            .collect::<Vec<_>>(),
        ["New workspace"]
    );
}

#[test]
fn new_state_keeps_initial_view_values() {
    let state = AppState::new();
    assert_eq!(state.hover.workspace_control, None);
    assert!(!state.hover.sidebar_sharing);
    assert!(!state.hover.sidebar_activity);
    assert_eq!(state.hover.diagnostic_action, None);
    assert_eq!(state.hover.terminal_tool, None);
    assert_eq!(state.sidebar.override_panel, None);
    assert_eq!(state.sidebar.panels, [false; 2]);
    assert_eq!(state.sidebar.scroll, 0.);
    assert!(state.local_prompt.prompt.is_none());
    assert!(!state.local_prompt.approve_focused);
    assert_eq!(state.local_prompt.scroll, 0);
    assert_eq!(state.local_prompt.scroll_limit, 0);
}

#[test]
fn new_state_keeps_initial_feedback_values() {
    let state = AppState::new();
    assert!(state.image_preview.current.is_none());
    assert!(state.image_preview.pending.is_none());
    assert!(state.toast.current.is_none());
    assert_eq!(state.toast.widget_level, None);
    assert!(state.toast.paused_at.is_none());
    assert!(!state.daemon_features.worktree_discovery);
    assert!(!state.daemon_features.workbench);
    assert!(!state.daemon_features.workspace_activity);
}

#[test]
fn automatic_terminal_title_follows_activity_without_replacing_saved_names() {
    let (mut ws, agent, _, _) = make_workspace_with_three_panes();
    let mut state = AppState::new();
    ws.panes[0].status = PaneStatus::Busy;
    ws.panes[0].cwd = Some("/tmp/repo/frontend".into());
    state.set_workspaces(vec![ws.clone()]);
    assert_eq!(state.terminal_label(agent).unwrap(), "Agent · frontend");
    ws.panes[0].session_name = Some("Reviewer".into());
    state.set_workspaces(vec![ws]);
    assert_eq!(state.terminal_label(agent).unwrap(), "Reviewer");
}

#[test]
fn automatic_titles_follow_live_agent_activity_between_membership_updates() {
    use daedalus_proto::types::{PaneTabActivity, TerminalActivity};
    let (mut ws, pane_id, _, _) = make_workspace_with_three_panes();
    let workspace_id = ws.id;
    ws.panes[0].cwd = Some("/tmp/repo/frontend".into());
    ws.panes[0].tab_activity = Some(PaneTabActivity {
        attention_seq: 0,
        working_frame: Some('⠋'),
    });
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    state.titles.entry(workspace_id).or_default().workspace = Some(String::new());
    let title = |state: &AppState| state.workspace_title(state.active_workspace().unwrap());
    assert_eq!(title(&state), "Agent · frontend · Running");

    state.apply_grid_snapshot(GridSnapshot {
        pane_id,
        seq: 1,
        cols: 80,
        rows: 24,
        activity: Some(TerminalActivity {
            title: "codex".into(),
            attention_seq: 1,
        }),
        insight: None,
        terminal_modes: Default::default(),
        cursor: CursorState::default(),
        rows_data: vec![],
        history_generation: 0,
        scrollback_len: 0,
    });
    assert_eq!(title(&state), "demo");
    assert_eq!(state.terminal_label(pane_id).unwrap(), "Agent");
    let delta = |seq, activity| {
        ServerEvent::GridDelta(GridDelta {
            pane_id,
            seq,
            cols: 80,
            rows: 24,
            activity,
            insight: None,
            terminal_modes: Default::default(),
            cursor: CursorState::default(),
            dirty_rows: vec![],
            history_generation: 0,
            scrollback_len: None,
        })
    };
    state.apply_server_event(delta(
        2,
        Some(TerminalActivity {
            title: "⠋ processing".into(),
            attention_seq: 1,
        }),
    ));
    assert_eq!(title(&state), "Agent · frontend · Running");
    state.apply_server_event(delta(3, None));
    assert_eq!(title(&state), "demo");

    let agent = |state| ServerEvent::AgentStateChanged {
        workspace_id,
        pane_id,
        state,
    };
    state.apply_server_event(agent(AgentState::Thinking));
    assert_eq!(state.terminal_label(pane_id).unwrap(), "Agent · frontend");
    state.apply_server_event(agent(AgentState::Idle));
    assert_eq!(title(&state), "demo");
}

#[test]
fn status_source_sequence_keeps_panes_workspace_and_legacy_separate() {
    let (ws, first, second, _) = make_workspace_with_three_panes();
    let workspace_id = ws.id;
    let mut state = AppState::new();
    state.set_workspaces(vec![ws]);
    let update = |pane_id, sequence, label: &str| ServerEvent::ExternalStatusUpdated {
        workspace_id,
        status: ExternalStatus {
            pane_id,
            sequence,
            source: "ci".into(),
            label: label.into(),
            level: daedalus_proto::StatusLevel::Info,
            detail: None,
            updated_at_ms: 10,
        },
    };
    for event in [
        update(None, None, "legacy"),
        update(None, Some(1), "workspace"),
        update(Some(first), Some(2), "first"),
        update(Some(second), Some(1), "second"),
        update(Some(first), Some(1), ""),
        update(Some(first), Some(2), "duplicate"),
        update(Some(second), Some(1), ""),
    ] {
        state.apply_server_event(event);
    }
    let statuses = &state.active_workspace().unwrap().external_statuses;
    assert_eq!(
        statuses
            .iter()
            .map(|s| s.label.as_str())
            .collect::<Vec<_>>(),
        ["legacy", "workspace", "first"]
    );
    assert!(
        crate::sidebar_content::status_scope_prefix(&statuses[2])
            .contains(&first.0.to_string()[..8])
    );
    state.apply_server_event(update(None, None, ""));
    assert_eq!(state.active_workspace().unwrap().external_statuses.len(), 2);
}
