use super::*;
use accesskit::{Action, ActionRequest, Role, TreeId};
use daedalus_proto::workbench::{
    NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetElement, WidgetInstance,
    WidgetResult, WidgetSnapshot, WorkbenchState, WorkspaceDocument,
};
use daedalus_proto::{ClientMessage, ResponsePayload, StatusLevel};
use daedalus_ui::layout::{CARGO_BAR_LOGICAL_HEIGHT, HitTarget, Rect, hit_test};
use daedalus_ui::settings::Control;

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
    let original_runner = ws.panes[2].id;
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
    click(&mut w.app, viewport, layout.widget_buttons[0].1);

    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree(&w.app.state, 700., 460., 1., &mut controls);
    let (target_node, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Open runner terminal"))
        .unwrap();
    let target = controls
        .action(
            &w.app.state,
            &ActionRequest {
                target_node: *target_node,
                target_tree: TreeId::ROOT,
                action: Action::Click,
                data: None,
            },
        )
        .unwrap();
    w.app.activate_session(target);

    for index in 0..2 {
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
        if index == 0 {
            assert!(w.app.state.panes.contains_key(&runner.id));
            assert_eq!(
                w.app.state.pane_id_for_role(PaneRole::Runner),
                Some(original_runner)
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
        id: "widget-0".into(),
        result: WidgetResult {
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

    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(Ok(ResponsePayload::WidgetAction(
            WidgetActionResult::Output(WidgetResult {
                label: "Untracked files".into(),
                level: StatusLevel::Ok,
                details: vec![("Untracked files".into(), "notes.txt".into())],
                element_values: Default::default(),
            }),
        ))),
    });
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

    w.app.activate_session(HitTarget::CustomWidget(Some(0)));
    assert!(w.app.state.settings.custom.showing_details);
    assert_eq!(w.app.state.settings.dialog_title(), "Workspace settings");
    assert!(w.commands.try_iter().all(|command| !matches!(command,
        UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::ActivateWidget { .. }))));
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
                element_values: Default::default(),
            }),
        ))),
    });
    assert!(!w.app.state.settings.open);
    assert!(!w.app.state.settings.custom.action_output);
    assert!(matches!(&w.app.state.toast, Some((message, false, _))
        if message == "Earlier action completed"));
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
        element_values: Default::default(),
        label: "Current details".into(),
        level: StatusLevel::Ok,
        details: vec![],
    };
    w.app.state.widget_results = [0, 1]
        .map(|index| WidgetSnapshot {
            id: format!("widget-{index}"),
            result: refresh.clone(),
        })
        .to_vec();
    let output = WidgetResult {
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
        id: "widget-1".into(),
        result: WidgetResult {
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
    assert_eq!(settings.focus, Control::CustomRefresh);
    assert_eq!(settings.label(Control::CustomDetail(0)), "Passed · 12");

    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree(&w.app.state, 270., 550., 1., &mut controls);
    let node = |name| {
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name))
            .unwrap()
    };
    assert_eq!(node("Refresh widget").0, tree.focus);
    assert_eq!(node("Passed · 12").1.role(), Role::Button);
    assert!(node("Passed · 12").1.is_disabled());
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
}
