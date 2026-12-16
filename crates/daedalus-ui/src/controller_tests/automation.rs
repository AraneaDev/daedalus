use super::*;
use daedalus_proto::actions_v2::{ActionRequest, AutomationReport, AutomationState, HelperLink};
use daedalus_ui::{layout::picker::action_palette_choices_layout, state::SessionAction};
use uuid::Uuid;

fn labels(w: &Workbench) -> Vec<String> {
    w.app
        .state
        .action_palette
        .session_actions
        .as_ref()
        .unwrap()
        .iter()
        .map(SessionAction::label)
        .collect()
}

fn choose(w: &mut Workbench, label: &str) {
    let index = labels(w)
        .iter()
        .position(|name| name == label)
        .unwrap_or_else(|| panic!("missing {label} in {:?}", labels(w)));
    w.app.state.action_palette.selected_index = index;
    for (width, height) in [(320., 300.), (1200., 900.)] {
        let layout = action_palette_choices_layout(width, height, 1., &w.app.state);
        assert!(layout.choice_rect(index).is_some());
    }
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

fn start(w: &mut Workbench) -> (WorkspaceId, Uuid, u64) {
    let workspace_id = w.app.state.active_workspace_id.unwrap();
    let connection = Uuid::new_v4();
    w.app
        .handle_daemon_event(UiEvent::AutomationCapability(Some(connection)));
    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    assert_eq!(labels(w)[0], "Launch or stop sessions");
    choose(w, "Automation and helpers");
    let (request, session) = request(w);
    assert_eq!(request, ActionRequest::AutomationStatus { workspace_id });
    (workspace_id, connection, session)
}

fn request(w: &Workbench) -> (ActionRequest, u64) {
    let UiCommand::Automation {
        request,
        connection,
        session,
    } = w.command()
    else {
        panic!("expected typed automation command")
    };
    assert_eq!(Some(connection), w.app.state.daemon_features.automation);
    assert!(w.idle());
    (*request, session)
}

fn reply(
    w: &mut Workbench,
    workspace_id: WorkspaceId,
    connection: Uuid,
    session: u64,
    state: AutomationState,
) {
    w.app.handle_daemon_event(UiEvent::Automation {
        workspace_id,
        connection,
        session,
        result: Ok(state),
    });
}

#[test]
fn automation_status_gates_capability_and_rejects_stale_replies() {
    let mut w = Workbench::new();
    w.app
        .state
        .set_workspaces(vec![workspace("Active"), workspace("Other")]);
    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    assert!(!labels(&w).contains(&"Automation and helpers".to_string()));
    let (id, connection, session) = start(&mut w);
    let other = w.app.state.workspaces[1].id;
    for (ws, conn, visit) in [
        (id, connection, session - 1),
        (other, connection, session),
        (id, Uuid::new_v4(), session),
    ] {
        reply(&mut w, ws, conn, visit, Default::default());
        assert_eq!(labels(&w), ["Updating automation…"]);
    }
    w.app.state.select_workspace(other);
    w.app.state.select_workspace(id);
    reply(&mut w, id, connection, session, Default::default());
    assert!(!w.app.state.action_palette.open);
    let (id, connection, session) = start(&mut w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    reply(&mut w, id, connection, session, Default::default());
    assert!(!w.app.state.action_palette.open);
    assert!(w.app.state.daemon_features.automation.is_none());
}

#[test]
fn automation_rule_reviews_exact_terminals_and_toggles_with_latest_report() {
    let mut w = Workbench::new();
    let mut ws = workspace("Active");
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    let exited = PaneId::new();
    ws.panes.push(PaneSummary {
        id: exited,
        status: PaneStatus::Exited { code: None },
        ..ws.panes[0].clone()
    });
    w.app.state.set_workspaces(vec![ws]);
    let (workspace_id, connection, session) = start(&mut w);
    reply(
        &mut w,
        workspace_id,
        connection,
        session,
        Default::default(),
    );
    choose(&mut w, "Create rule…");
    choose(&mut w, "Runner failed → Forward trace");
    assert_eq!(labels(&w).len(), 3);
    choose(&mut w, &format!("#{} · Runner", runner.short()));
    assert_eq!(labels(&w).len(), 3);
    choose(&mut w, &format!("#{} · Agent", agent.short()));
    assert!(w.idle());
    choose(&mut w, "Enable this rule");
    let (
        ActionRequest::AutomationRule {
            workspace_id: id,
            mut rule,
        },
        session,
    ) = request(&w)
    else {
        panic!()
    };
    assert_eq!(workspace_id, id);
    assert_eq!(rule.trigger, "runner_failed");
    assert_eq!(rule.action, "forward_failure");
    assert!(rule.enabled);
    assert_eq!((rule.source, rule.target), (runner, Some(agent)));
    let report = |at_ms, message: &str| AutomationReport {
        rule: rule.id,
        at_ms,
        message: message.into(),
    };
    reply(
        &mut w,
        workspace_id,
        connection,
        session,
        AutomationState {
            rules: vec![rule.clone()],
            reports: vec![report(5, "Delivered"), report(1, "Old")],
            ..Default::default()
        },
    );
    assert!(labels(&w).iter().any(|label| label.contains("Delivered")));
    assert!(!labels(&w).iter().any(|label| label.contains("Old")));
    choose(&mut w, "Disable rule");
    rule.enabled = false;
    let (action, session) = request(&w);
    assert_eq!(
        action,
        ActionRequest::AutomationRule {
            workspace_id,
            rule: rule.clone()
        }
    );
    reply(
        &mut w,
        workspace_id,
        connection,
        session,
        AutomationState {
            rules: vec![rule.clone()],
            ..Default::default()
        },
    );
    choose(&mut w, "Enable rule");
    rule.enabled = true;
    assert_eq!(
        request(&w).0,
        ActionRequest::AutomationRule { workspace_id, rule }
    );
}

#[test]
fn automation_rule_record_choices_have_no_destination() {
    for (event, trigger) in [
        ("Runner failed", "runner_failed"),
        ("Needs attention", "blocked"),
        ("Completed", "done"),
    ] {
        let mut w = Workbench::new();
        let ws = workspace("Active");
        let runner = ws.panes[2].id;
        w.app.state.set_workspaces(vec![ws]);
        let (id, connection, session) = start(&mut w);
        reply(&mut w, id, connection, session, Default::default());
        choose(&mut w, "Create rule…");
        choose(&mut w, &format!("{event} → Record"));
        choose(&mut w, &format!("#{} · Runner", runner.short()));
        choose(&mut w, "Enable this rule");
        assert!(
            matches!(request(&w).0,ActionRequest::AutomationRule{workspace_id,rule} if workspace_id==id && rule.source==runner && rule.trigger==trigger && rule.action=="record" && rule.target.is_none())
        );
    }
}

#[test]
fn automation_lifetime_confirms_one_approved_helper_and_preserves_nested_status() {
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Active")]);
    let (workspace_id, connection, session) = start(&mut w);
    let parent = PaneId::new();
    let helper = PaneId::new();
    let nested = PaneId::new();
    let link = HelperLink {
        parent,
        helper,
        parent_name: "Lead".into(),
        name: "Review".into(),
        stop_with_parent: false,
        status: "attention".into(),
    };
    let child = HelperLink {
        parent: helper,
        helper: nested,
        parent_name: "Review".into(),
        name: "Check".into(),
        status: "exited".into(),
        ..link.clone()
    };
    reply(
        &mut w,
        workspace_id,
        connection,
        session,
        AutomationState {
            helpers: vec![child, link.clone()],
            ..Default::default()
        },
    );
    let text = labels(&w).join(" ");
    assert!(
        text.find("Lead → Review · attention").unwrap()
            < text.find("Review → Check · exited").unwrap()
    );
    assert!(!text.contains(&format!("Stop #{}", nested.short())));
    choose(&mut w, &format!("Stop #{} with parent…", helper.short()));
    assert_eq!(labels(&w)[0], "Cancel");
    assert!(w.idle());
    choose(&mut w, &format!("Stop #{} with parent", helper.short()));
    let (action, session) = request(&w);
    assert_eq!(
        action,
        ActionRequest::AutomationLifetime {
            workspace_id,
            helper,
            stop_with_parent: true
        }
    );
    reply(
        &mut w,
        workspace_id,
        connection,
        session,
        AutomationState {
            helpers: vec![HelperLink {
                stop_with_parent: true,
                ..link
            }],
            ..Default::default()
        },
    );
    choose(&mut w, &format!("Keep #{} running", helper.short()));
    assert_eq!(
        request(&w).0,
        ActionRequest::AutomationLifetime {
            workspace_id,
            helper,
            stop_with_parent: false
        }
    );
}

#[test]
fn saved_rule_preview_requires_explicit_submission() {
    let mut w = Workbench::new();
    let mut ws = workspace("Active");
    ws.panes[0].launch_preset = Some("codex".into());
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app.state.set_workspaces(vec![ws]);
    let (id, connection, session) = start(&mut w);
    reply(
        &mut w,
        id,
        connection,
        session,
        AutomationState {
            saving_available: true,
            ..Default::default()
        },
    );
    choose(&mut w, "Create saved rule…");
    choose(&mut w, "Runner failed → Submit trace");
    choose(&mut w, &format!("#{} · Runner", runner.short()));
    choose(&mut w, &format!("#{} · Agent", agent.short()));
    assert!(labels(&w).join(" ").contains("Submits automatically"));
    assert!(w.idle());
    choose(&mut w, "Enable this rule");
    let ActionRequest::AutomationRule { rule, .. } = request(&w).0 else {
        panic!()
    };
    assert_eq!(rule.action, "submit_failure");
    let saved = rule.saved.unwrap();
    assert_eq!(saved.provider.as_deref(), Some("codex"));
    assert_eq!(saved.condition, "idle_empty");
}
