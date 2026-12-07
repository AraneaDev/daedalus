use super::*;

#[test]
fn widget_source_preview_and_reorder_keeps_the_selected_input_and_element() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{WidgetElement, WidgetResult, WidgetSource},
    };
    let workspace = workspace("Source preview");
    let id = workspace.id;
    let mut w = modern_client(workspace);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomNew);
    apply_control(&mut w, Control::CustomElements);
    let tree =
        accessibility::workbench_tree(&w.app.state, 1440., 900., 1., &mut Default::default());
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == accesskit::Role::Label
                && node.value() == Some("No preview yet."))
    );
    apply_control(&mut w, Control::CustomEditorDefinition);
    apply_control(&mut w, Control::CustomCommandSource);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Build health");
    w.app
        .state
        .settings
        .set_value(Control::CustomExecutable, "fixture-check");
    w.app
        .state
        .settings
        .set_value(Control::CustomArguments, r#"["one argument"]"#);
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("typed preview request");
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("widget preview");
    };
    let WidgetSource::Command { command, .. } = &definition.sources[0].source else {
        panic!("command source");
    };
    assert_eq!(command.argv, ["fixture-check", "one argument"]);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            label: "Checks passing".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
            element_values: Default::default(),
            observed_keys: [("main".into(), vec!["exit_code".into(), "json.ready".into()])].into(),
        })),
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomObservedKey(1)),
        "Use for bar · main:json.ready"
    );
    apply_control(&mut w, Control::CustomObservedKey(1));
    assert_eq!(
        w.app.state.settings.value(Control::CustomSummary),
        Some("main:json.ready")
    );
    assert!(w.app.state.settings.custom.preview_stale);

    apply_control(&mut w, Control::CustomPublishedSource);
    w.app
        .state
        .settings
        .set_value(Control::CustomPublish, "ci.health");
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("typed preview request");
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("widget preview");
    };
    assert_eq!(
        definition.sources[0].source,
        WidgetSource::Published {
            key: "ci.health".into()
        }
    );
    daemon_workbench_reply(&mut w, id, operation, Err("Preview failed".into()));
    assert_eq!(
        w.app.state.settings.value(Control::CustomPublish),
        Some("ci.health")
    );

    apply_control(&mut w, Control::CustomElements);
    apply_control(&mut w, Control::CustomElementAddLabel);
    apply_control(&mut w, Control::CustomElementAddStatus);
    apply_control(&mut w, Control::CustomElementEarlier);
    let widget = w
        .app
        .state
        .settings
        .custom
        .draft
        .as_ref()
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(
        widget.definition.unwrap().display.elements[0],
        WidgetElement::Status
    );
    assert_eq!(
        w.app.state.settings.label(Control::CustomElementPosition),
        "Status · 1 of 2"
    );
}

#[test]
fn late_widget_test_cannot_populate_the_next_draft() {
    use daedalus_proto::{StatusLevel, workbench::WidgetResult};

    let ws = workspace("Preview isolation");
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
    let start_test = |w: &mut Workbench, name| {
        apply_control(w, Control::CustomNew);
        w.app.state.settings.set_value(Control::CustomName, name);
        apply_control(w, Control::CustomPreview);
        let UiCommand::Workbench { operation, .. } = w.command() else {
            panic!("widget test request");
        };
        operation
    };
    let result = |label: &str| {
        Ok(ResponsePayload::WidgetResult(WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: label.into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
        }))
    };
    let first = start_test(&mut w, "First");
    apply_control(&mut w, Control::CustomBack);
    apply_control(&mut w, Control::CustomDiscardDraft);
    let second = start_test(&mut w, "Second");
    daemon_workbench_reply(&mut w, id, first.clone(), result("First result"));
    assert!(w.app.state.settings.custom.preview.is_none());
    daemon_workbench_reply(&mut w, id, first, Err("Old error".into()));
    assert!(w.app.state.settings.error.is_none());
    daemon_workbench_reply(&mut w, id, second, result("Second result"));
    assert_eq!(
        w.app.state.settings.custom.preview.as_ref().unwrap().label,
        "Second result"
    );
    apply_control(&mut w, Control::CustomPreview);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected repeat preview");
    };
    w.app
        .state
        .settings
        .set_value(Control::CustomExecutable, "cargo");
    daemon_workbench_reply(&mut w, id, operation, result("Old draft definition"));
    assert!(w.app.state.settings.custom.preview.is_none());
}

fn save_runner_label(w: &mut Workbench, label: &str) {
    apply_control(w, Control::WidgetsPage);
    w.app.state.settings.set_value(Control::RunnerLabel, label);
    apply_control(w, Control::Save);
}

fn next_pane_save(
    w: &Workbench,
) -> (
    WorkspaceId,
    WorkbenchOperation,
    u64,
    daedalus_proto::workbench::WorkspaceDocument,
) {
    match w.command() {
        UiCommand::Workbench {
            workspace_id,
            operation: operation @ WorkbenchOperation::PaneWidgets(_),
            request,
        } => {
            let ClientMessage::UpdateWorkbench {
                revision, document, ..
            } = *request
            else {
                panic!("expected a pane widget document update");
            };
            (workspace_id, operation, revision, document)
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn modern_pane_widget_changes_wait_for_the_daemon() {
    let ws = workspace("Modern widgets");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);

    save_runner_label(&mut w, "New runner");
    let (target, operation, revision, document) = next_pane_save(&w);
    assert_eq!((target, revision), (id, 1));
    assert!(w.app.state.settings.is_saving());
    assert!(!w.app.state.settings.widgets_saved());
    assert!(!w.app.widget_directory.exists());
    assert!(!w.app.state.workspace_widgets.contains_key(&id));

    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    assert!(!w.app.state.settings.widgets_saved());
    assert!(w.app.state.settings.is_saving());
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(w.app.state.settings.widgets_saved());
    assert!(!w.app.state.settings.is_saving());
    assert!(!w.app.widget_directory.exists());
    assert_eq!(
        w.app.state.workspace_widgets[&id].runner.label.as_deref(),
        Some("New runner")
    );
}

#[test]
fn decompose_widget_save_preserves_an_independent_service_change() {
    let ws = workspace("Two roles");
    let id = ws.id;
    let mut w = modern_client(ws);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot_with_runner_label(
            1, "Before",
        ))),
    );
    apply_control(&mut w, Control::WidgetsPage);
    w.app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Draft runner");

    let mut watched = snapshot_with_runner_label(2, "Before");
    watched
        .document
        .pane_widgets
        .as_mut()
        .unwrap()
        .service
        .label = Some("Saved service".into());
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(watched)),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::Save);
    let (_, _, revision, document) = next_pane_save(&w);
    assert_eq!(revision, 2);
    let widgets = document.pane_widgets.unwrap();
    assert_eq!(widgets.service.label.as_deref(), Some("Saved service"));
    assert_eq!(widgets.runner.label.as_deref(), Some("Draft runner"));
}

#[test]
fn stale_pane_save_preserves_the_draft_and_requires_review_before_retry() {
    let ws = workspace("Two clients");
    let id = ws.id;
    let mut first = modern_client(ws.clone());
    let mut second = modern_client(ws);
    for client in [&mut first, &mut second] {
        daemon_workbench_reply(
            client,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(snapshot_with_runner_label(
                1, "Original",
            ))),
        );
        client.commands.try_iter().for_each(drop);
    }
    save_runner_label(&mut first, "First");
    save_runner_label(&mut second, "Second");
    let (_, first_operation, revision, document) = next_pane_save(&first);
    assert_eq!(revision, 1);
    let (_, stale_operation, revision, _) = next_pane_save(&second);
    assert_eq!(revision, 1);

    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut first,
        id,
        first_operation,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    daemon_workbench_reply(
        &mut second,
        id,
        stale_operation,
        Ok(ResponsePayload::WorkbenchConflict(accepted)),
    );
    assert!(!second.app.state.settings.widgets_saved());
    assert!(!second.app.state.settings.is_saving());
    assert!(
        second
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("changed")
    );
    assert_eq!(
        second.app.state.workspace_widgets[&id]
            .runner
            .label
            .as_deref(),
        Some("First")
    );
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("Second")
    );
    assert!(!second.app.widget_directory.exists());

    // Ignore refresh requests emitted while reconciling the conflict.
    second.commands.try_iter().for_each(drop);
    apply_control(&mut second, Control::Save);
    assert!(second.idle());
    assert!(
        second
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Runner widget settings changed")
    );
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("Second")
    );

    apply_control(&mut second, Control::Cancel);
    second.app.open_workspace_settings();
    second.commands.try_iter().for_each(drop);
    apply_control(&mut second, Control::WidgetsPage);
    assert_eq!(
        second.app.state.settings.value(Control::RunnerLabel),
        Some("First")
    );
    save_runner_label(&mut second, "Second");
    let (_, retry, revision, document) = next_pane_save(&second);
    assert_eq!(revision, 2);
    let accepted = WorkbenchState {
        revision: 3,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut second,
        id,
        retry,
        Ok(ResponsePayload::Workbench(accepted.clone())),
    );
    daemon_workbench_reply(
        &mut first,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(second.app.state.settings.widgets_saved());
    for client in [&first, &second] {
        assert_eq!(
            client.app.state.workspace_widgets[&id]
                .runner
                .label
                .as_deref(),
            Some("Second")
        );
        assert_eq!(
            client.app.state.settings.value(Control::RunnerLabel),
            Some("Second")
        );
    }
}

#[test]
fn failed_pane_widget_requests_and_disconnection_keep_the_draft() {
    let ws = workspace("Offline widgets");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    save_runner_label(&mut w, "Draft");
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("loading")
    );
    assert!(w.idle());

    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    w.commands.try_iter().for_each(drop);
    save_runner_label(&mut w, "Draft");
    let (_, operation, _, _) = next_pane_save(&w);
    daemon_workbench_reply(&mut w, id, operation, Err("disk full".into()));
    assert_eq!(w.app.state.settings.error.as_deref(), Some("disk full"));
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Draft")
    );

    apply_control(&mut w, Control::Save);
    let (_, interrupted, _, document) = next_pane_save(&w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.settings.is_saving());
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Connection lost")
    );
    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        interrupted,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(!w.app.state.settings.widgets_saved());
    assert!(!w.app.state.workspace_widgets.contains_key(&id));

    apply_control(&mut w, Control::Save);
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Reconnect")
    );
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Draft")
    );
    assert!(!w.app.widget_directory.exists());
    assert!(w.idle());
}

#[test]
fn pane_widgets_migrate_once_and_an_import_can_restore_inherited_defaults() {
    let ws = workspace("Widget migration");
    let id = ws.id;
    let mut w = modern_client(ws);
    let mut legacy = WorkspaceWidgets::default();
    legacy.runner.label = Some("Legacy".into());
    workspace_widgets::save(&w.app.widget_directory, id, &legacy).unwrap();
    w.app.state.workspace_widgets.insert(id, legacy.clone());
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);

    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(0))),
    );
    let UiCommand::Workbench {
        operation: WorkbenchOperation::Migration,
        request,
        ..
    } = w.command()
    else {
        panic!("expected the legacy widget seed");
    };
    let ClientMessage::SeedLegacyWorkbench { document, .. } = *request else {
        panic!("expected a legacy workbench document");
    };
    assert_eq!(document.pane_widgets, Some(legacy.clone()));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(0))),
    );
    assert!(w.idle());

    let accepted = WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Migration,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    apply_control(&mut w, Control::WidgetsPage);
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("Legacy")
    );
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Import,
        Ok(ResponsePayload::Workbench(workbench_snapshot(2))),
    );
    assert!(!w.app.state.workspace_widgets.contains_key(&id));
    assert_eq!(w.app.state.settings.value(Control::RunnerLabel), Some(""));
    assert_eq!(
        workspace_widgets::load(&w.app.widget_directory, id).unwrap(),
        Some(legacy)
    );
}

#[test]
fn same_folder_workspaces_keep_separate_confirmed_runners() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let a = workspace("First");
    let mut b = workspace("Second");
    b.root_dir.clone_from(&a.root_dir);
    let (a_id, b_id) = (a.id, b.id);
    w.app.state.set_workspaces(vec![a, b]);
    w.app.state.daemon_features.workbench = true;
    for (id, name, executable, revision) in [
        (a_id, "First runner", "first", 1),
        (b_id, "Second runner", "second", 1),
        (a_id, "New first", "first-updated", 2),
    ] {
        w.app.state.select_workspace(id);
        let mut state = workbench_snapshot(revision);
        let mut runner = runner_entry(name);
        runner.argv = vec![executable.into()];
        state.document.assignments = vec![runner];
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(state)),
        );
    }
    w.commands.try_iter().for_each(drop);
    for (id, executable) in [(b_id, "second"), (a_id, "first-updated")] {
        w.app.state.select_workspace(id);
        w.app.handle_ui_action(UiAction::RunTests);
        assert!(
            matches!(w.command(), UiCommand::LaunchAssignment { workspace_id, assignment, .. }
                if workspace_id == id && assignment.argv == [executable])
        );
    }
}

#[test]
fn unrelated_workbench_save_preserves_the_widget_draft() {
    let mut w = Workbench::new();
    let ws = workspace("Draft");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.daemon_features.workbench = true;
    w.app.open_workspace_settings();
    w.app.workbench_response(
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(workbench_snapshot(1))),
    );
    let settings = &mut w.app.state.settings;
    settings.activate(Control::CustomWidgetsPage);
    settings.activate(Control::CustomNew);
    settings.set_value(Control::CustomName, "Uncommitted widget");
    settings.set_value(Control::CustomExecutable, "true");
    w.commands.try_iter().for_each(drop);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (layout_save, _, layout_ack) = next_layout_save(&w, id);
    for (operation, snapshot) in [
        (layout_save, layout_ack),
        (WorkbenchOperation::Migration, workbench_snapshot(3)),
    ] {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::Workbench(snapshot)),
        );
        assert_eq!(
            w.app.state.settings.value(Control::CustomName),
            Some("Uncommitted widget")
        );
    }
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomSave);
    let UiCommand::Workbench {
        operation:
            operation @ WorkbenchOperation::WidgetMutation {
                save_draft: Some(_),
                ..
            },
        request,
        ..
    } = w.command()
    else {
        panic!("expected widget edit");
    };
    let ClientMessage::UpdateWorkbench {
        revision: 3,
        document,
        ..
    } = *request
    else {
        panic!("expected edit based on the latest unrelated save");
    };
    let accepted = WorkbenchState {
        revision: 4,
        document,
        repo_baseline: None,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(accepted)),
    );
    assert!(w.app.state.settings.custom.draft.is_none());
}

#[test]
fn legacy_widget_settings_merge_other_clients_changes_and_reject_overlaps() {
    let ws = workspace("Two local clients");
    let id = ws.id;
    let mut first = Workbench::new();
    let mut second = Workbench::new();
    second.app.widget_directory = first.app.widget_directory.clone();
    let mut original = WorkspaceWidgets {
        service_enabled: Some(true),
        runner_enabled: Some(true),
        ..Default::default()
    };
    original.runner.label = Some("Original".into());
    workspace_widgets::save(&first.app.widget_directory, id, &original).unwrap();
    for client in [&mut first, &mut second] {
        client.app.state.set_workspaces(vec![ws.clone()]);
        client.app.open_workspace_settings();
        apply_control(client, Control::WidgetsPage);
        assert_eq!(client.app.state.settings.widgets, original);
    }
    first
        .app
        .state
        .settings
        .set_value(Control::ServiceLabel, "Saved service");
    second
        .app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Saved runner");
    apply_control(&mut first, Control::Save);
    apply_control(&mut second, Control::Save);
    let saved = workspace_widgets::load(&first.app.widget_directory, id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.service.label.as_deref(), Some("Saved service"));
    assert_eq!(saved.runner.label.as_deref(), Some("Saved runner"));

    first
        .app
        .state
        .settings
        .set_value(Control::RunnerLabel, "Stale runner");
    apply_control(&mut first, Control::Save);
    assert!(
        first
            .app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("Runner widget settings changed")
    );
    assert_eq!(
        first.app.state.settings.value(Control::RunnerLabel),
        Some("Stale runner")
    );
    assert_eq!(
        workspace_widgets::load(&first.app.widget_directory, id).unwrap(),
        Some(saved)
    );
}
