use super::*;
use daedalus_proto::{Cell, GridRow, GridSnapshot};

#[test]
fn terminal_readiness_starts_the_hydrated_dormant_workspace() {
    let mut w = Workbench::new();
    let mut dormant = workspace("Dormant");
    let id = dormant.id;
    dormant.panes.clear();
    dormant.default_panes_pending = Some(true);

    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![dormant]));
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(matches!(
        w.command(),
        UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == id
    ));
    assert!(w.idle());
}

#[test]
fn workspace_actions_retry_incomplete_default_terminals() {
    let mut w = Workbench::new();
    let mut dormant = workspace("Dormant");
    let id = dormant.id;
    dormant.panes.clear();
    dormant.default_panes_pending = Some(true);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![dormant]));
    assert!(
        matches!(w.command(), UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == id)
    );
    let retry = |w: &Workbench| {
        w.app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .position(|entry| entry.label() == "Start default terminals")
    };
    w.app.open_workspace_actions();
    assert_eq!(retry(&w), None);
    w.app.state.action_palette.close();
    w.app.handle_daemon_event(UiEvent::WorkspacePanesEnsured {
        workspace_id: id,
        complete: false,
    });
    w.app.open_workspace_actions();
    assert_eq!(
        w.app
            .state
            .terminal_guidance(PaneRole::Agent)
            .and_then(|(_, hint)| hint),
        Some("Choose Launch → Start default terminals.")
    );
    w.app.state.action_palette.selected_index = retry(&w).expect("start default terminals action");
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        matches!(w.command(), UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == id)
    );
    w.app.open_workspace_actions();
    assert_eq!(retry(&w), None);
    w.app.state.action_palette.close();
    w.app.handle_daemon_event(UiEvent::WorkspacePanesEnsured {
        workspace_id: id,
        complete: true,
    });
    w.app.open_workspace_actions();
    assert_eq!(retry(&w), None);
    assert!(w.idle());
}

#[test]
fn selecting_an_existing_pane_retries_failed_deferred_hydration() {
    let mut w = Workbench::new();
    let current = workspace("Current");
    let inactive = workspace("Background");
    let pane_id = inactive.panes[0].id;
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        current.clone(),
        inactive.clone(),
    ]));
    assert_eq!(w.app.state.active_workspace_id, Some(current.id));
    assert!(w.app.state.panes.contains_key(&pane_id));

    let failed = |retry_on_visible| UiEvent::DeferredSnapshot {
        pane_id,
        snapshot: None,
        retry_on_visible,
    };
    let snapshot = |seq, retry_on_visible| UiEvent::DeferredSnapshot {
        pane_id,
        snapshot: Some(GridSnapshot {
            pane_id,
            seq,
            cols: 70,
            rows: 20,
            cursor: Default::default(),
            rows_data: Vec::new(),
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
        }),
        retry_on_visible,
    };

    w.app.handle_daemon_event(failed(true));
    assert!(w.idle());
    w.app.activate_workspace(inactive.id);
    assert!(matches!(
        w.command(),
        UiCommand::RetryDeferredSnapshot { pane_id: retry } if retry == pane_id
    ));

    w.app.handle_daemon_event(failed(false));
    assert!(w.idle());
    w.app.activate_workspace(current.id);
    w.app.activate_workspace(inactive.id);
    assert!(matches!(
        w.command(),
        UiCommand::RetryDeferredSnapshot { pane_id: retry } if retry == pane_id
    ));
    w.app.handle_daemon_event(snapshot(10, false));
    assert_eq!(w.app.state.panes[&pane_id].last_seq, 10);

    w.app.handle_daemon_event(snapshot(9, true));
    assert_eq!(w.app.state.panes[&pane_id].last_seq, 10);
    assert!(matches!(
        w.command(),
        UiCommand::RetryDeferredSnapshot { pane_id: retry } if retry == pane_id
    ));
    w.app.handle_daemon_event(snapshot(9, false));
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(w.app.deferred_snapshot_needed.is_empty());
    w.app.handle_daemon_event(failed(true));
    assert!(w.app.deferred_snapshot_needed.is_empty());
    assert!(w.idle());
}

#[test]
fn removing_active_workspace_starts_only_the_newly_selected_dormant_workspace() {
    let mut w = Workbench::new();
    let active = workspace("Current");
    let mut dormant = workspace("Dormant");
    dormant.panes.clear();
    dormant.default_panes_pending = Some(true);
    let id = dormant.id;
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        active.clone(),
        dormant.clone(),
    ]));
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![
            active,
            dormant.clone(),
        ]));
    assert!(w.idle());

    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![dormant.clone()]));
    assert_eq!(w.app.state.active_workspace_id, Some(id));
    assert!(matches!(
        w.command(),
        UiCommand::EnsureWorkspacePanes { workspace_id, .. } if workspace_id == id
    ));
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![dormant]));
    assert!(w.idle());
}

#[test]
fn membership_reconciles_new_panes_without_stealing_focus_or_resetting_other_grids() {
    let mut w = Workbench::new();
    let mut active = workspace("Current");
    let other = workspace("Background");
    let original = active.panes[0].id;
    let cached = other.panes[2].id;
    let active_id = active.id;
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        active.clone(),
        other.clone(),
    ]));
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    w.app.state.toggle_search(original);
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        pane_id: cached,
        seq: 7,
        cols: 91,
        rows: 25,
        cursor: Default::default(),
        rows_data: vec![GridRow {
            images: Vec::new(),
            row_index: 0,
            abs_row: 0,
            cells: vec![Cell {
                text: "cached".into(),
                ..Default::default()
            }],
            wraps: false,
            wrap_column: None,
            links: Vec::new(),
        }],
        history_generation: 0,
        scrollback_len: 0,
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
    }));
    while w.commands.try_recv().is_ok() {}

    let mut added = active.panes[0].clone();
    added.id = PaneId::new();
    let added_id = added.id;
    active.panes.push(added);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![
            active.clone(),
            other.clone(),
        ]));
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    assert_eq!(w.app.state.search.as_ref().unwrap().pane_id, original);
    assert!(matches!(
        w.command(),
        UiCommand::RecoverSnapshot { pane_id } if pane_id == added_id
    ));
    assert!(w.idle());

    active.panes.retain(|pane| pane.id != original);
    let mut replacement = active.panes.last().unwrap().clone();
    replacement.id = PaneId::new();
    let replacement_id = replacement.id;
    active.panes.push(replacement);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![active, other]));
    assert_eq!(w.app.state.active_workspace_id, Some(active_id));
    assert_eq!(w.app.state.focused_pane_id(), Some(replacement_id));
    assert!(!w.app.state.panes.contains_key(&original));
    assert!(w.app.state.search.is_none());
    let background = &w.app.state.panes[&cached];
    assert_eq!((background.summary.cols, background.summary.rows), (91, 25));
    assert_eq!(background.viewport_rows[0].cells[0].text, "cached");
    assert!(matches!(
        w.command(),
        UiCommand::RecoverSnapshot { pane_id } if pane_id == replacement_id
    ));
    assert!(w.idle());
}

#[test]
fn membership_focuses_the_first_pane_in_a_previously_empty_workspace() {
    let mut w = Workbench::new();
    let mut empty = workspace("Waiting");
    let runner = empty.panes.pop().unwrap();
    let id = runner.id;
    empty.default_panes_pending = Some(false);
    empty.panes.clear();
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![empty.clone()]));
    assert_eq!(w.app.state.focused_pane_id(), None);
    assert!(w.idle());

    empty.panes.push(runner);
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![empty]));
    assert_eq!(w.app.state.focused_pane_id(), Some(id));
    assert!(matches!(
        w.command(),
        UiCommand::RecoverSnapshot { pane_id } if pane_id == id
    ));
    assert!(w.idle());
}

#[test]
fn live_resync_requests_background_recovery_for_the_affected_pane() {
    let mut w = Workbench::new();
    let active = workspace("Active");
    let inactive = workspace("Background");
    let pane_id = inactive.panes[0].id;
    let focused = active.panes[0].id;
    w.app.state.set_workspaces(vec![active, inactive]);

    w.app.handle_daemon_event(UiEvent::ServerEvent(
        daedalus_proto::ServerEvent::ResyncRequired { pane_id },
    ));
    assert_eq!(w.app.state.focused_pane_id(), Some(focused));
    assert!(
        matches!(w.command(), UiCommand::RecoverSnapshot { pane_id: recovery } if recovery == pane_id)
    );
    assert!(w.idle());
}

#[test]
fn live_recovery_keeps_retrying_successful_snapshots_overtaken_by_primary_deltas() {
    use daedalus_proto::{GridDelta, ServerEvent};

    let mut w = Workbench::new();
    let ws = workspace("Active recovery");
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::ResyncRequired {
            pane_id,
        }));
    assert!(matches!(
        w.command(),
        UiCommand::RecoverSnapshot { pane_id: target } if target == pane_id
    ));
    let snapshot = |seq| UiEvent::RecoveredSnapshot {
        pane_id,
        snapshot: Some(GridSnapshot {
            pane_id,
            seq,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: Vec::new(),
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
        }),
    };
    for seq in [5, 6, 8] {
        w.app
            .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                pane_id,
                seq,
                cols: 80,
                rows: 24,
                cursor: Default::default(),
                dirty_rows: Vec::new(),
                history_generation: 0,
                scrollback_len: None,
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
            })));
        w.app.handle_daemon_event(snapshot(seq - 1));
        assert_eq!(w.app.state.panes[&pane_id].last_seq, seq);
        assert!(w.idle(), "stale snapshots should wait for the backoff");
        let retry = w
            .app
            .snapshot_retry_deadline()
            .expect("stale reply must schedule recovery");
        w.app.retry_due_snapshots(retry);
        assert!(matches!(
            w.command(),
            UiCommand::RecoverSnapshot { pane_id: target } if target == pane_id
        ));
    }
    w.app.handle_daemon_event(snapshot(9));
    assert_eq!(w.app.state.panes[&pane_id].last_seq, 9);
    assert!(w.app.deferred_snapshot_needed.is_empty());
    assert!(w.idle());
}

#[test]
fn live_recovery_stops_after_a_repeated_transport_failure_or_workspace_switch() {
    use daedalus_proto::ServerEvent;

    let mut w = Workbench::new();
    let active = workspace("Recovery in foreground");
    let background = workspace("Another workspace");
    let pane_id = active.panes[0].id;
    let other = background.id;
    w.app.state.set_workspaces(vec![active, background]);
    let begin = |w: &mut Workbench| {
        w.app
            .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::ResyncRequired {
                pane_id,
            }));
        assert!(matches!(w.command(), UiCommand::RecoverSnapshot { pane_id: id } if id == pane_id));
    };
    let failure = || UiEvent::RecoveredSnapshot {
        pane_id,
        snapshot: None,
    };
    begin(&mut w);
    w.app.handle_daemon_event(failure());
    let retry = w
        .app
        .snapshot_retry_deadline()
        .expect("one transport retry is allowed");
    w.app.retry_due_snapshots(retry);
    assert!(matches!(w.command(), UiCommand::RecoverSnapshot { pane_id: id } if id == pane_id));
    w.app.handle_daemon_event(failure());
    assert!(w.app.snapshot_retry_deadline().is_none());
    assert!(w.app.deferred_snapshot_needed.contains(&pane_id));
    assert!(w.idle());

    begin(&mut w);
    w.app.handle_daemon_event(failure());
    let retired = w
        .app
        .snapshot_retry_deadline()
        .expect("retry scheduled before leaving");
    w.app.activate_workspace(other);
    w.app.retry_due_snapshots(retired);
    assert!(w.app.snapshot_retry_deadline().is_none());
    assert!(w.idle());
}
