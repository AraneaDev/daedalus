use super::*;

fn template_fixture(id: &str) -> daedalus_proto::workbench::WidgetTemplate {
    daedalus_proto::workbench::WidgetTemplate {
        id: id.into(),
        name: id.into(),
        definition: Default::default(),
    }
}

fn open_template_import(w: &mut Workbench) {
    apply_control(w, Control::CustomWidgetsPage);
    apply_control(w, Control::CustomSharing);
    let path = w.root.path().join("import.toml");
    std::fs::write(&path, "template file").unwrap();
    w.app
        .state
        .settings
        .set_value(Control::CustomPath, &path.to_string_lossy());
}

#[test]
fn template_decode_cannot_write_into_a_reopened_settings_visit() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Template visit");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![template_fixture("built-in")],
        })),
    );
    open_template_import(&mut w);
    apply_control(&mut w, Control::CustomImportTemplate);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected template decode");
    };
    assert!(matches!(
        *request,
        ClientMessage::DecodeWidgetTemplate { .. }
    ));
    apply_control(&mut w, Control::Cancel);
    w.app.open_workspace_settings();
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::WidgetsPage);
    w.app
        .state
        .settings
        .set_value(Control::RunnerLabel, "New Settings visit");
    assert!(w.app.state.settings.open);
    daemon_workbench_reply(
        &mut w,
        id,
        operation.clone(),
        Ok(ResponsePayload::WidgetTemplate(template_fixture(
            "old import",
        ))),
    );
    assert!(w.idle(), "a dismissed import queued a library write");
    assert!(w.app.state.settings.error.is_none());
    daemon_workbench_reply(&mut w, id, operation, Err("old decode failed".into()));
    assert!(w.app.state.settings.error.is_none());
    assert_eq!(
        w.app.state.settings.value(Control::RunnerLabel),
        Some("New Settings visit")
    );
}

#[test]
fn template_import_requires_a_loaded_library_even_at_revision_zero() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Template library loading");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    open_template_import(&mut w);
    assert!(!w.app.state.settings.enabled(Control::CustomImportTemplate));
    apply_control(&mut w, Control::CustomImportTemplate);
    assert!(w.idle());

    let built_in = template_fixture("built-in");
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![built_in.clone()],
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomImportTemplate));
    apply_control(&mut w, Control::CustomImportTemplate);
    let UiCommand::Workbench { operation, .. } = w.command() else {
        panic!("expected template decode");
    };
    assert!(!w.app.state.settings.enabled(Control::CustomImportTemplate));
    let imported = template_fixture("imported");
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetTemplate(imported.clone())),
    );
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected template import commit");
    };
    let ClientMessage::UpdateWidgetTemplates {
        revision,
        templates,
    } = *request
    else {
        panic!("expected library update");
    };
    assert_eq!(revision, 0);
    assert_eq!(templates, vec![built_in, imported]);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates,
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomImportTemplate));
}

#[test]
fn saving_a_template_preserves_the_loaded_revision_zero_library() {
    use daedalus_proto::workbench::WidgetLibrary;
    let ws = workspace("Save a template");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let mut snapshot = workbench_snapshot(1);
    snapshot.document.widgets.push(timed_widget("Timer"));
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(snapshot)),
    );
    assert!(matches!(
        w.command(),
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::GetWidgetResults { .. })
    ));
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomEdit);
    assert!(w.app.state.settings.custom.draft.is_some());
    assert!(!w.app.state.settings.enabled(Control::CustomSaveTemplate));
    apply_control(&mut w, Control::CustomSaveTemplate);
    assert!(w.idle());

    let built_in = template_fixture("built-in");
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 0,
            templates: vec![built_in.clone()],
        })),
    );
    assert!(w.app.state.settings.enabled(Control::CustomSaveTemplate));
    apply_control(&mut w, Control::CustomSaveTemplate);
    let UiCommand::Workbench { request, .. } = w.command() else {
        panic!("expected a template library update");
    };
    let ClientMessage::UpdateWidgetTemplates {
        revision,
        templates,
    } = *request
    else {
        panic!("expected a template library update");
    };
    assert_eq!(revision, 0);
    assert_eq!(templates.len(), 2);
    assert_eq!(templates[0], built_in);
    assert_eq!(templates[1].name, "Timer");
}

#[test]
fn settings_precision_wheel_moves_the_same_number_of_rows_at_each_scale() {
    use daedalus_ui::settings::DiagnosticSection;
    use winit::{dpi::PhysicalPosition, event::MouseScrollDelta};

    for scale in [1, 2] {
        let mut w = modern_client(workspace("Scrollable settings"));
        let scale_factor = scale as f32;
        let size = (900 * scale, 420 * scale);
        let metrics = ViewportMetrics {
            size: size.into(),
            scale_factor,
            cell: (8. * scale_factor, 16. * scale_factor),
        };
        let settings = &mut w.app.state.settings;
        settings.activate(Control::DiagnosticsPage);
        settings.set_diagnostics([(
            DiagnosticSection::Workspace,
            (0..100).map(|row| format!("Reading {row}")).collect(),
        )]);
        let scroll = |app: &DaedalusApp| {
            let settings = &app.state.settings;
            let modal = settings.modal_rect(size.0 as f32, size.1 as f32, scale_factor);
            settings.layout(modal, scale_factor).scrollbar.unwrap().1.y
        };
        let first = scroll(&w.app);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1.));
        let next = scroll(&w.app);
        assert!(next > first);
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., 1.));
        assert_eq!(scroll(&w.app), first);
        for expected in [first, next] {
            w.app.scroll_at(
                Some(metrics),
                MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., -15. * f64::from(scale))),
            );
            assert_eq!(scroll(&w.app), expected, "scale {scale}");
        }
    }
}
