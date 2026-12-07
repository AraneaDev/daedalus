use super::*;

#[test]
fn sharing_conflicts_take_both_choices_and_export_paths_stay_with_the_request() {
    let ws = workspace("Share");
    let id = ws.id;
    let mut w = modern_client(ws);
    let state = workbench_snapshot(5);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(state.clone())),
    );
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);

    // Empty source path errors before asking a daemon, and a repo preview can proceed.
    apply_control(&mut w, Control::CustomImport);
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("TOML")
    );
    assert!(w.idle());
    apply_control(&mut w, Control::CustomRepo);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected repo review");
    };
    assert!(matches!(
        *request,
        ClientMessage::PreviewWorkspaceImport { linked: true, .. }
    ));
    let mut incoming = state.document.clone();
    incoming.name = "Incoming".into();
    incoming.layout.split_view = !incoming.layout.split_view;
    incoming.assignments.push(runner_entry("Imported task"));
    let preview = WorkspaceImportPreview {
        workspace_id: id,
        revision: 5,
        current: state.document.clone(),
        incoming: incoming.clone(),
        proposed: incoming,
        conflicts: vec![
            MergeConflict {
                path: "name".into(),
                base: None,
                local: Some("Local".into()),
                incoming: Some("Incoming".into()),
            },
            MergeConflict {
                path: "layout".into(),
                base: None,
                local: Some("Split".into()),
                incoming: None,
            },
        ],
        linked: true,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(preview.clone())),
    );
    assert!(
        w.app
            .state
            .settings
            .custom
            .preview
            .as_ref()
            .unwrap()
            .details
            .iter()
            .any(|(label, _)| label == "Layout")
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomResolve)
            .contains("Local")
    );
    apply_control(&mut w, Control::CustomResolve);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected updated review");
    };
    assert!(
        matches!(*request, ClientMessage::ResolveWorkspaceImport { revision: 5, resolutions, .. }
        if resolutions.get("name") == Some(&ConflictChoice::Local))
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    let mut review = preview.clone();
    review.conflicts.remove(0);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(review.clone())),
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomResolveIncoming)
            .contains("Remove")
    );
    apply_control(&mut w, Control::CustomResolveIncoming);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected completed review");
    };
    assert!(
        matches!(*request, ClientMessage::ResolveWorkspaceImport { resolutions, .. }
        if resolutions.get("layout") == Some(&ConflictChoice::Incoming))
    );
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(w.idle());
    review.conflicts.clear();
    review.proposed.assignments = (0..7)
        .map(|index| runner_entry(&format!("Assignment {index}")))
        .collect();
    review
        .proposed
        .widgets
        .push(timed_widget("Reviewed command"));
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(review)),
    );
    let settings = &w.app.state.settings;
    assert!(settings.control_order().any(|control| {
        matches!(control, Control::CustomDetail(_))
            && settings.label(control).contains("Reviewed command")
    }));
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(
        matches!(w.command(), UiCommand::Workbench { operation: WorkbenchOperation::Import, request, .. }
        if matches!(request.as_ref(), ClientMessage::ApplyWorkspaceImport { resolutions, .. }
            if resolutions.get("name") == Some(&ConflictChoice::Local)
                && resolutions.get("layout") == Some(&ConflictChoice::Incoming)))
    );
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Import,
        Ok(ResponsePayload::Workbench(state)),
    );
    assert!(w.app.state.settings.custom.sharing.import.is_none());
    w.commands.try_iter().for_each(drop);
    let mut exports = Vec::new();
    for file in ["first.toml", "second.toml"] {
        let path = w.root.path().join(file);
        w.app
            .state
            .settings
            .set_value(Control::CustomPath, path.to_str().unwrap());
        apply_control(&mut w, Control::CustomExport);
        let UiCommand::Workbench {
            operation, request, ..
        } = w.command()
        else {
            panic!("expected export")
        };
        assert!(
            matches!(*request, ClientMessage::ExportWorkspace { workspace_id } if workspace_id == id)
        );
        assert_eq!(operation, WorkbenchOperation::Export(path.clone()));
        exports.push((operation, path, file));
    }
    for (operation, path, file) in exports.into_iter().rev() {
        daemon_workbench_reply(
            &mut w,
            id,
            operation,
            Ok(ResponsePayload::WorkbenchToml(file.into())),
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), file);
    }
}

#[test]
fn late_import_creation_registers_without_closing_newer_settings() {
    use daedalus_proto::workbench::WorkspaceCreationPreview;

    let origin = workspace("Origin");
    let origin_id = origin.id;
    let other = workspace("Other");
    let other_id = other.id;
    let mut w = modern_client(origin.clone());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![origin, other]));
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);
    w.commands.try_iter().for_each(drop);
    w.app.state.settings.custom.sharing.creation = Some(WorkspaceCreationPreview {
        root_dir: w.root.path().join("imported"),
        incoming: workbench_snapshot(0).document,
        linked: false,
    });
    apply_control(&mut w, Control::CustomApplyImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected reviewed import creation");
    };
    assert!(matches!(
        *request,
        ClientMessage::ApplyWorkspaceCreation { .. }
    ));
    w.app.handle_settings_action(SettingsAction::Cancel);
    w.app.activate_workspace(other_id);
    w.app.open_workspace_settings();
    assert!(w.app.state.settings.open);

    let created = workspace("Imported");
    let created_id = created.id;
    daemon_workbench_reply(
        &mut w,
        origin_id,
        operation,
        Ok(ResponsePayload::WorkbenchCreated(created)),
    );
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == created_id)
    );
    assert_eq!(w.app.state.active_workspace_id, Some(other_id));
    assert_eq!(w.app.state.settings.widget_workspace, Some(other_id));
    assert!(w.app.state.settings.open);
}

#[test]
fn workspace_creation_preview_stays_separate_from_existing_workspace_import() {
    use daedalus_proto::workbench::{WorkspaceCreationPreview, WorkspaceImportSource};

    let ws = workspace("Original workspace");
    let id = ws.id;
    let mut w = modern_client(ws);
    apply_control(&mut w, Control::CustomWidgetsPage);
    apply_control(&mut w, Control::CustomSharing);
    w.commands.try_iter().for_each(drop);

    let source = w.root.path().join("shared.toml");
    let root = w.root.path().join("selected");
    let content = "name = 'Shared workspace'";
    std::fs::write(&source, content).unwrap();
    w.app
        .state
        .settings
        .set_value(Control::CustomPath, source.to_str().unwrap());
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, root.to_str().unwrap());
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected new workspace review");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation {
            root_dir, source: WorkspaceImportSource::Text(text), linked: false,
        } if root_dir == &root && text == content)
    );

    let mut incoming = workbench_snapshot(0).document;
    incoming.name = "Shared workspace".into();
    incoming.widgets.push(timed_widget("Timer"));
    let preview = WorkspaceCreationPreview {
        root_dir: root,
        incoming,
        linked: false,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview.clone())),
    );
    assert!(w.app.state.settings.custom.sharing.import.is_none());
    let rows = &w
        .app
        .state
        .settings
        .custom
        .preview
        .as_ref()
        .unwrap()
        .details;
    assert!(
        rows.iter().any(|(label, value)| label.contains("Timer")
            && value.contains(r#""--argument with spaces""#))
    );
    assert!(rows.iter().any(|(_, value)| value.contains("TEST_OPTIONS")));
    assert!(
        rows.iter()
            .any(|(_, value)| value.contains("30s") && value.contains("runner completion"))
    );
    let mut controls = crate::accessibility::TerminalControls::default();
    let tree = crate::accessibility::workbench_tree(&w.app.state, 650., 720., 1., &mut controls);
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == accesskit::Role::Label
            && node.label().is_some_and(|label| label.contains("Layout"))
            && !node.is_disabled()
    }));
    let replacement = w.root.path().join("different");
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, replacement.to_str().unwrap());
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(w.app.state.settings.custom.sharing.creation.is_none());
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected new destination review");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation { root_dir, .. } if root_dir == &replacement)
    );
    let preview = WorkspaceCreationPreview {
        root_dir: replacement,
        ..preview
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview.clone())),
    );
    apply_control(&mut w, Control::CustomApplyImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected reviewed creation");
    };
    assert!(matches!(
        operation,
        WorkbenchOperation::ImportCreation { .. }
    ));
    assert!(
        matches!(request.as_ref(), ClientMessage::ApplyWorkspaceCreation { preview: sent } if sent == &preview)
    );

    let mut created = workspace("Shared workspace");
    created.setup = Some(preview.incoming.assignments.clone());
    let created_id = created.id;
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkbenchCreated(created)),
    );
    assert_eq!(w.app.state.active_workspace_id, Some(created_id));
    assert!(
        w.app
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == id)
    );
    assert_eq!(
        w.app.project_setups.load(created_id).unwrap(),
        preview.incoming.assignments
    );
    assert!(!w.app.state.settings.open);
}

#[test]
fn sharing_review_scope_keeps_source_destination_and_export_independent() {
    use daedalus_proto::workbench::{WorkspaceCreationPreview, WorkspaceImportSource};

    let ws = workspace("Sharing scope");
    let id = ws.id;
    let mut w = modern_client(ws);
    let current = workbench_snapshot(5);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(current.clone())),
    );
    w.commands.try_iter().for_each(drop);
    let navigation: Vec<_> = w.app.state.settings.control_order().collect();
    let workspace_scope = navigation
        .iter()
        .position(|control| *control == Control::WorkspaceScopeHeading);
    let sharing = navigation
        .iter()
        .position(|control| *control == Control::SharingPage);
    let client_scope = navigation
        .iter()
        .position(|control| *control == Control::ClientScopeHeading);
    assert!(
        matches!((workspace_scope, sharing, client_scope), (Some(workspace), Some(sharing), Some(client)) if workspace < sharing && sharing < client)
    );
    apply_control(&mut w, Control::WorkspacePage);
    let settings = &w.app.state.settings;
    let compact = settings.layout(settings.modal_rect(375., 620., 1.), 1.);
    let rect_for = |target| {
        compact
            .controls
            .iter()
            .find(|(control, _)| *control == target)
            .unwrap()
            .1
    };
    let status = rect_for(Control::StatusPage);
    let sharing = rect_for(Control::SharingPage);
    assert_eq!(status.y, sharing.y);
    assert!(status.right() < sharing.x);
    apply_control(&mut w, Control::SharingPage);
    assert!(w.app.state.settings.page_selected(Control::SharingPage));
    assert!(matches!(
        w.app.state.settings.activate(Control::SharingChooseImport),
        SettingsAction::PickSharingImport(workspace) if workspace == id
    ));

    let file_name = if cfg!(target_os = "windows") {
        "sharing-source.toml"
    } else {
        "sharing-source.toml "
    };
    let local = w.root.path().join(file_name);
    let text = "name = 'Incoming'";
    std::fs::write(&local, text).unwrap();
    w.app.state.settings.set_sharing_import_file(local);
    apply_control(&mut w, Control::CustomImport);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected preview request");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceImport {
        workspace_id, source: WorkspaceImportSource::Text(contents), linked: false,
    } if *workspace_id == id && contents == text)
    );
    let preview = WorkspaceImportPreview {
        workspace_id: id,
        revision: 5,
        current: current.document.clone(),
        incoming: current.document.clone(),
        proposed: current.document.clone(),
        conflicts: Vec::new(),
        linked: false,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceImportPreview(preview)),
    );
    let guidance = w.app.state.settings.guidance();
    assert_eq!(guidance[0], format!("From · {file_name}"));
    assert_eq!(guidance[1], "To · Sharing scope · /project");
    assert!(matches!(
        w.app.state.settings.activate(Control::SharingChooseExport),
        SettingsAction::PickSharingExport(workspace) if workspace == id
    ));
    assert!(w.app.state.settings.enabled(Control::CustomApplyImport));
    assert!(
        w.idle(),
        "opening the export picker does not apply the import"
    );

    let new_root = w.root.path().join("new-checkout");
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, new_root.to_str().unwrap());
    assert!(!w.app.state.settings.enabled(Control::CustomApplyImport));
    apply_control(&mut w, Control::CustomRepo);
    let UiCommand::Workbench {
        operation, request, ..
    } = w.command()
    else {
        panic!("expected repository creation preview request");
    };
    assert!(
        matches!(request.as_ref(), ClientMessage::PreviewWorkspaceCreation {
        root_dir, source: WorkspaceImportSource::Repo, linked: true,
    } if root_dir == &new_root)
    );
    let preview = WorkspaceCreationPreview {
        root_dir: new_root.clone(),
        incoming: current.document,
        linked: true,
    };
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::WorkspaceCreationPreview(preview)),
    );
    let guidance = w.app.state.settings.guidance();
    assert_eq!(guidance[0], "From · Repository configuration");
    assert!(guidance[1].contains("new-checkout"));
    w.app
        .state
        .settings
        .set_value(Control::CustomRoot, "/replacement");
    apply_control(&mut w, Control::CustomApplyImport);
    assert!(w.idle(), "a changed destination must be reviewed again");
}

#[test]
fn modern_folder_updates_reload_authoritative_setups_for_each_workspace() {
    let mut w = Workbench::new();
    let mut a = workspace("Portable");
    let mut b = workspace("Unconfigured");
    let mut c = workspace("Folder default");
    b.root_dir.clone_from(&a.root_dir);
    c.root_dir.clone_from(&a.root_dir);
    a.setup = Some(vec![runner_entry("Explicit")]);
    b.setup = None;
    c.setup = Some(vec![runner_entry("Old folder default")]);

    daemon_capabilities(&mut w, true);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.handle_daemon_event(UiEvent::WorkspacesLoaded(vec![
        a.clone(),
        b.clone(),
        c.clone(),
    ]));
    w.commands.try_iter().for_each(drop);
    let new_default = vec![runner_entry("New folder default")];
    w.app.handle_daemon_event(UiEvent::ProjectSetupChanged {
        root_dir: a.root_dir.clone(),
        assignments: new_default.clone(),
    });
    assert!(matches!(
        w.command(),
        UiCommand::ReconcileWorkspaceMembership
    ));
    assert_eq!(
        w.app.project_setups.load(a.id).unwrap(),
        a.setup.clone().unwrap()
    );
    assert_eq!(
        w.app.project_setups.load(c.id).unwrap(),
        c.setup.clone().unwrap()
    );

    let (a_id, b_id, c_id) = (a.id, b.id, c.id);
    c.setup = Some(new_default.clone());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![a, b, c]));
    assert_eq!(
        w.app.project_setups.load(a_id).unwrap(),
        vec![runner_entry("Explicit")]
    );
    assert!(w.app.project_setups.load(b_id).unwrap().is_empty());
    assert_eq!(w.app.project_setups.load(c_id).unwrap(), new_default);
}
