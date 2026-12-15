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
