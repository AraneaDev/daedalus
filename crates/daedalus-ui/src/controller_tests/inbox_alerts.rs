use super::*;
use daedalus_proto::{AgentState, ProgramState, ProgramStatus};

fn report(workspaces: &mut [WorkspaceInfo], state: ProgramState, revision: u64) {
    workspaces[1].panes[2].program_status = Some(ProgramStatus { state, revision });
}

fn setup() -> (Workbench, Vec<WorkspaceInfo>) {
    let mut w = Workbench::new();
    let mut list = vec![workspace("North"), workspace("South")];
    for ws in &mut list {
        ws.panes[2].session_name = Some("Build".into());
    }
    w.app.state.set_workspaces(list.clone());
    (w, list)
}

fn refresh(w: &mut Workbench, list: &[WorkspaceInfo]) {
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(list.to_vec()));
}

fn paint(w: &mut Workbench) -> ViewportMetrics {
    let viewport = ViewportMetrics {
        size: (900, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let rect = w.app.layout_for(viewport).banner.unwrap();
    w.app.pointer.painted_alert = Some((rect, w.app.state.toast.inbox_target.clone().unwrap()));
    w.app.pointer.position = (rect.x + 5., rect.y + 5.);
    viewport
}

#[test]
fn inbox_alert_click_opens_exact_runner_only_once_without_notification_permission() {
    // No OS window or notification service is available.
    let (mut w, mut list) = setup();
    let before = w.app.state.focused_pane_id();
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    let toast = w.app.state.toast.current.clone().unwrap();
    assert!(
        toast.0.contains("Blocked · Open South · Build"),
        "{}",
        toast.0
    );
    refresh(&mut w, &list);
    assert_eq!(w.app.state.toast.current.as_ref(), Some(&toast));
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert!(w.idle());
    let viewport = paint(&mut w);
    w.app.click_at(viewport);
    assert_eq!(w.app.state.active_workspace_id, Some(list[1].id));
    assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[2].id));
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
}

#[test]
fn inbox_alert_rejects_replaced_and_reconnected_targets() {
    let (mut w, mut list) = setup();
    let before = w.app.state.focused_pane_id();
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    let viewport = paint(&mut w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.app.state.toast.inbox_target.is_none());
    w.app.click_at(viewport);
    assert_eq!(w.app.state.focused_pane_id(), before);
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    let viewport = paint(&mut w);
    list[1].panes[2].id = PaneId::new();
    refresh(&mut w, &list);
    w.app.click_at(viewport);
    assert_eq!(w.app.state.focused_pane_id(), before);
}

#[test]
fn inbox_alert_muting_and_done_receipts_are_per_transition() {
    let (mut w, mut list) = setup();
    w.app.ui_config = UiConfig::parse("notify_blocked = false").unwrap();
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
    w.app.ui_config.notify_blocked = true;
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_some());
    w.app.handle_ui_action(UiAction::OpenInbox);
    assert_eq!(w.app.state.inbox.commands("Done").len(), 1);
    w.app.handle_ui_action(UiAction::ReadInbox);
    assert!(w.app.state.inbox.commands("Done").is_empty());
    assert!(w.app.state.toast.inbox_target.is_none());
    w.app.state.action_palette.close();
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.state.rebuild_inbox();
    assert!(w.app.state.inbox.commands("Done").is_empty());
    assert!(w.app.state.toast.inbox_target.is_none());
    report(&mut list, ProgramState::Idle, 3);
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
    report(&mut list, ProgramState::Done, 4);
    list[1].panes[2].status = PaneStatus::Exited { code: Some(0) };
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_some());
    w.app.state.rebuild_inbox();
    assert_eq!(w.app.state.inbox.commands("Done").len(), 1);
    let viewport = paint(&mut w);
    w.app.click_at(viewport);
    w.app.state.rebuild_inbox();
    assert!(w.app.state.inbox.commands("Done").is_empty());
}

#[test]
fn inbox_alert_legacy_waiting_defers_to_explicit_reports() {
    let (mut w, mut list) = setup();
    w.app.ui_config = UiConfig::parse("notify_done = false").unwrap();
    let agent = &mut list[1].panes[0];
    agent.agent_state = Some(AgentState::WaitingForApproval);
    agent.program_status = Some(ProgramStatus {
        state: ProgramState::Done,
        revision: 1,
    });
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
    list[1].panes[0].program_status = None;
    refresh(&mut w, &list);
    let toast = w.app.state.toast.current.clone().unwrap();
    assert!(toast.0.starts_with("Waiting for approval"));
    w.app.expire_toast_if_due(toast.2 + TOAST_TTL);
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
    list[1].panes[0].program_status = Some(ProgramStatus {
        state: ProgramState::Blocked,
        revision: 2,
    });
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
}

#[test]
fn inbox_alert_confirmed_wait_keeps_visible_and_queued_targets_clickable() {
    let (mut w, mut list) = setup();
    for ws in &mut list {
        ws.panes[0].agent_state = Some(AgentState::WaitingForApproval);
    }
    refresh(&mut w, &list);
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .starts_with("Waiting for approval")
    );
    for ws in &mut list {
        ws.panes[0].program_status = Some(ProgramStatus {
            state: ProgramState::Blocked,
            revision: 1,
        });
    }
    refresh(&mut w, &list);
    for ws in &list {
        assert!(
            w.app
                .state
                .toast
                .current
                .as_ref()
                .unwrap()
                .0
                .starts_with("Blocked")
        );
        let viewport = paint(&mut w);
        w.app.click_at(viewport);
        assert_eq!(w.app.state.focused_pane_id(), Some(ws.panes[0].id));
        w.app.expire_toast_if_due(Instant::now());
    }
    refresh(&mut w, &list);
    assert!(w.app.state.toast.inbox_target.is_none());
}

#[test]
fn inbox_alert_override_expiry_does_not_repeat_the_same_report() {
    let (mut w, mut list) = setup();
    for (revision, state) in [(1, ProgramState::Blocked), (2, ProgramState::Done)] {
        list[1].panes[0].program_status = Some(ProgramStatus { state, revision });
        list[1].panes[0].agent_state = Some(AgentState::WaitingForApproval);
        refresh(&mut w, &list);
        let rail = daedalus_ui::presentation::workspace_rail_status(
            &w.app.state,
            &w.app.state.workspaces[1],
        );
        assert_eq!(rail.label, if revision == 1 { "Blocked" } else { "Done" });
        assert!(w.app.state.toast.inbox_target.is_some());
        let report = list[1].panes[0].program_status.take();
        list[1].panes[0].agent_state = Some(AgentState::Idle);
        refresh(&mut w, &list);
        list[1].panes[0].program_status = report;
        refresh(&mut w, &list);
        assert!(w.app.state.toast.inbox_target.is_none());
    }
}

#[test]
fn inbox_exited_reports_open_without_offering_an_invalid_pin() {
    let (mut w, mut list) = setup();
    list[1].panes[2].status = PaneStatus::Exited { code: Some(0) };
    report(&mut list, ProgramState::Done, 1);
    refresh(&mut w, &list);
    w.app.handle_daemon_event(UiEvent::PinCapability(true));
    w.app.handle_ui_action(UiAction::OpenInbox);
    assert!(!w.app.state.inbox_hint().contains("pin"));
    w.app.handle_ui_action(UiAction::PinInbox);
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[2].id));
}

fn capture_alerts(
    w: &mut Workbench,
) -> std::sync::mpsc::Receiver<Option<crate::notifications::AlertKey>> {
    let (tx, rx) = channel();
    w.app.notify = Box::new(move |alert, _| tx.send(alert).is_ok());
    w.app.ui_config = UiConfig::parse("desktop_notifications = true").unwrap();
    rx
}

#[test]
fn phase_05_alert_replay() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    refresh(&mut w, &list);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
    w.app.handle_daemon_event(UiEvent::Connected);
    let deliveries = alerts.try_iter().collect::<Vec<_>>();
    assert_eq!(deliveries.len(), 1);
    assert!(!w.app.activate_alert(deliveries[0].clone().unwrap()));
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    let done = alerts.try_recv().unwrap().unwrap();
    assert!(w.app.activate_alert(done.clone()));
    assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[2].id));
    assert!(!w.app.activate_alert(done));
    assert!(w.idle());
}

#[test]
fn phase_05_alert_stale_target() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    let before = w.app.state.focused_pane_id();
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    let first = alerts.try_recv().expect("blocked notification").unwrap();
    let mut other = first.clone();
    other.machine = uuid::Uuid::new_v4();
    assert!(!w.app.activate_alert(other));
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    assert!(!w.app.activate_alert(first));
    let second = alerts.try_recv().unwrap().unwrap();
    list[1].panes[2].id = PaneId::new();
    refresh(&mut w, &list);
    // The membership update requests a recovery snapshot for the new pane.
    assert!(matches!(
        w.command(),
        UiCommand::RecoverSnapshot { pane_id } if pane_id == list[1].panes[2].id
    ));
    assert!(!w.app.activate_alert(second));
    let replacement = alerts.try_recv().unwrap().unwrap();
    list.pop();
    refresh(&mut w, &list);
    assert!(!w.app.activate_alert(replacement));
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert!(w.idle());
}

#[test]
fn phase_05_alert_permissions_and_preferences() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    w.app.ui_config = UiConfig::default();
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    assert!(alerts.try_recv().is_err());
    w.app.ui_config = UiConfig::parse("desktop_notifications = true\nnotify_done = false").unwrap();
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    assert!(alerts.try_recv().is_err());
    let (tx, rejected) = channel();
    w.app.notify = Box::new(move |alert, message| {
        assert_eq!(message, "Blocked");
        tx.send(alert).unwrap();
        false
    });
    report(&mut list, ProgramState::Blocked, 3);
    refresh(&mut w, &list);
    assert_eq!(
        w.app.state.toast.inbox_target.as_ref().unwrap().pane,
        list[1].panes[2].id
    );
    assert!(rejected.try_recv().unwrap().is_some());
    assert_eq!(
        w.app.state.agent_rail()[0].rows[0].target.pane,
        list[1].panes[2].id
    );
    assert!(w.idle());
}

#[test]
fn phase_05_alert_repeated_inferred_wait_has_new_identity() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    list[1].panes[0].agent_state = Some(AgentState::WaitingForApproval);
    refresh(&mut w, &list);
    let first = alerts.try_recv().unwrap().unwrap();
    list[1].panes[0].agent_state = Some(AgentState::Thinking);
    refresh(&mut w, &list);
    list[1].panes[0].agent_state = Some(AgentState::WaitingForApproval);
    refresh(&mut w, &list);
    let second = alerts.try_recv().unwrap().unwrap();
    assert!(!w.app.activate_alert(first));
    assert!(w.app.activate_alert(second));
    assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[0].id));
}

#[test]
fn phase_05_alert_test_command_has_no_target() {
    let (mut w, _) = setup();
    let alerts = capture_alerts(&mut w);
    w.app.ui_config = UiConfig::default();
    let before = w.app.state.focused_pane_id();
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app.handle_ui_action(UiAction::CommandPaletteSetQuery(
        "test desktop notification".into(),
    ));
    assert_eq!(w.app.state.action_palette.commands.len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(alerts.try_recv().unwrap(), None);
    assert_eq!(w.app.state.focused_pane_id(), before);
    assert!(w.idle());
}

fn second_machine(w: &mut Workbench) -> uuid::Uuid {
    std::fs::write(&w.app.machines.profile, "desktop_notifications = true").unwrap();
    w.app
        .edit_machine(daedalus_proto::hosts::HostEdit::Add {
            name: "Build".into(),
            endpoint: "ssh://build".into(),
            token_env: None,
        })
        .unwrap();
    w.app.machine_rows()[1].id
}

#[test]
fn phase_05_alert_machine_round_trip_preserves_only_receipts() {
    for status in [ProgramState::Blocked, ProgramState::Done] {
        let (mut w, mut list) = setup();
        let remote = second_machine(&mut w);
        let alerts = capture_alerts(&mut w);
        report(&mut list, status, 1);
        refresh(&mut w, &list);
        let old = alerts.try_recv().unwrap().unwrap();
        for machine in [remote, uuid::Uuid::nil()] {
            w.app.choose_machine(machine, None, None, None);
            w.app
                .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
            w.app.handle_daemon_event(UiEvent::Connected);
            assert!(!w.app.activate_alert(old.clone()));
            // The same pane IDs on a different machine describe an independent event.
            assert_eq!(w.app.state.toast.inbox_target.is_some(), machine == remote);
        }
        let other = alerts.try_recv().unwrap().unwrap();
        assert_eq!(other.machine, remote);
        assert!(!w.app.activate_alert(other));
        assert!(alerts.try_recv().is_err());
        report(&mut list, status, 2);
        refresh(&mut w, &list);
        assert!(w.app.activate_alert(alerts.try_recv().unwrap().unwrap()));
    }
}

#[test]
fn phase_05_alert_machine_switch_keeps_delivery_budget() {
    let (mut w, _) = setup();
    let remote = second_machine(&mut w);
    // Hold four fake helper permits across the switch. No OS helper runs.
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    let (tx, rx) = channel();
    w.app.notify = Box::new(move |_, _| {
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            return false;
        };
        tx.send(slot).is_ok()
    });
    for _ in 0..4 {
        assert!((w.app.notify)(None, "Test notification"));
    }
    w.app.choose_machine(remote, None, None, None);
    assert!(!(w.app.notify)(None, "Test notification"));
    drop(rx.try_recv().unwrap());
    assert!((w.app.notify)(None, "Test notification"));
}

#[test]
fn phase_13_hosts_late_snapshot() {
    let (mut w, mut list) = setup();
    let remote = second_machine(&mut w);
    let alerts = capture_alerts(&mut w);
    w.app.choose_machine(remote, None, None, None);
    report(&mut list, ProgramState::Done, 1);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
    w.app.handle_daemon_event(UiEvent::Connected);
    let stale = alerts.try_recv().unwrap().unwrap();
    let generation = w.app.machines.generation;
    let path = w.app.machines.profile.with_extension("hosts.json");
    let book = std::fs::read_to_string(&path).unwrap();
    std::fs::write(path, book.replace("ssh://build", "ssh://other")).unwrap();
    w.app.choose_machine(uuid::Uuid::nil(), None, None, None);
    w.app.choose_machine(remote, None, None, None);
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app
        .route_machine_event(generation, UiEvent::WorkspacesLoaded(vec![]));
    assert!(!w.app.activate_alert(stale));
    assert!(
        w.app.activate_alert(
            alerts
                .try_recv()
                .expect("replacement host needs independent receipts")
                .unwrap()
        )
    );
}

#[test]
fn phase_13_monitored_transition_notifies_once_after_switch() {
    for status in [ProgramState::Blocked, ProgramState::Done] {
        let (mut w, mut list) = setup();
        let remote = second_machine(&mut w);
        let alerts = capture_alerts(&mut w);
        let ticket = w.app.fixture_monitor(remote);
        report(&mut list, ProgramState::Working, 1);
        let mut snapshot = daedalus_ui::machines::HostSnapshot {
            id: remote,
            connection: uuid::Uuid::new_v4(),
            sequence: 1,
            version: None,
            name: String::new(),
            tasks: Default::default(),
            result: Ok(list.clone()),
        };
        w.app.machine_update(ticket, snapshot.clone());
        report(&mut list, status, 2);
        snapshot.sequence = 2;
        snapshot.result = Ok(list.clone());
        w.app.machine_update(ticket, snapshot);
        assert!(w.app.activate_alert(alerts.try_recv().unwrap().unwrap()));
        let palette = &w.app.state.action_palette;
        let daedalus_ui::state::GlobalCommand::InboxRow(key) =
            palette.commands[palette.selected_index]
        else {
            panic!()
        };
        w.app.open_inbox_row(key);
        w.app
            .handle_daemon_event(UiEvent::WorkspacesLoaded(list.clone()));
        w.app.handle_daemon_event(UiEvent::Connected);
        assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[2].id));
        assert!(alerts.try_recv().is_err());
        w.app.open_inbox();
        assert!(w.app.state.inbox.commands("Done").is_empty());
    }
}

#[test]
fn delayed_alert_is_cancelled_by_opening_the_moved_banner() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    w.app.ui_config.alerts.delay_seconds = 5;
    w.app.ui_config.alerts.top = true;
    report(&mut list, ProgramState::Done, 1);
    refresh(&mut w, &list);
    assert!(alerts.try_recv().is_err());
    let viewport = paint(&mut w);
    assert!(w.app.layout_for(viewport).banner.unwrap().y < 320.);
    w.app.click_at(viewport);
    assert_eq!(w.app.state.focused_pane_id(), Some(list[1].panes[2].id));
    assert_eq!(
        w.app.poll_alerts(Instant::now() + Duration::from_secs(10)),
        None
    );
    assert!(alerts.try_recv().is_err());
}

#[test]
fn delayed_duplicate_alert_is_delivered_once_only_if_still_current() {
    let (mut w, mut list) = setup();
    let alerts = capture_alerts(&mut w);
    w.app.ui_config.alerts.delay_seconds = 5;
    report(&mut list, ProgramState::Blocked, 1);
    refresh(&mut w, &list);
    report(&mut list, ProgramState::Done, 2);
    refresh(&mut w, &list);
    refresh(&mut w, &list);
    assert!(alerts.try_recv().is_err());
    let deadline = w.app.poll_alerts(Instant::now()).unwrap();
    assert_eq!(w.app.poll_alerts(deadline), None);
    refresh(&mut w, &list);
    assert_eq!(w.app.poll_alerts(deadline + Duration::from_secs(10)), None);
    assert!(w.app.activate_alert(alerts.try_recv().unwrap().unwrap()));
    assert!(alerts.try_recv().is_err());
}
