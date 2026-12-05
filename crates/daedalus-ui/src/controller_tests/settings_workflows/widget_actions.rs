use super::*;

#[test]
fn widget_details_hold_action_output_until_explicit_refresh() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetInstance,
        WidgetResult, WidgetSnapshot,
    };

    let ws = workspace("Widget details");
    let id = ws.id;
    let agent = ws.panes[0].id;
    let mut w = modern_client(ws);
    let mut state = workbench_snapshot(1);
    state.document.widgets.push(WidgetInstance {
        id: "runner".into(),
        name: "Diagnostics".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            actions: vec![NamedAction {
                id: "terminal".into(),
                label: "Terminal".into(),
                action: WidgetAction::Terminal {
                    role: PaneRole::Agent,
                },
            }],
            ..Default::default()
        }),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
    let result = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: vec![(
            "Log".into(),
            (1..=10)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )],
    };
    let results = ResponsePayload::WidgetResults(vec![WidgetSnapshot {
        workbench_revision: None,
        id: "runner".into(),
        result: result.clone(),
    }]);
    daemon_widget_readings(&mut w, id, results.clone());
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    assert_eq!(w.app.state.settings.heading(), "Diagnostics");
    assert_eq!(
        w.app.state.settings.label(Control::CustomDetail(0)),
        "Log · line 1"
    );
    assert!(
        w.app
            .state
            .settings
            .control_order()
            .any(|c| c == Control::CustomDetail(9))
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomDetail(9)),
        "line 10"
    );

    apply_control(&mut w, Control::CustomViewAction(0));
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a widget action")
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { widget, action, .. }
        if widget == "runner" && action == "terminal")
    );
    let action_output = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Detailed output".into(),
        level: StatusLevel::Info,
        details: vec![],
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation.clone(),
        Ok(ResponsePayload::WidgetAction(WidgetActionResult::Output(
            action_output.clone(),
        ))),
    );
    daemon_widget_readings(&mut w, id, results.clone());
    assert_eq!(
        w.app.state.settings.inline_widget_output(),
        Some(&action_output)
    );
    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench {
        operation: refresh,
        request,
        ..
    } = w.command()
    else {
        panic!("expected a widget refresh");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::GetWidgetResults { refresh: Some(widget), .. }
        if widget == "runner")
    );
    daemon_workbench_reply(&mut w, id, refresh, Ok(results));
    assert_eq!(w.app.state.settings.custom.preview, Some(result));
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
            agent,
        ))),
    );
    assert!(!w.app.state.settings.open);
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
}

#[test]
fn widget_action_runner_opens_the_terminal_when_promoted() {
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetDisplay,
        WidgetElement, WidgetInstance, WorkspaceCommand,
    };

    for (primary, displayed) in [(true, false), (true, true), (false, true), (false, false)] {
        let ws = workspace("Widget runner action");
        let id = ws.id;
        let mut started = ws.panes[2].clone();
        started.id = PaneId::new();
        let started_id = started.id;
        let mut w = modern_client(ws);
        let mut snapshot = workbench_snapshot(4);
        snapshot.document.widgets.push(WidgetInstance {
            id: "checks".into(),
            name: "Checks".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                actions: vec![NamedAction {
                    id: "check".into(),
                    label: "Run checks".into(),
                    action: WidgetAction::Command {
                        command: WorkspaceCommand {
                            argv: vec!["check".into()],
                            env: vec![],
                            timeout_seconds: None,
                        },
                        run_in_runner: true,
                    },
                }],
                display: WidgetDisplay {
                    primary_action: primary.then(|| "check".into()),
                    elements: if displayed {
                        vec![WidgetElement::Button {
                            action: "check".into(),
                        }]
                    } else {
                        Vec::new()
                    },
                    ..WidgetDisplay::default()
                },
                ..WidgetDefinition::default()
            }),
        });
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(snapshot)),
        );
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);

        let (expected_cols, expected_rows) = w.app.launch_pane_size();
        apply_control(&mut w, Control::CustomViewAction(0));
        let UiCommand::Workbench {
            operation, request, ..
        } = w.command()
        else {
            panic!("expected a widget action");
        };
        if primary || displayed {
            assert!(matches!(request.as_ref(), ClientMessage::ActivateWidget {
                workspace_id, widget, revision: 4, action, cols, rows,
            } if *workspace_id == id && widget == "checks" && action.as_deref() == displayed.then_some("check")
                && (*cols, *rows) == (expected_cols, expected_rows)));
            daemon_workbench_reply(
                &mut w,
                id,
                operation,
                Ok(ResponsePayload::WidgetAction(
                    WidgetActionResult::RunnerStarted(started),
                )),
            );
            assert!(!w.app.state.settings.open);
            assert_eq!(w.app.state.focused_pane_id(), Some(started_id));
        } else {
            assert!(
                matches!(request.as_ref(), ClientMessage::InvokeWidgetAction {
                workspace_id, widget, action,
            } if *workspace_id == id && widget == "checks" && action == "check")
            );
            assert!(w.app.state.settings.open);
        }
    }
}

#[test]
fn delayed_widget_action_cannot_close_or_report_into_reopened_settings() {
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetInstance,
    };

    for reply_kind in ["pane", "error", "runner"] {
        let mut ws = workspace("Widget navigation");
        let id = ws.id;
        let agent = ws.panes[0].id;
        let runner = ws.panes[2].id;
        let mut started = ws.panes[2].clone();
        started.id = PaneId::new();
        let started_id = started.id;
        ws.panes[0].status = PaneStatus::Idle;
        let mut w = modern_client(ws);
        let mut state = workbench_snapshot(1);
        state.document.widgets.push(WidgetInstance {
            id: "terminal".into(),
            name: "Terminal".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                actions: vec![NamedAction {
                    id: "terminal".into(),
                    label: "Terminal".into(),
                    action: WidgetAction::Terminal {
                        role: PaneRole::Runner,
                    },
                }],
                ..Default::default()
            }),
        });
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);
        apply_control(&mut w, Control::CustomViewAction(0));
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("expected a widget action");
        };
        w.app.handle_settings_action(SettingsAction::Cancel);
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);
        let reply = match reply_kind {
            "pane" => Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
                runner,
            ))),
            "error" => Err("Older widget failure".into()),
            "runner" => Ok(ResponsePayload::WidgetAction(
                WidgetActionResult::RunnerStarted(started),
            )),
            _ => unreachable!(),
        };
        daemon_workbench_reply(&mut w, id, operation, reply);
        assert!(w.app.state.settings.open, "reply: {reply_kind}");
        assert!(w.app.state.settings.error.is_none(), "reply: {reply_kind}");
        assert_eq!(w.app.state.focused_pane_id(), Some(agent));
        if reply_kind == "runner" {
            assert!(w.app.state.panes.contains_key(&started_id));
            assert_eq!(w.app.state.pane_id_for_role(PaneRole::Runner), Some(runner));
            assert!(
                matches!(w.command(), UiCommand::RequestSnapshot { pane_id } if pane_id == started_id)
            );
        }
    }
}

#[test]
fn manual_widget_refresh_ignores_results_for_an_older_workbench_snapshot() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetInstance, WidgetResult, WidgetSnapshot,
    };

    let workspace = workspace("Manual refresh");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    let mut original = workbench_snapshot(1);
    original.document.widgets.push(WidgetInstance {
        id: "manual".into(),
        name: "Manual".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(original.clone())),
    );
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a widget refresh");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::GetWidgetResults { refresh: Some(widget), .. }
        if widget == "manual")
    );

    let mut edited = original;
    edited.revision = 2;
    edited.document.widgets[0].name = "Edited".into();
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(edited)),
    );
    let snapshot = |label: &str| WidgetSnapshot {
        workbench_revision: None,
        id: "manual".into(),
        result: WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: label.into(),
            level: StatusLevel::Ok,
            details: vec![],
        },
    };
    let current = snapshot("new-output");
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![current.clone()]),
    );
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResults(vec![snapshot("old-output")])),
    );

    assert_eq!(w.app.state.widget_results, vec![current.clone()]);
    assert_eq!(w.app.state.settings.custom.preview, Some(current.result));
}

#[test]
fn widget_poll_rejects_an_old_request_or_an_old_daemon_revision() {
    use daedalus_proto::workbench::{WidgetResult, WidgetSnapshot};

    let ws = workspace("Widget revision");
    let id = ws.id;
    let mut w = modern_client(ws);
    let reading = |label: &str, revision| WidgetSnapshot {
        id: "timer".into(),
        workbench_revision: revision,
        result: WidgetResult {
            observed_keys: Default::default(),
            label: label.into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: vec![],
            element_values: Default::default(),
        },
    };
    let mut initial = workbench_snapshot(1);
    let mut widget = timed_widget("Initial");
    widget.id = "timer".into();
    initial.document.widgets.push(widget);
    let next = |w: &mut Workbench, state| {
        daemon_workbench_reply(
            w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
        w.commands
            .try_iter()
            .find_map(|command| match command {
                UiCommand::Workbench {
                    operation: operation @ WorkbenchOperation::WidgetRead { .. },
                    ..
                } => Some(operation),
                _ => None,
            })
            .expect("expected a widget poll")
    };
    let first = next(&mut w, initial.clone());
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![reading("Old reading", Some(1))]),
    );
    assert_eq!(w.app.state.widget_results.len(), 1);
    w.app.open_widget_details(Some(0));

    initial.revision = 2;
    initial.document.widgets[0].name = "Edited".into();
    let current = next(&mut w, initial);
    assert!(w.app.state.widget_results.is_empty());
    assert!(w.app.state.settings.custom.preview.is_none());
    for (operation, revision) in [(first, None), (current.clone(), Some(1))] {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::WidgetResults(vec![reading(
                "Old reading",
                revision,
            )])),
        );
        assert!(w.app.state.widget_results.is_empty());
        assert!(w.app.state.settings.custom.preview.is_none());
    }
    let expected = reading("Current reading", Some(2));
    daemon_workbench_reply(
        &mut w,
        id,
        current,
        Ok(ResponsePayload::WidgetResults(vec![expected.clone()])),
    );
    assert_eq!(w.app.state.widget_results, vec![expected.clone()]);
    assert_eq!(w.app.state.settings.custom.preview, Some(expected.result));
}

#[test]
fn widget_report_refresh_keeps_the_reading_and_reports_failure_before_retry() {
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetInstance, WidgetResult, WidgetSnapshot,
    };

    let ws = workspace("Widget report refresh");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut state = workbench_snapshot(1);
    state.document.widgets.push(WidgetInstance {
        id: "checks".into(),
        name: "Checks".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    let snapshot = |label: &str| WidgetSnapshot {
        workbench_revision: None,
        id: "checks".into(),
        result: WidgetResult {
            label: label.into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: vec![],
            observed_keys: Default::default(),
            element_values: Default::default(),
        },
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state)),
    );
    daemon_widget_readings(
        &mut w,
        id,
        ResponsePayload::WidgetResults(vec![snapshot("Recorded result")]),
    );
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    let announces = |w: &Workbench, expected: &str| {
        let tree = accessibility::workbench_tree(
            &w.app.state,
            1100.,
            700.,
            1.,
            &mut accessibility::TerminalControls::default(),
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(expected))
        );
    };

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected refresh")
    };
    announces(&w, "Refreshing widget result…");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );
    apply_control(&mut w, Control::CustomRefresh);
    assert!(w.commands.try_recv().is_err());

    w.app.handle_settings_action(SettingsAction::Cancel);
    assert!(!w.app.state.settings.open);
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    announces(&w, "Refreshing widget result…");
    assert!(!w.app.state.settings.enabled(Control::CustomRefresh));
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );
    apply_control(&mut w, Control::CustomRefresh);
    assert!(w.commands.try_recv().is_err());

    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Err("Could not refresh the source.".into()),
    );
    announces(&w, "Could not refresh the source.");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Recorded result"
    );

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected retry")
    };
    w.app.handle_settings_action(SettingsAction::Cancel);
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResults(vec![snapshot(
            "Updated result",
        )])),
    );
    announces(&w, "Widget result refreshed.");
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Updated result"
    );

    apply_control(&mut w, Control::CustomRefresh);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected refresh")
    };
    apply_control(&mut w, Control::PreferencesPage);
    apply_control(&mut w, Control::CustomWidgetsPage);
    assert!(
        w.app
            .state
            .settings
            .widget_report_refresh_feedback()
            .is_none()
    );
    daemon_workbench_reply(&mut w, id, operation, Err("Retired request failed.".into()));
    assert!(
        w.app
            .state
            .settings
            .widget_report_refresh_feedback()
            .is_none()
    );
    assert!(w.app.state.settings.error.is_none());
}

#[test]
fn duplicate_widget_test_keeps_the_in_flight_preview() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{NamedAction, WidgetAction, WidgetResult, WidgetStyle},
    };

    let ws = workspace("Preview admission");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    w.app.state.settings.set_value(Control::CustomName, "Draft");
    let draft = w.app.state.settings.custom.draft.as_mut().unwrap();
    draft.definition.display.style = WidgetStyle::Button;
    draft.definition.display.primary_action = Some("check".into());
    draft.definition.actions.push(NamedAction {
        id: "check".into(),
        label: "Run checks".into(),
        action: WidgetAction::Diff,
    });
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("preview");
    };

    apply_control(&mut w, Control::CustomPreview);
    assert!(w.idle(), "the same draft already has a preview in flight");
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Ready".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert_eq!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .map(|result| result.label.as_str()),
        Some("Ready")
    );
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 1000., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Button
            && node.label() == Some("Draft · Run checks · OK · Ready")
            && node.is_disabled()
            && !node.supports_action(accesskit::Action::Click)
    }));
}

#[test]
fn widget_preview_shows_the_tested_elements_before_saving() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{
            NamedAction, WidgetAction, WidgetDefinition, WidgetDisplay, WidgetElement, WidgetField,
            WidgetInstance, WidgetResult,
        },
    };

    let ws = workspace("Live widget preview");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut snapshot = workbench_snapshot(1);
    let metric = |field: &str, label: &str| WidgetField {
        source: "build".into(),
        field: field.into(),
        label: Some(label.into()),
    };
    snapshot.document.widgets.push(WidgetInstance {
        id: "release".into(),
        name: "Release checklist".into(),
        pinned: false,
        template: None,
        definition: Some(WidgetDefinition {
            display: WidgetDisplay {
                elements: vec![
                    WidgetElement::Status,
                    WidgetElement::Counter {
                        field: metric("passed", "Passed"),
                    },
                    WidgetElement::Progress {
                        field: metric("verified", "Verified"),
                        max: 10,
                    },
                    WidgetElement::Progress {
                        field: metric("pending", "Pending"),
                        max: 10,
                    },
                    WidgetElement::Button {
                        action: "diff".into(),
                    },
                ],
                ..Default::default()
            },
            actions: vec![NamedAction {
                id: "diff".into(),
                label: "View diff".into(),
                action: WidgetAction::Diff,
            }],
            ..Default::default()
        }),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomEdit);
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected a widget preview");
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            label: "In progress".into(),
            level: StatusLevel::Warn,
            observed_keys: Default::default(),
            element_values: [(
                "build".into(),
                [
                    ("passed".into(), "3".into()),
                    ("verified".into(), "7.5".into()),
                    ("pending".into(), "0x10".into()),
                ]
                .into(),
            )]
            .into(),
            details: vec![("Source".into(), "Release checks".into())],
        })),
    );
    let settings = &mut w.app.state.settings;
    let report = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .control_order()
            .filter(|control| matches!(control, Control::CustomDetail(_)))
            .map(|control| settings.label(control))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        report(settings),
        [
            "Status · In progress (Warning)",
            "Passed · 3",
            "Verified · 7.5 / 10",
            "Pending · Unavailable",
            "Source · Release checks",
        ]
    );
    let preview_rows = |width| {
        let layout = settings.layout(settings.modal_rect(width, 720., 1.), 1.);
        let preview = layout
            .live_widget_preview
            .expect("preview fits the settings dialog");
        for cell in preview.rows.iter().flat_map(|row| &row.cells) {
            assert!(cell.bounds.right() <= preview.bounds.right() + 0.1);
        }
        preview.rows.len()
    };
    assert!(preview_rows(390.) > preview_rows(1000.));
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 1000., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::ProgressIndicator
            && node.numeric_value() == Some(7.5)
            && node.max_numeric_value() == Some(10.)
    }));
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Label && node.value() == Some("Pending: Unavailable")
    }));
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Button
            && node.label() == Some("View diff")
            && node.is_disabled()
            && !node.supports_action(accesskit::Action::Click)
    }));
    let settings = &mut w.app.state.settings;
    settings.set_value(Control::CustomName, "Edited checklist");
    assert!(report(settings).is_empty());
}

#[test]
fn busy_widget_preview_rejection_settles_only_its_request() {
    use daedalus_proto::{StatusLevel, workbench::WidgetResult};

    let ws = workspace("Preview admission");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Original");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation: original,
        ..
    } = w.command()
    else {
        panic!("preview");
    };

    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Edited");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation: edited, ..
    } = w.command()
    else {
        panic!("edited preview");
    };
    assert_ne!(edited, original);

    daemon_workbench_reply(
        &mut w,
        id,
        edited,
        Err("A widget operation is already running.".into()),
    );
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("A widget operation is already running.")
    );
    daemon_workbench_reply(
        &mut w,
        id,
        original,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Original".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert!(w.app.state.settings.custom.preview.is_none());

    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("retry");
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Edited".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        })),
    );
    assert_eq!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .map(|result| result.label.as_str()),
        Some("Edited")
    );
}

#[test]
fn advanced_definition_validation_keeps_focus_and_preserves_edited_actions() {
    use daedalus_proto::workbench::{NamedAction, WidgetAction, WidgetDefinition};

    let ws = workspace("Advanced editor");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(3))),
    );
    w.commands.try_iter().for_each(drop);
    for control in [
        Control::CustomWidgetsPage,
        Control::CustomNew,
        Control::CustomAdvanced,
        Control::CustomOpenDefinition,
    ] {
        apply_control(&mut w, control);
    }
    assert_eq!(w.app.state.settings.focus, Control::CustomDefinition);
    assert!(
        w.app
            .state
            .settings
            .control_order()
            .any(|c| c == Control::CustomDefinition)
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomDefinition, "{ invalid");
    apply_control(&mut w, Control::CustomApplyDefinition);
    assert!(w.app.state.settings.error.is_some());
    assert!(w.app.state.settings.custom.advanced);
    assert!(w.idle());

    let definition = WidgetDefinition {
        actions: vec![NamedAction {
            id: "logs".into(),
            label: "Logs".into(),
            action: WidgetAction::Logs {
                role: PaneRole::Service,
            },
        }],
        ..Default::default()
    };
    w.app.state.settings.set_value(
        Control::CustomDefinition,
        &serde_json::to_string(&definition).unwrap(),
    );
    apply_control(&mut w, Control::CustomApplyDefinition);
    assert!(!w.app.state.settings.custom.advanced);
    assert_eq!(w.app.state.settings.focus, Control::CustomOpenDefinition);
    apply_control(&mut w, Control::CustomEditorDefinition);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Diagnostics");
    apply_control(&mut w, Control::CustomPreview);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(request.as_ref(), ClientMessage::PreviewWidget { definition: sent, .. } if sent == &definition)));
}

#[test]
fn changing_the_edited_widget_does_not_rebase_its_draft() {
    use daedalus_proto::workbench::{WidgetDefinition, WidgetInstance};

    let ws = workspace("Existing edit");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut initial = workbench_snapshot(3);
    initial.document.widgets.push(WidgetInstance {
        id: "existing".into(),
        name: "Original widget".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition::default()),
    });
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    w.app.open_widget_details(Some(0));
    apply_control(&mut w, Control::CustomEdit);
    assert_eq!(
        w.app.state.settings.label(Control::CustomSave),
        "Save widget"
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Keep local draft");
    w.commands.try_iter().for_each(drop);

    let mut concurrent = initial;
    concurrent.revision = 4;
    concurrent.document.widgets.first_mut().unwrap().name = "Changed elsewhere".into();
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(concurrent)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomSave);
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    assert_eq!(
        w.app.state.settings.widget_recovery_hint(),
        Some("Widget changed. Loading replaces this draft.")
    );
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Keep local draft")
    );
    assert!(w.idle());
}
