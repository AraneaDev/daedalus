use super::*;
use accesskit::{Action, ActionRequest, Role, TreeId};
use daedalus_proto::workbench::{
    NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetElement, WidgetInstance,
    WidgetResult, WidgetSnapshot, WorkbenchState, WorkspaceDocument,
};
use daedalus_proto::{ClientMessage, ResponsePayload, StatusLevel};
use daedalus_ui::layout::{
    CARGO_BAR_LOGICAL_HEIGHT, HitTarget, Rect, TerminalTool, WorkspaceLayout, hit_test,
};
use daedalus_ui::settings::Control;

#[test]
fn widget_editor_ignores_stale_clicks_between_save_and_discard() {
    let mut w = Workbench::new();
    let ws = workspace("Widget editor");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.daemon_features.workbench = true;
    w.app.open_workspace_settings();
    w.app.workbench_response(
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Widget editor".into()),
            repo_baseline: None,
        })),
    );
    w.commands.try_iter().for_each(drop);
    let settings = &mut w.app.state.settings;
    settings.activate(Control::CustomWidgetsPage);
    settings.activate(Control::CustomNew);
    settings.set_value(Control::CustomName, "Draft");

    let metrics = metrics(320, 640, 1);
    let bounds = |w: &Workbench, action| {
        let settings = &w.app.state.settings;
        settings
            .layout(settings.modal_rect(320., 640., 1.), 1.)
            .controls
            .into_iter()
            .find_map(|(control, rect)| (control == action).then_some(rect))
            .expect("visible footer action")
    };
    let escape = Key::Named(NamedKey::Escape);
    let save = bounds(&w, Control::CustomSave);
    w.app.record_painted_settings_controls(metrics);
    w.app.settings_key(&escape);
    let discard = bounds(&w, Control::CustomDiscardDraft);
    w.app.pointer.position = (
        (save.x.max(discard.x) + save.right().min(discard.right())) / 2.,
        (save.y.max(discard.y) + save.bottom().min(discard.bottom())) / 2.,
    );
    let (x, y) = w.app.pointer.position;
    assert!(save.contains(x, y) && discard.contains(x, y));

    w.app.click_at(metrics);
    assert_eq!(w.app.state.settings.focus, Control::CustomKeepEditing);
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Draft")
    );

    w.app.record_painted_settings_controls(metrics);
    w.app.settings_key(&escape);
    w.app.click_at(metrics);
    assert_eq!(w.app.state.settings.focus, Control::CustomName);
    assert!(w.idle(), "the stale click must not save the draft");

    w.app.settings_key(&escape);
    w.app.record_painted_settings_controls(metrics);
    w.app.click_at(metrics);
    assert!(w.app.state.settings.widget_editor_page().is_none());
    assert!(
        w.idle(),
        "the painted discard button only closes the editor"
    );
}

#[test]
fn terminal_header_tools_have_live_targets_and_keep_terminal_space() {
    let mut workbench = Workbench::new();
    let workspace = workspace("Build");
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.state.set_zoomed(true);
    let metrics = ViewportMetrics {
        size: (1120, 720).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = workbench.app.layout_for(metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &workbench.app.state,
        1120.,
        720.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (id, find) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Find"))
        .unwrap();
    let rect = find.bounds().unwrap();
    assert!(
        layout
            .named_tabs
            .iter()
            .all(|tab| f64::from(tab.rect.right()) <= rect.x0)
    );
    let request = ActionRequest {
        action: Action::Click,
        target_node: *id,
        target_tree: TreeId::ROOT,
        data: None,
    };
    let target = controls
        .action_with_layout(&workbench.app.state, &request, || Some(layout))
        .unwrap();
    workbench.app.activate_session(target);
    assert!(workbench.app.state.search.is_some());
    workbench.app.state.close_search();
    let narrow = workbench.app.layout_for(ViewportMetrics {
        size: (245, 720).into(),
        ..metrics
    });
    assert!(
        narrow
            .terminal_tools
            .iter()
            .any(|(tool, _)| *tool == TerminalTool::Actions)
    );
    assert!(narrow.terminal_tools.len() < 4);
    workbench
        .app
        .activate_session(HitTarget::TerminalTool(TerminalTool::Actions));
    assert!(
        workbench
            .app
            .state
            .action_palette
            .is_terminal_actions_picker()
    );
    workbench.app.confirm_workspace_action();
    assert!(workbench.app.state.search.is_some());
    workbench.app.state.close_search();
    workbench
        .app
        .activate_session(HitTarget::TerminalTool(TerminalTool::Actions));
    workbench.app.state.focus_clicked_pane(PaneRole::Runner);
    workbench.app.confirm_workspace_action();
    assert!(workbench.app.state.search.is_none());
    assert!(
        controls
            .action_with_layout(&workbench.app.state, &request, || {
                Some(workbench.app.layout_for(metrics))
            })
            .is_none()
    );
}

#[test]
fn agent_header_is_an_accessible_button_even_for_an_empty_split_slot() {
    let mut workbench = Workbench::new();
    let mut workspace = workspace("Build");
    workspace.panes.retain(|pane| pane.role != PaneRole::Agent);
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.state.focused_role = PaneRole::Runner;
    workbench.app.state.set_zoomed(false);
    let metrics = ViewportMetrics {
        size: (1120, 720).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = workbench.app.layout_for(metrics);
    let pill = layout.pane(PaneRole::Agent).unwrap().action_pill.unwrap();
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &workbench.app.state,
        1120.,
        720.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (id, button) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Add agent"))
        .unwrap();
    assert_eq!(button.bounds().unwrap().x0, f64::from(pill.x));
    let request = ActionRequest {
        action: Action::Click,
        target_node: *id,
        target_tree: TreeId::ROOT,
        data: None,
    };
    let target = controls
        .action_with_layout(&workbench.app.state, &request, || Some(layout))
        .unwrap();
    assert_eq!(target, HitTarget::PaneHeaderAction(PaneRole::Agent));
    workbench.app.state.set_zoomed(true);
    assert_eq!(
        controls.action_with_layout(&workbench.app.state, &request, || {
            Some(workbench.app.layout_for(metrics))
        }),
        None
    );
    workbench.app.state.set_zoomed(false);
    workbench.app.activate_session(target);
    assert_eq!(workbench.app.state.focused_role, PaneRole::Agent);
    assert!(workbench.app.state.picker.open);
}

#[test]
fn focused_runner_summary_adds_details_beyond_the_visible_failed_tab() {
    let mut workbench = Workbench::new();
    let mut workspace = workspace("Build");
    let runner = &mut workspace.panes[2];
    runner.status = PaneStatus::Exited { code: Some(9) };
    let runner = runner.id;
    workbench.app.state.set_workspaces(vec![workspace]);
    workbench.app.state.set_zoomed(true);
    let metrics = ViewportMetrics {
        size: (1120, 720).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let draws_runner_summary = |layout: &WorkspaceLayout| {
        layout
            .insight_rows
            .iter()
            .any(|(role, _)| *role == PaneRole::Runner)
    };
    let layout = workbench.app.layout_for(metrics);
    assert!(
        layout
            .named_tabs
            .iter()
            .any(|tab| tab.kind.session() == Some(runner))
    );
    assert!(!draws_runner_summary(&layout));

    let pane = workbench.app.state.panes.get_mut(&runner).unwrap();
    pane.insight = Some(daedalus_proto::RunnerInsight {
        failed: 2,
        ..Default::default()
    });
    assert!(draws_runner_summary(&workbench.app.layout_for(metrics)));
    workbench.app.state.panes.get_mut(&runner).unwrap().insight =
        Some(daedalus_proto::RunnerInsight {
            phase: "Failed".into(),
            diagnostic: Some("Two tests failed".into()),
            ..Default::default()
        });
    assert!(draws_runner_summary(&workbench.app.layout_for(metrics)));
}

fn widgets(pinned: &[bool]) -> WorkbenchState {
    let mut document = WorkspaceDocument::new("Widgets".into());
    document.widgets = pinned
        .iter()
        .enumerate()
        .map(|(index, &pinned)| WidgetInstance {
            id: format!("widget-{index}"),
            name: format!("Widget {index}"),
            pinned,
            template: None,
            definition: Some(WidgetDefinition {
                actions: vec![NamedAction {
                    id: "terminal".into(),
                    label: "Open runner terminal".into(),
                    action: WidgetAction::Terminal {
                        role: PaneRole::Runner,
                    },
                }],
                ..Default::default()
            }),
        })
        .collect();
    WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    }
}

fn metrics(w: u32, h: u32, dpi: u32) -> ViewportMetrics {
    ViewportMetrics {
        size: (w * dpi, h * dpi).into(),
        scale_factor: dpi as f32,
        cell: (8. * dpi as f32, 16. * dpi as f32),
    }
}

fn center(bounds: Rect) -> (f32, f32) {
    (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
}

#[test]
fn narrow_cargo_footer_keeps_pinned_widgets_reachable() {
    let mut w = Workbench::new();
    let mut ws = workspace("Cargo and widgets");
    ws.project.tools.push("Cargo".into());
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);

    for dpi in [1, 2] {
        let scale = dpi as f32;
        let viewport = metrics(320, 550, dpi);
        for (pins, expected) in [(&[true][..], Some(0)), (&[true, true][..], None)] {
            w.app.state.workbench = Some((id, widgets(pins)));
            let layout = w.app.layout_for(viewport);
            let cargo = layout.cargo_buttons(scale).collect::<Vec<_>>();
            let [(index, widget)] = layout.widget_buttons.as_slice() else {
                panic!("expected one reachable widget slot at scale {scale}");
            };
            assert_eq!(*index, expected);
            assert_eq!(cargo.len(), 2);
            assert!(cargo.iter().all(|(_, rect)| rect.width >= 72. * scale));
            assert!(cargo[1].1.right() < widget.x);
            assert!(widget.right() <= viewport.size.width as f32);
            let (x, y) = center(*widget);
            assert_eq!(
                hit_test(&layout, 1, scale, viewport.cell.0, viewport.cell.1, x, y),
                HitTarget::CustomWidget(expected),
            );
        }
    }
}

fn click(app: &mut DaedalusApp, metrics: ViewportMetrics, bounds: Rect) {
    let (x, y) = center(bounds);
    app.handle_cursor_moved(x, y);
    app.click_at(metrics);
    app.pointer.end_drag();
}

#[test]
fn widget_button_activates_from_the_bottom_bar_and_accessibility_tree() {
    let mut w = Workbench::new();
    let ws = workspace("Widget button");
    let id = ws.id;
    let agent = ws.panes[0].id;
    let mut runner = ws.panes[2].clone();
    runner.id = daedalus_proto::PaneId::new();
    w.app.state.set_workspaces(vec![ws]);
    let mut state = widgets(&[true]);
    state.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .display
        .primary_action = Some("terminal".into());
    w.app.state.workbench = Some((id, state));
    let viewport = metrics(700, 460, 1);
    let layout = w.app.layout_for(viewport);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree(&w.app.state, 700., 460., 1., &mut controls);
    let (target_node, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Open runner terminal"))
        .unwrap();
    let request = ActionRequest {
        target_node: *target_node,
        target_tree: TreeId::ROOT,
        action: Action::Click,
        data: None,
    };
    click(&mut w.app, viewport, layout.widget_buttons[0].1);
    for index in 0..2 {
        if index == 1 {
            // The same accessibility control works again once the first reply arrives.
            let target = controls.action(&w.app.state, &request).unwrap();
            w.app.activate_session(target);
        }
        let tree = accessibility::workbench_tree(&w.app.state, 700., 460., 1., &mut controls);
        let button = &tree
            .nodes
            .iter()
            .find(|(id, _)| *id == request.target_node)
            .unwrap()
            .1;
        assert!(button.is_disabled());
        assert!(!button.supports_action(Action::Click));
        assert!(controls.action(&w.app.state, &request).is_none());
        let UiCommand::Workbench {
            request, operation, ..
        } = w.command()
        else {
            panic!("expected a widget command");
        };
        assert!(
            matches!(*request, ClientMessage::ActivateWidget { workspace_id, widget, revision: 1, .. }
            if workspace_id == id && widget == "widget-0")
        );
        w.app.workbench_response(
            id,
            operation,
            Ok(ResponsePayload::WidgetAction(
                WidgetActionResult::RunnerStarted(runner.clone()),
            )),
        );
        assert!(w.app.state.panes.contains_key(&runner.id));
        assert_eq!(
            w.app.state.pane_id_for_role(PaneRole::Runner),
            Some(runner.id)
        );
        if index == 0 {
            assert!(
                matches!(w.command(), UiCommand::RequestSnapshot { pane_id } if pane_id == runner.id)
            );
        }
    }
    assert!(!w.app.state.settings.open);
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));
    assert_eq!(
        w.app.state.pane_id_for_role(PaneRole::Runner),
        Some(runner.id)
    );
}

#[test]
fn button_details_show_cached_status_and_the_primary_action_beyond_the_first_four() {
    let mut w = Workbench::new();
    let ws = workspace("Widget details");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    let action = definition.actions.remove(0);
    definition.actions.extend((0..4).map(|index| NamedAction {
        id: format!("other-{index}"),
        ..action.clone()
    }));
    definition.display.primary_action = Some(action.id.clone());
    definition.actions.push(action);
    w.app.state.workbench = Some((id, state));
    w.app.state.widget_results.push(WidgetSnapshot {
        workbench_revision: None,
        id: "widget-0".into(),
        result: WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Last run".into(),
            level: StatusLevel::Ok,
            details: vec![("Passed".into(), "12".into())],
        },
    });
    w.app.open_widget_details(None);
    let action = w.app.state.settings.activate(Control::CustomInspect);
    w.app.handle_settings_action(action);
    let settings = &w.app.state.settings;
    assert_eq!(settings.label(Control::CustomDetail(0)), "Passed · 12");
    assert!(
        settings
            .control_order()
            .any(|control| control == Control::CustomViewAction(4))
    );
}

#[test]
fn pending_widget_actions_are_independent_across_workspaces() {
    let mut w = Workbench::new();
    let first = workspace("First widget workspace");
    let second = workspace("Second widget workspace");
    let first_id = first.id;
    let second_id = second.id;
    w.app.state.set_workspaces(vec![first, second]);
    let mut stored = widgets(&[true]);
    stored.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .display
        .primary_action = Some("terminal".into());
    let start = |w: &mut Workbench, workspace_id| {
        w.app.state.select_workspace(workspace_id);
        w.app.state.workbench = Some((workspace_id, stored.clone()));
        assert!(!w.app.state.widget_actions_pending());
        w.app.activate_session(HitTarget::CustomWidget(Some(0)));
        let UiCommand::Workbench {
            operation,
            workspace_id: owner,
            ..
        } = w.command()
        else {
            panic!("expected an action in the selected workspace");
        };
        assert_eq!(owner, workspace_id);
        assert!(w.app.state.widget_actions_pending());
        operation
    };
    let first_action = start(&mut w, first_id);
    let second_action = start(&mut w, second_id);
    w.app
        .workbench_response(first_id, first_action, Err("Old action failed".into()));
    assert!(w.app.state.widget_actions_pending());
    assert!(w.app.state.toast.current.is_none());
    w.app.workbench_response(
        second_id,
        second_action,
        Err("Current action failed".into()),
    );
    assert!(!w.app.state.widget_actions_pending());
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .is_some_and(|(message, _, _)| message == "Current action failed")
    );
}

#[test]
fn inline_widget_button_sends_its_named_action_and_group_click_opens_details() {
    let mut w = Workbench::new();
    let ws = workspace("Widget elements");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.display.primary_action = Some("terminal".into());
    definition.actions.push(NamedAction {
        id: "diff".into(),
        label: "View diff".into(),
        action: WidgetAction::Diff,
    });
    definition.display.elements = vec![
        WidgetElement::Status,
        WidgetElement::Button {
            action: "diff".into(),
        },
    ];
    w.app.state.workbench = Some((id, state));

    w.app.activate_session(HitTarget::WidgetElementAction {
        widget: 0,
        element: 1,
    });
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a widget action");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::ActivateWidget { widget, action: Some(action), revision: 1, .. }
        if widget == "widget-0" && action == "diff")
    );
    assert!(!w.app.state.settings.open);

    assert!(w.app.state.widget_action_in_view());
    let layout = w.app.layout_for(metrics(1000, 660, 1));
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1000.,
        660.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (button_id, button) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("View diff"))
        .unwrap();
    assert!(
        tree.nodes.iter().any(|(_, node)| {
            node.label() == Some("Open runner terminal") && node.is_disabled()
        })
    );
    assert!(button.is_disabled());
    assert!(!button.supports_action(Action::Click));
    assert!(
        controls
            .action(
                &w.app.state,
                &ActionRequest {
                    target_node: *button_id,
                    target_tree: TreeId::ROOT,
                    action: Action::Click,
                    data: None,
                }
            )
            .is_none()
    );
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("Open Widget 0 widget") && node.supports_action(Action::Click)
    }));
    w.app.activate_session(HitTarget::WidgetElementAction {
        widget: 0,
        element: 1,
    });
    assert!(w.commands.try_recv().is_err());
    assert!(w.app.state.toast.current.is_none());
    w.app.state.show_toast("An unrelated notice", false);
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(
            WidgetActionResult::Output(WidgetResult {
                label: "Untracked files".into(),
                level: StatusLevel::Ok,
                details: vec![("Untracked files".into(), "notes.txt".into())],
                observed_keys: Default::default(),
                element_values: Default::default(),
            }),
        ))),
    });
    assert!(w.app.state.pending_widget_actions.is_empty());
    assert_eq!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .map(|toast| toast.0.as_str()),
        Some("An unrelated notice")
    );
    let settings = &mut w.app.state.settings;
    assert!(settings.custom.showing_details);
    assert!(settings.custom.action_output);
    assert_eq!(settings.dialog_title(), "Widget output");
    assert_eq!(settings.label(Control::Cancel), "Close");
    assert_eq!(
        settings.control_order().collect::<Vec<_>>(),
        vec![Control::CustomDetail(0), Control::Cancel]
    );
    assert_eq!(
        settings.label(Control::CustomDetail(0)),
        "Untracked files · notes.txt"
    );
    let cancel = settings.activate(Control::Cancel);
    w.app.handle_settings_action(cancel);

    let viewport = metrics(1000, 660, 1);
    let layout = w.app.layout_for(viewport);
    let row = layout.widget_row(Some(0)).unwrap();
    let primary = &row.cells[2];
    assert_eq!(primary.text, "Open runner terminal");
    w.app.record_painted_widget_footer(&layout);
    click(&mut w.app, viewport, primary.bounds);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a primary widget action");
    };
    assert!(matches!(request.as_ref(),
        ClientMessage::ActivateWidget { widget, action: None, revision: 1, .. }
        if widget == "widget-0"));
    w.app.workbench_response(
        id,
        operation,
        Ok(ResponsePayload::WidgetAction(WidgetActionResult::Output(
            WidgetResult {
                label: "Primary action ran".into(),
                level: StatusLevel::Ok,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: Default::default(),
            },
        ))),
    );

    w.app.activate_session(HitTarget::CustomWidget(Some(0)));
    assert!(w.app.state.settings.custom.showing_details);
    assert_eq!(w.app.state.settings.dialog_title(), "Workspace settings");
    assert!(w.commands.try_iter().all(|command| !matches!(command,
        UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::ActivateWidget { .. }))));
}

#[test]
fn closing_widget_output_restores_the_exact_footer_action_without_stealing_terminal_input() {
    let mut w = Workbench::new();
    let ws = workspace("Widget focus return");
    let workspace_id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.actions[0].action = WidgetAction::Diff;
    definition.display.elements = vec![
        WidgetElement::Button {
            action: "terminal".into()
        };
        2
    ];
    w.app.state.workbench = Some((workspace_id, state));
    let viewport = metrics(1000, 700, 1);
    let target = HitTarget::WidgetElementAction {
        widget: 0,
        element: 1,
    };
    let enter = winit::keyboard::KeyCode::Enter.into();
    let enter_key = Key::Named(NamedKey::Enter);
    w.app.activate_session(target);
    let finish = |w: &mut Workbench| {
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("expected a widget action");
        };
        w.app.workbench_response(
            workspace_id,
            operation,
            Ok(ResponsePayload::WidgetAction(WidgetActionResult::Output(
                WidgetResult {
                    label: "Checks completed".into(),
                    level: StatusLevel::Ok,
                    details: vec![("Output".into(), "Checked".into())],
                    observed_keys: Default::default(),
                    element_values: Default::default(),
                },
            ))),
        );
        assert_eq!(w.app.state.settings.dialog_title(), "Widget output");
    };
    finish(&mut w);
    w.app.key_pressed(enter, &enter_key, None, false);
    let layout = w.app.layout_for(viewport);
    let (focused, rect) = w.app.state.widget_focus_target(&layout).unwrap();
    assert_eq!(focused, target);
    assert_eq!(rect, layout.widget_row(Some(0)).unwrap().cells[1].bounds);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1000.,
        700.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(focused.1.role(), Role::Button);
    assert_eq!(
        focused.1.bounds(),
        Some(accesskit::Rect {
            x0: rect.x.into(),
            y0: rect.y.into(),
            x1: rect.right().into(),
            y1: rect.bottom().into()
        })
    );
    let overflow = daedalus_ui::layout::WorkspaceLayout {
        widget_buttons: vec![(None, rect)],
        ..Default::default()
    };
    assert_eq!(
        w.app.state.widget_focus_target(&overflow),
        Some((HitTarget::CustomWidget(None), rect))
    );
    assert!(
        w.app
            .handle_output_opener_key(Some(viewport), enter, &enter_key, true)
    );
    assert!(w.commands.try_recv().is_err());
    w.app.key_repeats.release(enter);
    assert!(
        w.app
            .handle_output_opener_key(Some(viewport), enter, &enter_key, false)
    );
    finish(&mut w);
    w.app.key_pressed(
        winit::keyboard::KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert_eq!(
        w.app
            .state
            .widget_focus_target(&w.app.layout_for(viewport))
            .unwrap()
            .0,
        target
    );
    w.app.key_pressed(
        winit::keyboard::KeyCode::Tab.into(),
        &Key::Named(NamedKey::Tab),
        None,
        false,
    );
    assert!(w.app.state.focused_output_opener.is_none());
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == pane && data == b"\t")
    );
}

#[test]
fn a_delayed_pinned_widget_output_keeps_newer_terminal_search_open() {
    let mut w = Workbench::new();
    let ws = workspace("Widget output navigation");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    state.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .display
        .primary_action = Some("terminal".into());
    w.app.state.workbench = Some((id, state));
    w.app.activate_widget(Some(0));
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected a widget action");
    };
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(
            WidgetActionResult::Output(WidgetResult {
                label: "Older result".into(),
                level: StatusLevel::Ok,
                details: vec![("Output".into(), "old result".into())],
                observed_keys: Default::default(),
                element_values: Default::default(),
            }),
        ))),
    });
    assert_eq!(
        w.app.state.search.as_ref().map(|search| search.pane_id),
        Some(pane)
    );
    assert!(!w.app.state.settings.open);
}

#[test]
fn delayed_footer_output_does_not_open_the_revised_widget() {
    let mut w = Workbench::new();
    let ws = workspace("Revised widget");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.actions[0].action = WidgetAction::Diff;
    definition.display.primary_action = Some(definition.actions[0].id.clone());
    w.app.state.workbench = Some((id, state.clone()));

    w.app.activate_widget(Some(0));
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected a footer action");
    };
    assert!(matches!(
        request.as_ref(),
        ClientMessage::ActivateWidget { revision: 1, .. }
    ));

    state.revision = 2;
    state.document.widgets[0].name = "Edited widget".into();
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation: WorkbenchOperation::Read,
        response: Box::new(Ok(ResponsePayload::Workbench(state))),
    });
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.revision, 2);

    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(
            WidgetActionResult::Output(WidgetResult {
                label: "Earlier action completed".into(),
                level: StatusLevel::Ok,
                details: vec![("Diff".into(), "notes.txt".into())],
                observed_keys: Default::default(),
                element_values: Default::default(),
            }),
        ))),
    });
    assert!(!w.app.state.settings.open);
    assert!(!w.app.state.settings.custom.action_output);
    assert!(
        matches!(&w.app.state.toast.current, Some((message, false, _))
        if message == "OK · Earlier action completed")
    );
}

#[test]
fn footer_widget_summaries_announce_severity_without_opening_a_dialog() {
    let mut w = Workbench::new();
    let ws = workspace("Widget summary");
    let id = ws.id;
    let focused = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.display.primary_action = Some(definition.actions[0].id.clone());
    w.app.state.workbench = Some((id, state));
    for (level, prefix, error) in [
        (StatusLevel::Info, "Status", false),
        (StatusLevel::Ok, "OK", false),
        (StatusLevel::Warn, "Warning", false),
        (StatusLevel::Error, "Error", true),
    ] {
        w.app.activate_widget(Some(0));
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("expected a widget action");
        };
        w.app.workbench_response(
            id,
            operation,
            Ok(ResponsePayload::WidgetAction(WidgetActionResult::Output(
                WidgetResult {
                    label: "Checks completed".into(),
                    level,
                    details: Vec::new(),
                    observed_keys: Default::default(),
                    element_values: Default::default(),
                },
            ))),
        );
        assert_eq!(w.app.state.toast.widget_level, Some(level));
        assert!(
            matches!(&w.app.state.toast.current, Some((message, is_error, _))
            if message == &format!("{prefix} · Checks completed") && *is_error == error)
        );
        assert_eq!(w.app.state.focused_pane_id(), Some(focused));
        assert!(!w.app.state.settings.open);
    }
}

#[test]
fn footer_details_open_a_report_without_invoking_the_primary_action() {
    let mut w = Workbench::new();
    let ws = workspace("Widget report");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.display.primary_action = Some(definition.actions[0].id.clone());
    w.app.state.workbench = Some((id, state));
    let result = WidgetResult {
        label: "Checks completed".into(),
        level: StatusLevel::Ok,
        details: vec![("Output".into(), "Report contents".into())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    };
    w.app.state.widget_results = vec![WidgetSnapshot {
        workbench_revision: None,
        id: "widget-0".into(),
        result: result.clone(),
    }];
    let metrics = metrics(1120, 720, 1);
    let mut controls = accessibility::TerminalControls::default();
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1120.,
        720.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (details_id, details) = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("Details for Widget 0")
        })
        .expect("widget report has a separate Details button");
    let action = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("Open runner terminal")
        })
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(action.x1 <= details.bounds().unwrap().x0);
    let (x, y) = center(layout.widget_details_rect(0).unwrap());
    assert_eq!(
        hit_test(&layout, 1, 1., 8., 16., x, y),
        HitTarget::WidgetDetails(0)
    );
    let request = ActionRequest {
        action: Action::Click,
        target_node: *details_id,
        target_tree: TreeId::ROOT,
        data: None,
    };
    let target = controls
        .action_with_layout(&w.app.state, &request, || Some(w.app.layout_for(metrics)))
        .unwrap();
    w.app.activate_session(target);
    assert_eq!(w.app.state.settings.custom.preview, Some(result));
    assert!(
        !w.commands
            .try_iter()
            .any(|command| matches!(command, UiCommand::Workbench {
        request, ..
    } if matches!(*request, ClientMessage::ActivateWidget { .. })))
    );
    w.app
        .handle_settings_action(daedalus_ui::settings::SettingsAction::Cancel);
    assert_eq!(
        w.app
            .state
            .output_focus_target(&w.app.layout_for(metrics))
            .map(|(hit, _)| hit),
        Some(target)
    );

    w.app.state.widget_results.clear();
    let updated = w.app.layout_for(metrics);
    assert!(updated.widget_details_rect(0).is_none());
    assert!(w.app.state.output_focus_target(&updated).is_none());
    assert!(
        controls
            .action_with_layout(&w.app.state, &request, || Some(updated))
            .is_none()
    );
}

#[test]
fn footer_output_is_cleared_when_the_displayed_widget_changes() {
    let mut w = Workbench::new();
    let ws = workspace("Revised widget");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    definition.actions[0].action = WidgetAction::Diff;
    definition.display.primary_action = Some(definition.actions[0].id.clone());
    w.app.state.workbench = Some((id, state.clone()));

    w.app.activate_widget(Some(0));
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected a footer action");
    };
    let output = WidgetResult {
        label: "Earlier action completed".into(),
        level: StatusLevel::Ok,
        details: vec![("Diff".into(), "notes.txt".into())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    };
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(
            WidgetActionResult::Output(output.clone()),
        ))),
    });
    assert!(w.app.state.settings.custom.action_output);

    state.revision = 2;
    state.document.name = "Edited workspace".into();
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation: WorkbenchOperation::Read,
        response: Box::new(Ok(ResponsePayload::Workbench(state.clone()))),
    });
    assert_eq!(w.app.state.settings.custom.preview, Some(output));
    assert!(w.app.state.settings.custom.action_output);

    state.revision = 3;
    state.document.widgets[0].name = "Edited widget".into();
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation: WorkbenchOperation::Read,
        response: Box::new(Ok(ResponsePayload::Workbench(state))),
    });
    assert!(w.app.state.settings.custom.showing_details);
    assert!(!w.app.state.settings.custom.action_output);
    assert!(w.app.state.settings.custom.preview.is_none());
}

#[test]
fn pending_settings_output_requires_the_same_widget_after_a_snapshot() {
    for edit_widget in [false, true] {
        let mut w = Workbench::new();
        let ws = workspace("Settings widget");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .handle_daemon_event(UiEvent::WorkbenchCapability(true));
        let mut state = widgets(&[true]);
        let definition = state.document.widgets[0].definition.as_mut().unwrap();
        definition.actions[0].action = WidgetAction::Diff;
        w.app.state.workbench = Some((id, state.clone()));
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);

        let action = w.app.state.settings.activate(Control::CustomViewAction(0));
        w.app.handle_settings_action(action);
        let UiCommand::Workbench {
            operation, request, ..
        } = w.command()
        else {
            panic!("expected a Settings action");
        };
        assert!(matches!(*request, ClientMessage::InvokeWidgetAction { .. }));

        state.revision = 2;
        if edit_widget {
            let widget = &mut state.document.widgets[0];
            widget.name = "Edited widget".into();
            widget.definition.as_mut().unwrap().actions[0].action = WidgetAction::Terminal {
                role: PaneRole::Agent,
            };
        } else {
            state.document.name = "Edited workspace".into();
        }
        let widget_name = state.document.widgets[0].name.clone();
        w.app.handle_daemon_event(UiEvent::Workbench {
            workspace_id: id,
            operation: WorkbenchOperation::Read,
            response: Box::new(Ok(ResponsePayload::Workbench(state))),
        });
        assert_eq!(w.app.state.settings.heading(), widget_name);

        let result = WidgetResult {
            label: "Earlier diff completed".into(),
            level: StatusLevel::Ok,
            details: vec![("Diff".into(), "notes.txt".into())],
            observed_keys: Default::default(),
            element_values: Default::default(),
        };
        w.app.handle_daemon_event(UiEvent::Workbench {
            workspace_id: id,
            operation,
            response: Box::new(Ok(ResponsePayload::WidgetAction(
                WidgetActionResult::Output(result.clone()),
            ))),
        });
        let editor = &w.app.state.settings.custom;
        assert!(editor.showing_details);
        assert_eq!(editor.action_output, !edit_widget);
        assert_eq!(editor.preview.as_ref(), (!edit_widget).then_some(&result));

        if edit_widget {
            w.commands.try_iter().for_each(drop);
            let action = w.app.state.settings.activate(Control::CustomViewAction(0));
            w.app.handle_settings_action(action);
            assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
                if matches!(*request, ClientMessage::InvokeWidgetAction { .. })));
        }
    }
}

#[test]
fn pointer_cannot_run_a_reordered_button_until_the_new_frame_is_painted() {
    let mut w = Workbench::new();
    let ws = workspace("Widget frame");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut state = widgets(&[true]);
    let definition = state.document.widgets[0].definition.as_mut().unwrap();
    let mut second = definition.actions[0].clone();
    second.id = "second".into();
    definition.actions.push(second);
    definition.display.elements = ["terminal", "second"]
        .map(|action| WidgetElement::Button {
            action: action.into(),
        })
        .into();
    w.app.state.workbench = Some((id, state));
    let viewport = metrics(1000, 550, 1);
    let painted = w.app.layout_for(viewport);
    let first_button = painted.widget_rows[0].cells[0].bounds;
    w.app.record_painted_widget_footer(&painted);

    let (_, state) = w.app.state.workbench.as_mut().unwrap();
    state.revision = 2;
    state.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .display
        .elements
        .swap(0, 1);

    click(&mut w.app, viewport, first_button);
    assert!(w.idle());
    let revised = w.app.layout_for(viewport);
    w.app.record_painted_widget_footer(&revised);
    click(&mut w.app, viewport, first_button);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(request.as_ref(), ClientMessage::ActivateWidget { action: Some(action), revision: 2, .. }
            if action == "second")));
}

#[test]
fn delayed_widget_output_keeps_the_current_details_view() {
    let mut w = Workbench::new();
    let ws = workspace("Delayed actions");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.state.workbench = Some((id, widgets(&[true, true])));
    let refresh = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Current details".into(),
        level: StatusLevel::Ok,
        details: vec![],
    };
    w.app.state.widget_results = [0, 1]
        .map(|index| WidgetSnapshot {
            workbench_revision: None,
            id: format!("widget-{index}"),
            result: refresh.clone(),
        })
        .to_vec();
    let output = WidgetResult {
        observed_keys: Default::default(),
        element_values: Default::default(),
        label: "Earlier action output".into(),
        level: StatusLevel::Info,
        details: vec![],
    };

    for next_widget in [1, 0] {
        w.app.open_widget_details(Some(0));
        w.commands.try_iter().for_each(drop);
        let action = w.app.state.settings.activate(Control::CustomViewAction(0));
        w.app.handle_settings_action(action);
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("expected a widget action")
        };
        if next_widget == 0 {
            let close = w.app.state.settings.activate(Control::Cancel);
            w.app.handle_settings_action(close);
        }
        w.app.open_widget_details(Some(next_widget));
        assert_eq!(
            w.app.state.settings.heading(),
            format!("Widget {next_widget}")
        );
        w.app.handle_daemon_event(UiEvent::Workbench {
            workspace_id: id,
            operation,
            response: Box::new(Ok(ResponsePayload::WidgetAction(
                WidgetActionResult::Output(output.clone()),
            ))),
        });
        assert_eq!(w.app.state.settings.custom.preview, Some(refresh.clone()));
        assert!(!w.app.state.settings.custom.action_output);
    }
}

#[test]
fn widget_footer_keeps_pinned_document_order_next_to_cargo_at_both_scales() {
    let mut w = Workbench::new();
    let mut ws = workspace("Cargo widgets");
    ws.project.tools.push("Cargo".into());
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.workbench = Some((id, widgets(&[false, true, false, true])));

    for dpi in [1, 2] {
        let metrics = metrics(1300, 760, dpi);
        let scale = metrics.scale_factor;
        let layout = w.app.layout_for(metrics);
        let footer = layout.widget_bar.unwrap();
        assert_eq!(layout.cargo_bar, Some(footer));
        assert_eq!(footer.bottom(), metrics.size.height as f32);
        assert_eq!(footer.height, CARGO_BAR_LOGICAL_HEIGHT * scale);
        assert!(
            layout
                .panes
                .iter()
                .all(|pane| pane.outer.bottom() <= footer.y)
        );
        let last_cargo = layout.cargo_buttons(scale).last().unwrap().1;
        let mut right = last_cargo.right();
        assert_eq!(
            layout
                .widget_buttons
                .iter()
                .map(|(index, _)| *index)
                .collect::<Vec<_>>(),
            [Some(1), Some(3)],
        );
        for (index, rect) in layout.widget_buttons.iter().copied() {
            assert!(rect.x >= right + 5. * scale);
            assert!(rect.bottom() <= footer.bottom());
            assert!(rect.right() <= footer.right());
            assert_eq!(rect.width, 190. * scale);
            right = rect.right();
            let (x, y) = center(rect);
            assert_eq!(
                hit_test(&layout, 1, scale, metrics.cell.0, metrics.cell.1, x, y),
                HitTarget::CustomWidget(index),
            );
        }
    }

    // The footer requires room for five footer heights, even with widgets and Cargo available.
    let too_short = w.app.layout_for(metrics(1300, 169, 2));
    assert!(too_short.widget_bar.is_none());
    assert!(too_short.cargo_bar.is_none());
    assert!(too_short.widget_buttons.is_empty());
    assert!(w.app.layout_for(metrics(1300, 170, 2)).widget_bar.is_some());
}

#[test]
fn widget_footer_ignores_inactive_unsaved_and_unpinned_definitions() {
    let mut w = Workbench::new();
    let a = workspace("Active");
    let b = workspace("Inactive");
    let (a_id, b_id) = (a.id, b.id);
    w.app.state.set_workspaces(vec![a, b]);
    w.app.state.select_workspace(a_id);
    let metrics = metrics(700, 460, 1);

    let pinned = widgets(&[true]);
    let mut unsaved = pinned.clone();
    unsaved.revision = 0;
    for (id, state) in [
        (b_id, pinned.clone()),
        (a_id, unsaved),
        (a_id, widgets(&[false])),
    ] {
        w.app.state.workbench = Some((id, state));
        let layout = w.app.layout_for(metrics);
        assert!(layout.widget_bar.is_none());
        assert!(layout.widget_buttons.is_empty());
    }
    w.app.state.workbench = Some((a_id, pinned));
    assert_eq!(w.app.layout_for(metrics).widget_buttons[0].0, Some(0));
}

#[test]
fn footer_overflow_opens_the_custom_list_and_details_actions_restore_terminal_focus() {
    let mut w = Workbench::new();
    let ws = workspace("Overflow");
    let id = ws.id;
    let agent = ws.panes[0].id;
    let runner = ws.panes[2].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.state.workbench = Some((id, widgets(&[false, true, true, true, true])));
    w.app.state.widget_results = vec![WidgetSnapshot {
        workbench_revision: None,
        id: "widget-1".into(),
        result: WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Tests ready".into(),
            level: StatusLevel::Ok,
            details: vec![("Passed".into(), "12".into())],
        },
    }];

    // A narrow footer reserves its final slot for overflow, preserving the first pinned index.
    let narrow = metrics(270, 550, 1);
    let layout = w.app.layout_for(narrow);
    assert_eq!(
        layout
            .widget_buttons
            .iter()
            .map(|(index, _)| *index)
            .collect::<Vec<_>>(),
        [Some(1), None],
    );
    let tiny = w.app.layout_for(metrics(100, 550, 1));
    assert!(tiny.widget_buttons.is_empty());
    let single_slot = w.app.layout_for(metrics(130, 550, 1));
    assert_eq!(single_slot.widget_buttons.len(), 1);
    assert_eq!(single_slot.widget_buttons[0].0, None);

    w.app.state.select_session(id, PaneRole::Agent, agent);
    click(&mut w.app, narrow, layout.widget_buttons[1].1);
    assert!(w.app.state.settings.is_custom_page());
    assert_eq!(w.app.state.settings.heading(), "Custom widgets");
    assert_eq!(w.app.state.settings.focus, Control::CustomNew);
    let cancel = w.app.state.settings.activate(Control::Cancel);
    w.app.handle_settings_action(cancel);
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));

    click(&mut w.app, narrow, layout.widget_buttons[0].1);
    w.commands.try_iter().for_each(drop);
    let settings = &w.app.state.settings;
    assert_eq!(settings.heading(), "Widget 1");
    assert_eq!(settings.focus, Control::CloseSettings);
    assert_eq!(settings.label(Control::CustomDetail(0)), "Passed · 12");

    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree(&w.app.state, 270., 550., 1., &mut controls);
    let node = |name| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name))
            .unwrap()
    };
    assert_eq!(node("Close").0, tree.focus);
    let reading = tree
        .nodes
        .iter()
        .find(|(_, node)| node.value() == Some("Passed · 12"))
        .unwrap();
    assert_eq!(reading.1.role(), Role::Label);
    assert!(!reading.1.is_disabled());
    let (target_node, action_node) = node("Open runner terminal");
    assert_eq!(action_node.role(), Role::Button);
    assert!(action_node.supports_action(Action::Click));
    let rect = settings
        .controls(settings.modal_rect(270., 550., 1.))
        .find(|(control, _)| *control == Control::CustomViewAction(0))
        .unwrap()
        .1;
    let bounds = action_node.bounds().unwrap();
    assert_eq!(
        (bounds.x0, bounds.y0, bounds.x1, bounds.y1),
        (
            f64::from(rect.x),
            f64::from(rect.y),
            f64::from(rect.right()),
            f64::from(rect.bottom())
        )
    );

    let request = |action| ActionRequest {
        action,
        target_node: *target_node,
        target_tree: TreeId::ROOT,
        data: None,
    };
    let focus = accessibility::settings_action(&mut w.app.state, &request(Action::Focus)).unwrap();
    w.app.handle_settings_action(focus);
    assert_eq!(w.app.state.settings.focus, Control::CustomViewAction(0));
    let action = accessibility::settings_action(&mut w.app.state, &request(Action::Click)).unwrap();
    w.app.handle_settings_action(action);
    let UiCommand::Workbench {
        workspace_id,
        operation,
        request,
    } = w.command()
    else {
        panic!("expected a widget action")
    };
    assert_eq!(workspace_id, id);
    assert!(
        matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { widget, action, .. }
            if widget == "widget-1" && action == "terminal")
    );
    w.app.open_widget_details(Some(2));
    w.commands.try_iter().for_each(drop);
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
            runner,
        )))),
    });
    assert!(w.app.state.settings.open);
    assert_eq!(w.app.state.settings.heading(), "Widget 2");
    assert_eq!(w.app.state.focused_pane_id(), Some(agent));

    let action = w.app.state.settings.activate(Control::CustomViewAction(0));
    w.app.handle_settings_action(action);
    let UiCommand::Workbench {
        workspace_id,
        operation,
        request,
    } = w.command()
    else {
        panic!("expected the current widget action");
    };
    assert_eq!(workspace_id, id);
    assert!(
        matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { widget, .. }
        if widget == "widget-2")
    );
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(WidgetActionResult::Pane(
            runner,
        )))),
    });
    assert!(!w.app.state.settings.open);
    assert_eq!(w.app.state.focused_pane_id(), Some(runner));
    w.app.key_pressed(
        winit::keyboard::KeyCode::Tab.into(),
        &Key::Named(NamedKey::Tab),
        None,
        false,
    );
    assert!(matches!(w.command(), UiCommand::SendInput { pane_id, data }
            if pane_id == runner && data == b"\t"));
}

#[test]
fn settings_keyboard_follows_the_widget_action_when_its_ordinal_changes() {
    for changed in [false, true] {
        let mut w = Workbench::new();
        let ws = workspace("Widget action focus");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .handle_daemon_event(UiEvent::WorkbenchCapability(true));
        let mut first = widgets(&[true]);
        first.document.widgets[0]
            .definition
            .as_mut()
            .unwrap()
            .actions
            .push(NamedAction {
                id: "service".into(),
                label: "Open service terminal".into(),
                action: WidgetAction::Terminal {
                    role: PaneRole::Service,
                },
            });
        w.app.state.workbench = Some((id, first.clone()));
        w.app.open_widget_details(Some(0));
        w.app.state.settings.set_focus(Control::CustomViewAction(0));
        w.commands.try_iter().for_each(drop);

        let mut next = first;
        next.revision += 1;
        let actions = &mut next.document.widgets[0]
            .definition
            .as_mut()
            .unwrap()
            .actions;
        actions.swap(0, 1);
        if changed {
            actions[1].action = WidgetAction::Diff;
        }
        w.app.workbench_response(
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(next)),
        );
        w.commands.try_iter().for_each(drop);
        if changed {
            assert_eq!(w.app.state.settings.focus, Control::CustomRefresh);
        } else {
            w.app.key_pressed(
                winit::keyboard::KeyCode::Enter.into(),
                &Key::Named(NamedKey::Enter),
                None,
                false,
            );
            assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
                if matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { action, .. } if action == "terminal")));
        }
    }
}

#[test]
fn settings_accessibility_does_not_retarget_a_reordered_widget_action() {
    let mut w = Workbench::new();
    let ws = workspace("Settings action identity");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    let mut first = widgets(&[true]);
    first.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .actions
        .push(NamedAction {
            id: "service".into(),
            label: "Open service terminal".into(),
            action: WidgetAction::Terminal {
                role: PaneRole::Service,
            },
        });
    w.app.state.workbench = Some((id, first.clone()));
    w.app.open_widget_details(Some(0));
    w.commands.try_iter().for_each(drop);
    let mut controls = accessibility::TerminalControls::default();
    let draw = |state: &daedalus_ui::state::AppState,
                controls: &mut accessibility::TerminalControls| {
        accessibility::workbench_tree(state, 960., 640., 1., controls)
    };
    let find_click = |tree: accesskit::TreeUpdate| {
        let (target_node, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Open runner terminal"))
            .expect("visible runner action");
        ActionRequest {
            target_node: *target_node,
            target_tree: TreeId::ROOT,
            action: Action::Click,
            data: None,
        }
    };
    let before = find_click(draw(&w.app.state, &mut controls));
    let mut next = first;
    next.revision += 1;
    next.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .actions
        .swap(0, 1);
    w.app.workbench_response(
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(next)),
    );
    w.commands.try_iter().for_each(drop);

    assert!(accessibility::settings_action(&mut w.app.state, &before).is_none());
    let current = find_click(draw(&w.app.state, &mut controls));
    let action = accessibility::settings_action(&mut w.app.state, &current).unwrap();
    w.app.handle_settings_action(action);
    assert!(matches!(w.command(), UiCommand::Workbench { request, .. }
        if matches!(request.as_ref(), ClientMessage::InvokeWidgetAction { action, .. } if action == "terminal")));
    let tree = draw(&w.app.state, &mut controls);
    let runner = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Open runner terminal"))
        .unwrap();
    assert!(runner.1.is_disabled());
    assert!(!runner.1.supports_action(Action::Click));
    let pending_click = ActionRequest {
        target_node: runner.0,
        ..current
    };
    assert!(accessibility::settings_action(&mut w.app.state, &pending_click).is_none());
    let control = w.app.state.settings.focus;
    let viewport = metrics(960, 640, 1);
    let modal = w.app.state.settings.modal_rect(960., 640., 1.);
    let button = w
        .app
        .state
        .settings
        .layout(modal, 1.)
        .controls
        .into_iter()
        .find(|(candidate, _)| *candidate == control)
        .unwrap()
        .1;
    let revision = w.app.state.settings.revision();
    w.app.state.settings.error = Some("Widget report refresh failed".into());
    click(&mut w.app, viewport, button);
    w.app.settings_key(&Key::Named(NamedKey::Enter));
    assert_eq!(
        w.app.state.settings.error.as_deref(),
        Some("Widget report refresh failed")
    );
    assert_eq!(w.app.state.settings.revision(), revision);
    assert!(w.commands.try_recv().is_err());
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("Refresh widget") && node.supports_action(Action::Click)
    }));
}
