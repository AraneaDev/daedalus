use super::*;

#[test]
fn workspace_status_distinguishes_agents_with_the_same_name_and_short_id() {
    let mut listing = workspace("Status Agent IDs");
    let first = &mut listing.panes[0];
    first.id = PaneId("12345678-1000-4000-8000-000000000001".parse().unwrap());
    first.session_name = Some("Review Agent".into());
    let mut second = first.clone();
    second.id = PaneId("12345678-2000-4000-8000-000000000001".parse().unwrap());
    listing.panes.push(second);
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::StatusAgentPane);
    let settings = &w.app.state.settings;
    let labels: Vec<_> = settings
        .control_order()
        .filter(|control| matches!(control, Control::ChooseStatusAgent(_)))
        .map(|control| settings.label(control))
        .collect();
    assert_eq!(
        labels,
        ["Review Agent · 123456781", "Review Agent · 123456782"]
    );
}

#[test]
fn workspace_status_blocks_duplicate_writes_without_locking_navigation() {
    let workspace = workspace("Status feedback");
    let id = workspace.id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "Ready");
    apply_control(&mut w, Control::PublishStatus);
    let (publish, _) = status_request(&mut w);

    assert_eq!(w.app.state.settings.focus, Control::StatusSource);
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Updating workspace status…", false))
    );
    assert!(w.app.state.settings.enabled(Control::StatusLabel));
    assert!(!w.app.state.settings.enabled(Control::ClearStatus));
    apply_control(&mut w, Control::PublishStatus);
    assert!(w.idle());
    apply_control(&mut w, Control::StatusBack);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Waiting for the previous status update…", false))
    );
    assert!(!w.app.state.settings.enabled(Control::PublishStatus));
    daemon_workbench_reply(&mut w, id, publish.clone(), Err("Old reply".into()));
    assert_eq!(w.app.state.settings.status_feedback(), None);
    assert!(w.app.state.settings.enabled(Control::PublishStatus));

    apply_control(&mut w, Control::ClearStatus);
    let (clear, _) = status_request(&mut w);
    daemon_workbench_reply(&mut w, id, publish, Ok(ResponsePayload::Ok));
    assert!(w.app.state.settings.status_update_pending());
    daemon_workbench_reply(&mut w, id, clear, Err("Daemon rejected the source".into()));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Daemon rejected the source", true))
    );
    assert!(w.app.state.toast.current.is_none());
}

#[test]
fn workspace_status_disconnect_releases_pending_write_with_an_inline_result() {
    let workspace = workspace("Status disconnect");
    let id = workspace.id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::ClearStatus);
    let (operation, _) = status_request(&mut w);
    apply_control(&mut w, Control::Cancel);
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    assert!(!w.app.state.settings.enabled(Control::ClearStatus));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(w.app.state.settings.status_feedback(), None);
    apply_control(&mut w, Control::ClearStatus);
    let (operation, _) = status_request(&mut w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.settings.status_update_pending());
    let (message, failed) = w.app.state.settings.status_feedback().unwrap();
    assert!(failed && message.contains("before retrying"));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert!(w.app.state.settings.status_feedback().unwrap().1);
}

#[test]
fn workspace_status_validates_fields_and_preserves_the_selected_agent() {
    use daedalus_proto::{AgentState, StatusLevel};

    let workspace = workspace("Status fixture");
    let id = workspace.id;
    let agent = workspace.panes[0].id;
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(
        matches!(w.command(), UiCommand::InspectDiagnostics { workspace_id, .. } if workspace_id == id)
    );
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(w.app.state.settings.focus, Control::StatusSource);

    w.app.state.settings.set_value(Control::StatusSource, " ");
    apply_control(&mut w, Control::ClearStatus);
    assert_eq!(
        w.app.state.settings.invalid_field,
        Some(Control::StatusSource)
    );
    assert!(w.idle());

    w.app
        .state
        .settings
        .set_value(Control::StatusSource, "  release.fixture  ");
    apply_control(&mut w, Control::PublishStatus);
    assert_eq!(
        w.app.state.settings.invalid_field,
        Some(Control::StatusLabel)
    );
    assert!(w.idle());

    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "  Verification  ");
    w.app
        .state
        .settings
        .set_value(Control::StatusDetail, "  Platform checks  ");
    for (level, label) in [
        (StatusLevel::Error, "Error"),
        (StatusLevel::Ok, "OK"),
        (StatusLevel::Info, "Info"),
        (StatusLevel::Warn, "Warning"),
    ] {
        apply_control(&mut w, Control::StatusLevelChoice);
        apply_control(&mut w, Control::ChooseStatusLevel(level));
        assert_eq!(
            w.app.state.settings.label(Control::StatusLevelChoice),
            format!("Level · {label}")
        );
        assert!(w.idle());
    }
    apply_control(&mut w, Control::PublishStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::PublishExternalStatus {
                workspace_id: Some(target), source, label, detail: Some(detail), level: StatusLevel::Warn, ..
            } if target == id && source == "release.fixture" && label == "Verification" && detail == "Platform checks"
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Status published.", false))
    );
    apply_control(&mut w, Control::ClearStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::ClearExternalStatus { workspace_id: Some(target), source, .. }
                if target == id && source == "release.fixture"
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    for state in [
        AgentState::Thinking,
        AgentState::WaitingForApproval,
        AgentState::Error,
        AgentState::Idle,
    ] {
        apply_control(&mut w, Control::AgentStateChoice);
        apply_control(&mut w, Control::ChooseAgentState(state));
        assert_eq!(w.app.state.settings.status.agent, Some((agent, state)));
        assert!(w.idle());
    }
    apply_control(&mut w, Control::SetAgentStatus);
    let (operation, request) = status_request(&mut w);
    assert!(matches!(
        request, ClientMessage::SetAgentState { workspace_id: Some(target), pane_id: Some(pane),
                state: AgentState::Idle, .. } if target == id && pane == agent
    ));
    daemon_workbench_reply(&mut w, id, operation, Ok(ResponsePayload::Ok));
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Agent state updated.", false))
    );
    apply_control(&mut w, Control::StatusBack);
    assert!(
        matches!(w.command(), UiCommand::InspectDiagnostics { workspace_id, .. } if workspace_id == id)
    );
    assert_eq!(w.app.state.settings.focus, Control::StatusPage);
    apply_control(&mut w, Control::StatusPage);
    assert_eq!(w.app.state.settings.focus, Control::StatusSource);
    assert_eq!(
        w.app.state.settings.value(Control::StatusLabel),
        Some("  Verification  ")
    );
}

#[test]
fn retired_status_draft_does_not_transfer_to_the_replacement_agent() {
    use daedalus_proto::AgentState;

    let mut workspace = workspace("Status retargeting");
    let original = workspace.panes[0].id;
    let mut new_agent = workspace.panes[0].clone();
    new_agent.id = PaneId::new();
    let replacement = new_agent.id;
    workspace.panes.insert(0, new_agent);
    let mut w = status_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    apply_control(&mut w, Control::AgentStateChoice);
    apply_control(&mut w, Control::ChooseAgentState(AgentState::Thinking));
    w.app
        .state
        .settings
        .set_value(Control::StatusLabel, "Keep this draft");
    let stale_submit = w.app.state.settings.activate(Control::SetAgentStatus);
    assert!(matches!(stale_submit, SettingsAction::Workbench { .. }));
    apply_control(&mut w, Control::AgentStateChoice);
    let stale_choice = Control::ChooseAgentState(AgentState::Thinking);
    w.app.state.settings.set_focus(stale_choice);

    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: original });
    assert_eq!(w.app.state.settings.focus, Control::AgentStateChoice);
    assert!(!w.app.state.settings.enabled(stale_choice));
    apply_control(&mut w, stale_choice);
    assert!(!w.app.state.settings.enabled(Control::SetAgentStatus));
    apply_control(&mut w, Control::SetAgentStatus);
    w.app.handle_settings_action(stale_submit);
    assert!(w.idle());
    assert_eq!(
        w.app.state.settings.value(Control::StatusLabel),
        Some("Keep this draft")
    );
    apply_control(&mut w, Control::AgentStateChoice);
    apply_control(&mut w, Control::ChooseAgentState(AgentState::Error));
    apply_control(&mut w, Control::SetAgentStatus);
    assert!(matches!(
        w.command(),
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), state: AgentState::Error, .. } if id == replacement)
    ));
}

#[test]
fn status_editor_selects_a_live_agent_without_switching_terminals() {
    let mut listing = workspace("Status agents");
    let focused = listing.panes[0].id;
    let mut other = listing.panes[0].clone();
    other.id = PaneId::new();
    other.session_name = Some("Review agent".into());
    other.agent_state = Some(daedalus_proto::AgentState::Thinking);
    let agent = other.id;
    listing.panes.insert(0, other);
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);

    let old = w.app.state.settings.activate(Control::SetAgentStatus);
    apply_control(&mut w, Control::StatusAgentPane);
    let picker = &w.app.state.settings;
    let choose = picker
        .control_order()
        .find(|control| {
            matches!(control, Control::ChooseStatusAgent(_))
                && picker.label(*control).contains("Review agent")
        })
        .unwrap();
    apply_control(&mut w, choose);
    assert_eq!(
        w.app
            .state
            .settings
            .picker_expanded(Control::StatusAgentPane),
        Some(false)
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::StatusAgentPane)
            .contains("Review agent")
    );
    assert_eq!(
        w.app.state.settings.status.agent,
        Some((agent, daedalus_proto::AgentState::Thinking))
    );
    w.app.handle_settings_action(old);
    assert!(w.idle());
    apply_control(&mut w, Control::SetAgentStatus);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), .. } if id == agent)));
    assert_eq!(w.app.state.pane_id_for_role(PaneRole::Agent), Some(focused));
}

#[test]
fn marked_presets_launch_only_after_the_matching_save_succeeds() {
    let ws = workspace("Batch presets");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let send_save = |w: &mut Workbench| {
        apply_control(w, Control::Launch);
        let UiCommand::SaveWorkspaceSettings {
            workspace_id,
            assignments,
            request_id,
            ..
        } = w.command()
        else {
            panic!("expected settings to save before launching");
        };
        assert_eq!(workspace_id, id);
        assert!(w.idle());
        (request_id, assignments)
    };
    for (preset, marked) in [
        (Control::AddAgent(DefaultAgent::Claude), true),
        (Control::AddAgent(DefaultAgent::Agy), true),
        (Control::AddAgent(DefaultAgent::Codex), false),
    ] {
        apply_control(&mut w, preset);
        if marked {
            if preset == Control::AddAgent(DefaultAgent::Claude) {
                assert_eq!(
                    w.app.state.settings.label(Control::Launch),
                    "Save & launch claude"
                );
            }
            let mark = w
                .app
                .state
                .settings
                .control_order()
                .find(|&control| w.app.state.settings.label(control) == "Launch after saving")
                .expect("expected the draft checkbox");
            apply_control(&mut w, mark);
        }
    }

    assert_eq!(
        w.app.state.settings.label(Control::Launch),
        "Save & launch 2 presets"
    );
    assert_eq!(
        w.app.state.settings.assignment_launch_summary().as_deref(),
        Some("claude · claude  |  agy · agy")
    );
    let (rejected, _) = send_save(&mut w);
    w.app
        .workspace_settings_saved(id, rejected, Err("Settings conflicted".into()));
    assert!(w.app.state.settings.open);
    assert!(w.idle());

    let (confirmed, entries) = send_save(&mut w);
    w.app.workspace_settings_saved(id, rejected, Ok(()));
    assert!(w.idle());
    w.app.workspace_settings_saved(id, confirmed, Ok(()));
    assert!(w.app.state.settings.open);
    let UiCommand::LaunchSettingsPresets(initial) = w.command() else {
        panic!("expected the marked presets to launch");
    };
    assert_eq!(initial.workspace_id, id);
    assert!(initial.retry.is_none());
    assert_eq!(
        initial
            .assignments
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["claude", "agy"],
    );
    let failed = initial.assignments[1].clone();
    assert!(w.idle());
    w.app.workspace_presets_launched(
        id,
        initial.request_id,
        Ok(vec![(failed.clone(), "Executable missing".into())]),
    );
    assert_eq!(w.app.state.settings.focus, Control::RetryPresetLaunch);
    apply_control(&mut w, Control::SelectAssignment(1));
    assert_eq!(
        w.app
            .state
            .settings
            .checkbox_checked(Control::LaunchAfterSaving),
        Some(false)
    );
    apply_control(&mut w, Control::RetryPresetLaunch);
    let UiCommand::LaunchSettingsPresets(retry) = w.command() else {
        panic!("expected a retry without another save");
    };
    assert_eq!(retry.workspace_id, id);
    assert_eq!(retry.assignments, [failed]);
    assert_eq!(retry.retry.unwrap().assignments, Some(entries));
    assert_ne!(retry.request_id, initial.request_id);
    w.app
        .workspace_presets_launched(id, initial.request_id, Ok(Vec::new()));
    assert!(w.app.state.settings.open);
    w.app.handle_daemon_event(UiEvent::SettingsPresetsLaunched {
        workspace_id: id,
        request_id: retry.request_id,
        result: Ok(Vec::new()),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.focus, Control::SelectAssignment(1));
    w.app.settings_key(&Key::Named(NamedKey::Escape));
    assert!(!w.app.state.settings.open);
    assert!(w.idle());
}
