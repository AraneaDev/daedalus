use super::*;

#[test]
fn diagnostics_error_stays_in_the_originating_settings_visit() {
    for reopen in [false, true] {
        let ws = workspace("Diagnostics");
        let workspace_id = ws.id;
        let mut w = modern_client(ws);
        w.commands.try_iter().for_each(drop);
        apply_control(&mut w, Control::DiagnosticsPage);
        let UiCommand::InspectDiagnostics { ticket, .. } = w.command() else {
            panic!("expected diagnostics request");
        };
        if reopen {
            w.app.handle_settings_action(SettingsAction::Cancel);
            w.app.open_workspace_settings();
        } else {
            apply_control(&mut w, Control::AssignmentsPage);
        }
        assert!(w.app.state.settings.open);
        w.app.handle_daemon_event(UiEvent::Diagnostics {
            workspace_id,
            ticket,
            result: Box::new(Err("Late diagnostic error".into())),
        });
        assert!(w.app.state.settings.error.is_none());
    }
}

#[test]
fn settings_scope_and_diagnostics_reject_stale_reports_and_scroll_to_attributed_activity() {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::actions_v2::{
        ActionEvent, BoardSummary, EventCursor, EventPage, SessionInspection, WorkspaceInspection,
    };
    use daedalus_ui::bridge::DiagnosticReport;
    use std::time::Instant;
    use uuid::Uuid;

    let workspace = workspace("Diagnostics fixture");
    let id = workspace.id;
    let mut w = modern_client(workspace.clone());
    w.commands.try_iter().for_each(drop);
    w.app
        .handle_daemon_event(UiEvent::ActionFeedCapability(true, None));

    use daedalus_ui::theme::{ThemeName, ThemePreference};
    let controls: Vec<_> = w.app.state.settings.control_order().collect();
    for (heading, label) in [
        (Control::WorkspaceScopeHeading, "This workspace"),
        (Control::ClientScopeHeading, "This client"),
    ] {
        assert!(controls.contains(&heading));
        assert_eq!(w.app.state.settings.label(heading), label);
    }
    apply_control(&mut w, Control::PreferencesPage);
    apply_control(&mut w, Control::PreferenceTheme);
    apply_control(
        &mut w,
        Control::ChoosePreferenceTheme(ThemePreference::Preset(ThemeName::DaedalusLight)),
    );
    assert_eq!(w.app.ui_config.theme, ThemeName::DaedalusLight);
    assert!(w.commands.try_recv().is_err());

    let baseline = workbench_snapshot(4);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(baseline)),
    );
    apply_control(&mut w, Control::WorkspacePage);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::WorkspaceSplit);
    apply_control(&mut w, Control::Save);
    let UiCommand::Workbench {
        operation,
        workspace_id,
        request,
    } = w.command()
    else {
        panic!("expected shared settings write");
    };
    let ClientMessage::UpdateWorkbench {
        revision, document, ..
    } = *request
    else {
        panic!("expected typed workbench revision");
    };
    assert_eq!((workspace_id, revision), (id, 4));
    assert!(document.layout.split_view);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 5,
            document,
            repo_baseline: None,
        })),
    );

    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    let UiCommand::InspectDiagnostics {
        workspace_id,
        ticket,
    } = w.command()
    else {
        panic!("expected workspace and session inspection");
    };
    assert_eq!(workspace_id, id);
    assert!(
        w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );
    let lines_before = w.app.state.settings.diagnostics.lines.clone();
    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket: Uuid::new_v4(),
        result: Box::new(Err("stale diagnostic failure".into())),
    });
    assert_eq!(w.app.state.settings.diagnostics.lines, lines_before);
    assert!(w.app.state.settings.error.is_none());

    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Could not load diagnostics.".into())),
    });
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("Could not load diagnostics.")
    );
    assert!(
        !w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );

    apply_control(&mut w, Control::DiagnosticRefresh);
    let UiCommand::InspectDiagnostics {
        workspace_id,
        ticket,
    } = w.command()
    else {
        panic!("expected a new diagnostics request");
    };
    assert_eq!(workspace_id, id);
    assert!(w.app.state.settings.error.is_none());
    assert!(
        w.app
            .state
            .settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Waiting for daemon diagnostics…")
    );

    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(DiagnosticReport {
            daemon: "fixture daemon".into(),
            terminal: "fixture PTY".into(),
            isolation: "fixture isolation".into(),
            workspace: Some(Box::new(WorkspaceInspection {
                workspace,
                workbench_revision: 12,
                board: BoardSummary {
                    participants: 2,
                    proposals: 1,
                    tasks: 3,
                    orchestrator: Some("lead".into()),
                    approval_mode: daedalus_proto::agent_bus::ApprovalMode::RequireApproval,
                },
            })),
            session: Some(SessionInspection {
                session_id: Uuid::new_v4(),
                origin: ActionOrigin::HumanAuthenticated,
                persistence_health: None,
            }),
        })),
    });
    let settings = &w.app.state.settings;
    assert!(settings.error.is_none());
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "Workbench revision · 12")
    );
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line.ends_with("Human (authenticated)"))
    );
    assert!(
        settings
            .diagnostics
            .lines
            .iter()
            .any(|line| line == "No workbench activity has been recorded.")
    );
    let headings = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .control_order()
            .filter(|control| matches!(control, Control::DiagnosticHeading(_)))
            .map(|control| settings.label(control))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        headings(settings),
        ["Daemon session", "Recent workspace activity", "Workspace"]
    );
    let copied = settings.diagnostic_report_text();
    assert!(copied.starts_with("Daemon session\n"));
    assert!(copied.contains("\n\nWorkspace\n"));
    assert!(copied.contains("Last successful refresh · "));
    assert!(!copied.contains("Last successful refresh · Unavailable"));
    assert!(copied.contains("\n\nRecent workspace activity\n"));

    let UiCommand::ReadActionEvents { token, after: None } =
        w.app.action_feed.request(Instant::now()).unwrap()
    else {
        panic!("expected initial activity cursor");
    };
    let cursor = EventCursor {
        epoch: Uuid::new_v4(),
        sequence: 1,
    };
    w.app.handle_daemon_event(UiEvent::ActionFeedPage {
        token,
        result: Ok(EventPage {
            cursor,
            gap: false,
            events: vec![ActionEvent {
                cursor,
                workspace_id: Some(id),
                action: "status.publish".into(),
                origin: ActionOrigin::AutomationAuthenticated,
            }],
        }),
    });
    let settings = &mut w.app.state.settings;
    let activity = settings
        .control_order()
        .find(|&control| {
            matches!(control, Control::DiagnosticLine(_))
                && settings.label(control) == "status.publish · Automation (authenticated)"
        })
        .expect("attributed activity is in the continuous report");
    let (width, height, dpi) = (900., 420., 1.);
    let modal = settings.modal_rect(width, height, dpi);
    let initial = settings.layout(modal, dpi);
    assert!(initial.scrollbar.is_some());
    assert!(
        !initial
            .controls
            .iter()
            .any(|&(control, _)| control == activity)
    );

    assert!(settings.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
    let end = settings.layout(modal, dpi);
    let mut reached_activity = end.controls.iter().any(|&(control, _)| control == activity);
    for _ in 0..settings.control_order().count() {
        if reached_activity {
            break;
        }
        settings.scroll_at(1, width, height, dpi);
        reached_activity = settings
            .layout(modal, dpi)
            .controls
            .iter()
            .any(|&(control, _)| control == activity);
    }
    assert!(reached_activity);
    assert!(
        end.controls
            .iter()
            .any(|&(control, _)| control == Control::Cancel)
    );

    settings.scroll_at(1, width, height, dpi);
    assert!(settings.layout(modal, dpi).scrollbar.unwrap().1.y < end.scrollbar.unwrap().1.y);
    assert!(settings.scroll_output_key(&Key::Named(NamedKey::Home), width, height, dpi));
    let top = settings.layout(modal, dpi);
    assert_eq!(top.scrollbar, initial.scrollbar);
    assert!(
        top.controls
            .iter()
            .any(|&(control, _)| control == Control::DiagnosticRefresh)
    );

    apply_control(&mut w, Control::DiagnosticRefresh);
    let UiCommand::InspectDiagnostics { ticket, .. } = w.command() else {
        panic!("expected an explicit diagnostics retry");
    };
    w.app.handle_daemon_event(UiEvent::Diagnostics {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Inspection unavailable".into())),
    });
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("Inspection unavailable")
    );
}

#[test]
fn selected_workspace_reads_repository_status_and_cached_widget_results() {
    let ws = workspace("Shared indicators");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut snapshot = workbench_snapshot(3);
    snapshot.document.widgets.push(timed_widget("Health check"));
    w.app.handle_ui_action(UiAction::WorkspaceSettings);
    assert!(w.commands.try_iter().any(|command| matches!(
        command,
        UiCommand::Workbench {
            workspace_id,
            request,
            ..
        } if workspace_id == id && *request == ClientMessage::GetWorkbench { workspace_id: id }
    )));
    w.app.poll_workbench();
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    w.commands.try_iter().for_each(drop);
    w.app.workbench_sync.widget_refresh_at = None;
    w.app.poll_workbench();

    let requests: Vec<_> = w
        .commands
        .try_iter()
        .filter_map(|command| match command {
            UiCommand::Workbench {
                workspace_id,
                request,
                ..
            } if workspace_id == id => Some(*request),
            _ => None,
        })
        .collect();
    assert!(requests.contains(&ClientMessage::CheckWorkspaceRepo { workspace_id: id }));
    assert!(requests.contains(&ClientMessage::GetWidgetResults {
        workspace_id: id,
        refresh: None,
    }));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WorkspaceRepoStatus(Some(true))),
    );
    assert!(w.app.state.workbench_repo_update);
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("Shared workspace setup available")
    );
}

#[test]
fn visible_diagnostics_discards_the_retired_report_and_refreshes_on_reconnect() {
    use daedalus_proto::{actions::ActionOrigin, actions_v2::SessionInspection};
    use daedalus_ui::bridge::DiagnosticReport;

    let workspace = workspace("Diagnostic connection");
    let workspace_id = workspace.id;
    let mut w = modern_client(workspace);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    let UiCommand::InspectDiagnostics { ticket: old, .. } = w.command() else {
        panic!("expected a diagnostic inspection");
    };
    let session_id = uuid::Uuid::new_v4();
    let event = |ticket, daemon: &str| UiEvent::Diagnostics {
        workspace_id,
        ticket,
        result: Box::new(Ok(DiagnosticReport {
            daemon: daemon.to_owned(),
            terminal: "fixture".into(),
            isolation: "local".into(),
            workspace: None,
            session: Some(SessionInspection {
                session_id,
                origin: ActionOrigin::HumanAuthenticated,
                persistence_health: None,
            }),
        })),
    };
    let lines = |w: &Workbench| w.app.state.settings.diagnostics.lines.join("\n");
    w.app.handle_daemon_event(event(old, "retired daemon"));
    assert!(lines(&w).contains("retired daemon"));
    let focus = w.app.state.settings.focus;
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!lines(&w).contains("retired daemon"));
    w.app.handle_daemon_event(UiEvent::Connected);
    let UiCommand::InspectDiagnostics {
        workspace_id: current,
        ticket,
    } = w.command()
    else {
        panic!("visible Diagnostics should refresh after readiness");
    };
    assert_eq!(current, workspace_id);
    assert_ne!(ticket, old);
    assert_eq!(w.app.state.settings.focus, focus);
    assert!(w.app.state.settings.open && w.app.state.settings.is_diagnostics_page());
    w.app.handle_daemon_event(event(old, "retired daemon"));
    assert!(!lines(&w).contains("retired daemon"));
    w.app.handle_daemon_event(event(ticket, "current daemon"));
    assert!(lines(&w).contains("current daemon"));
    assert!(lines(&w).contains(&session_id.to_string()));
}
