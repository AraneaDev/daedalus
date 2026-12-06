use super::*;
use daedalus_proto::workbench::{
    WidgetDefinition, WidgetLibrary, WidgetTemplate, WorkbenchState, WorkspaceDocument,
};
use daedalus_proto::{ClientMessage, ResponsePayload};
use daedalus_ui::settings::Control;

fn activate(w: &mut Workbench, control: Control) {
    let action = w.app.state.settings.activate(control);
    w.app.handle_settings_action(action);
}

fn command(w: &Workbench) -> (WorkbenchOperation, ClientMessage) {
    match w.command() {
        UiCommand::Workbench {
            operation, request, ..
        } => (operation, *request),
        unexpected => panic!("Expected workbench command, got {unexpected:?}"),
    }
}

fn reply(
    w: &mut Workbench,
    workspace_id: WorkspaceId,
    operation: WorkbenchOperation,
    payload: ResponsePayload,
) {
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id,
        operation,
        response: Box::new(Ok(payload)),
    });
}

fn accept_edit(w: &mut Workbench, workspace_id: WorkspaceId, expected: &str) -> WorkspaceDocument {
    let (
        operation,
        ClientMessage::UpdateWorkbench {
            revision, document, ..
        },
    ) = command(w)
    else {
        panic!("Expected widget update");
    };
    let WorkbenchOperation::WidgetMutation { action, .. } = &operation else {
        panic!("Expected a typed widget mutation");
    };
    assert_eq!(action.id(), expected);
    if let daedalus_proto::actions_v2::ActionRequest::WidgetMove {
        widget_id,
        position,
        ..
    } = action.as_ref()
    {
        assert_eq!(document.widgets[*position - 1].id, *widget_id);
    }
    reply(
        w,
        workspace_id,
        operation,
        ResponsePayload::Workbench(WorkbenchState {
            revision: revision + 1,
            document: document.clone(),
            repo_baseline: None,
        }),
    );
    w.commands.try_iter().for_each(drop);
    document
}

#[test]
fn a_template_library_refresh_does_not_retarget_the_focused_remove_action() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let workspace = workspace("Template library");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    let _ = command(&w);
    let (library, _) = command(&w);
    activate(&mut w, Control::TemplatesPage);
    let template = |id: &str| WidgetTemplate {
        id: id.into(),
        name: id.into(),
        definition: WidgetDefinition::default(),
    };
    let selected = template("selected");
    let fallback = template("fallback");
    reply(
        &mut w,
        id,
        library,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates: vec![selected.clone(), fallback.clone()],
        }),
    );
    w.app.state.settings.focus = Control::RemoveLibraryTemplate;
    w.app
        .state
        .settings
        .receive_template_library(WidgetLibrary {
            revision: 2,
            templates: vec![fallback.clone(), selected.clone()],
        });
    assert_eq!(w.app.state.settings.focus, Control::RemoveLibraryTemplate);
    w.app.settings_key(&Key::Named(NamedKey::Enter));
    let (operation, request) = command(&w);
    let ClientMessage::UpdateWidgetTemplates { templates, .. } = request else {
        panic!("expected a template removal");
    };
    assert_eq!(templates, vec![fallback.clone()]);
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 3,
            templates: vec![fallback.clone()],
        }),
    );
    assert_eq!(w.app.state.settings.focus, Control::TemplatesPage);
    w.app.settings_key(&Key::Named(NamedKey::Enter));
    assert!(!w.commands.try_iter().any(
        |command| matches!(command, UiCommand::Workbench { request, .. }
        if matches!(*request, ClientMessage::UpdateWidgetTemplates { .. }))
    ));
}

#[test]
fn settings_templates_lists_the_daemon_library_and_applies_the_selected_template() {
    use daedalus_proto::actions_v2::ActionRequest;

    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Template library");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    let (read, _) = command(&w);
    let (library, _) = command(&w);
    let control = |w: &Workbench, label| {
        let settings = &w.app.state.settings;
        settings
            .control_order()
            .find(|&control| settings.label(control) == label)
            .unwrap_or_else(|| panic!("Missing settings control: {label}"))
    };
    let templates = control(&w, "Templates");
    activate(&mut w, templates);
    assert_eq!(w.app.state.settings.heading(), "Widget templates");
    let template = WidgetTemplate {
        id: "status-card".into(),
        name: "Team status".into(),
        definition: WidgetDefinition::default(),
    };
    reply(
        &mut w,
        id,
        library,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 5,
            templates: vec![template.clone()],
        }),
    );
    let choice = control(&w, "Team status");
    activate(&mut w, choice);
    let use_template = control(&w, "Use template");
    assert!(!w.app.state.settings.enabled(use_template));
    reply(
        &mut w,
        id,
        read,
        ResponsePayload::Workbench(WorkbenchState {
            revision: 8,
            document: WorkspaceDocument::new("Template library".into()),
            repo_baseline: None,
        }),
    );
    assert!(w.app.state.settings.enabled(use_template));
    w.commands.try_iter().for_each(drop);
    activate(&mut w, use_template);
    let (operation, request) = command(&w);
    let WorkbenchOperation::WidgetMutation { action, .. } = operation else {
        panic!("Expected a typed widget creation");
    };
    let ActionRequest::WidgetCreate {
        workspace_id,
        revision,
        widget,
    } = *action
    else {
        panic!("Expected widget.create");
    };
    assert_eq!((workspace_id, revision), (id, 8));
    assert_eq!(widget.name, "Team status");
    assert_eq!(widget.template.as_deref(), Some("status-card"));
    assert!(!widget.pinned);
    assert!(widget.definition.is_none());
    let ClientMessage::UpdateWorkbench { document, .. } = request else {
        panic!("Expected the legacy workspace transaction");
    };
    assert_eq!(
        document.widget_definition(&widget),
        Some(&template.definition)
    );
    assert_eq!(document.widgets, [widget]);
}

#[test]
fn template_editor_preserves_later_edits_and_requires_review_after_a_conflict() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Template library");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    let _ = command(&w);
    let (library, _) = command(&w);
    reply(
        &mut w,
        id,
        library,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 3,
            templates: vec![WidgetTemplate {
                id: "original".into(),
                name: "Original template".into(),
                definition: WidgetDefinition::default(),
            }],
        }),
    );
    let click = |w: &mut Workbench, label| {
        let control = w
            .app
            .state
            .settings
            .control_order()
            .find(|&control| w.app.state.settings.label(control) == label)
            .unwrap_or_else(|| panic!("Missing settings control: {label}"));
        activate(w, control);
    };
    click(&mut w, "Templates");
    let settings = &w.app.state.settings;
    assert!(
        settings
            .control_order()
            .any(|control| settings.label(control) == "Review template file")
    );
    assert!(
        settings
            .control_order()
            .any(|control| settings.label(control) == "Export template TOML")
    );
    click(&mut w, "New template");
    assert_eq!(w.app.state.settings.dialog_title(), "New template");
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Submitted template");
    click(&mut w, "Save template");
    let (operation, request) = command(&w);
    let ClientMessage::UpdateWidgetTemplates {
        revision: 3,
        templates,
    } = request
    else {
        panic!("Expected a template library update");
    };
    let created = templates.last().unwrap().clone();
    assert_eq!(created.name, "Submitted template");
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Newer template draft");
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 4,
            templates,
        }),
    );
    assert_eq!(w.app.state.settings.dialog_title(), "Edit template");
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Newer template draft")
    );
    assert!(
        w.app
            .state
            .settings
            .widget_save_feedback()
            .unwrap()
            .contains("Template saved")
    );

    for (name, dirty) in [
        ("Submitted template", false),
        ("Newer template draft", true),
    ] {
        let settings = &mut w.app.state.settings;
        settings.set_value(Control::CustomName, name);
        let mut exit = settings.clone();
        exit.activate(Control::CustomBack);
        assert_eq!(exit.widget_exit_prompt().is_some(), dirty);
    }
    click(&mut w, "Save template");
    let (operation, request) = command(&w);
    let ClientMessage::UpdateWidgetTemplates {
        revision: 4,
        mut templates,
    } = request
    else {
        panic!("Expected to save at the acknowledged library revision");
    };
    assert_eq!(templates.len(), 2);
    assert_eq!(templates[1].id, created.id);
    assert_eq!(templates[1].name, "Newer template draft");
    templates[1].name = "Remote edit".into();
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibraryConflict(WidgetLibrary {
            revision: 5,
            templates,
        }),
    );
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Newer template draft")
    );
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    click(&mut w, "Load current definition");
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Remote edit")
    );
    click(&mut w, "Back to Settings");
    assert_eq!(w.app.state.settings.heading(), "Widget templates");
    click(&mut w, "Remove template");
    let (operation, request) = command(&w);
    let ClientMessage::UpdateWidgetTemplates {
        revision: 5,
        templates,
    } = request
    else {
        panic!("Expected a reviewed library removal");
    };
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0].id, "original");
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 6,
            templates,
        }),
    );
    assert_eq!(w.app.state.settings.custom.library.templates.len(), 1);
    let export = w
        .app
        .state
        .settings
        .activate(Control::ExportLibraryTemplate);
    let daedalus_ui::settings::SettingsAction::SaveLibraryTemplateFile(exported) = export else {
        panic!("Expected to choose a destination for the selected template");
    };
    assert_eq!(exported.id, "original");

    let text = "template TOML";
    let import = w
        .app
        .state
        .settings
        .request_template_review(format!("\u{feff}{text}"));
    w.app.handle_settings_action(import);
    let (review, request) = command(&w);
    assert!(
        matches!(request, ClientMessage::DecodeWidgetTemplate { text: submitted } if submitted == text)
    );
    let imported = WidgetTemplate {
        id: "imported".into(),
        name: "Imported template".into(),
        definition: WidgetDefinition::default(),
    };
    reply(
        &mut w,
        id,
        review,
        ResponsePayload::WidgetTemplate(imported.clone()),
    );
    assert_eq!(w.app.state.settings.dialog_title(), "New template");
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Imported template")
    );
    assert!(
        w.commands.try_recv().is_err(),
        "review must not update the library"
    );
    click(&mut w, "Save template");
    let (operation, request) = command(&w);
    let ClientMessage::UpdateWidgetTemplates {
        revision: 6,
        templates,
    } = request
    else {
        panic!("Expected to save the imported template");
    };
    assert_eq!(templates.last(), Some(&imported));
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 7,
            templates,
        }),
    );
    assert_eq!(w.app.state.settings.heading(), "Widget templates");
    click(&mut w, "Original template");
    click(&mut w, "Edit template");
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Original template")
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Retained offline draft");
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    w.app.handle_daemon_event(UiEvent::Connected);
    let (refresh, request) = command(&w);
    assert!(matches!(request, ClientMessage::ListWidgetTemplates));
    reply(
        &mut w,
        id,
        refresh,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates: vec![WidgetTemplate {
                id: "original".into(),
                name: "Template from the current daemon".into(),
                definition: WidgetDefinition::default(),
            }],
        }),
    );
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Retained offline draft")
    );
    assert!(!w.app.state.settings.enabled(Control::CustomSave));
    click(&mut w, "Load current definition");
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Template from the current daemon")
    );
    assert!(w.app.state.settings.enabled(Control::CustomSave));
}

#[test]
fn widget_save_acknowledgement_keeps_later_edits_and_rebases_the_draft() {
    use daedalus_proto::workbench::WidgetInstance;
    for existing in [false, true] {
        let mut w = Workbench::new();
        daemon_capabilities(&mut w, true);
        let ws = workspace("Widget drafts");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .handle_daemon_event(UiEvent::WorkbenchCapability(true));
        w.app.open_workspace_settings();
        let (read, _) = command(&w);
        let mut document = WorkspaceDocument::new("Widget drafts".into());
        if existing {
            document.widgets.push(WidgetInstance {
                id: "health".into(),
                name: "Original widget".into(),
                pinned: false,
                template: None,
                definition: Some(WidgetDefinition::default()),
            });
        }
        reply(
            &mut w,
            id,
            read,
            ResponsePayload::Workbench(WorkbenchState {
                revision: 3,
                document,
                repo_baseline: None,
            }),
        );
        w.commands.try_iter().for_each(drop);
        activate(&mut w, Control::CustomWidgetsPage);
        activate(
            &mut w,
            if existing {
                Control::CustomEdit
            } else {
                Control::CustomNew
            },
        );
        w.app
            .state
            .settings
            .set_value(Control::CustomName, "Submitted widget");
        activate(&mut w, Control::CustomSave);
        let (
            operation,
            ClientMessage::UpdateWorkbench {
                revision: 3,
                document,
                ..
            },
        ) = command(&w)
        else {
            panic!("expected first widget save");
        };
        assert_eq!(
            w.app.state.settings.label(Control::CustomSave),
            "Saving widget…"
        );
        assert!(!w.app.state.settings.enabled(Control::CustomSave));
        activate(&mut w, Control::CustomSave);
        assert!(w.commands.try_recv().is_err());
        let widget_id = document.widgets[0].id.clone();
        let raw = "{\n  \"display\": { \"icon\": \"reviewed\" }\n}";
        if existing {
            w.app
                .state
                .settings
                .set_value(Control::CustomName, "Newer name");
        } else {
            activate(&mut w, Control::CustomAdvanced);
            activate(&mut w, Control::CustomOpenDefinition);
            w.app
                .state
                .settings
                .set_value(Control::CustomDefinition, raw);
        }
        let next_revision = if existing {
            let mut unrelated = document.clone();
            unrelated.name = "Renamed elsewhere".into();
            reply(
                &mut w,
                id,
                WorkbenchOperation::Read,
                ResponsePayload::Workbench(WorkbenchState {
                    revision: 5,
                    document: unrelated,
                    repo_baseline: None,
                }),
            );
            5
        } else {
            4
        };
        reply(
            &mut w,
            id,
            operation,
            ResponsePayload::Workbench(WorkbenchState {
                revision: 4,
                document,
                repo_baseline: None,
            }),
        );
        assert_eq!(
            w.app.state.settings.widget_save_feedback(),
            Some("Widget saved. Your newer edits are still in this draft.")
        );
        assert!(w.app.state.toast.current.is_none());
        w.commands.try_iter().for_each(drop);
        if existing {
            assert_eq!(
                w.app.state.settings.value(Control::CustomName),
                Some("Newer name")
            );
            for (name, dirty) in [("Submitted widget", false), ("Newer name", true)] {
                let settings = &mut w.app.state.settings;
                settings.set_value(Control::CustomName, name);
                let mut exit = settings.clone();
                exit.activate(Control::CustomBack);
                assert_eq!(exit.widget_exit_prompt().is_some(), dirty);
            }
        } else {
            assert!(w.app.state.settings.page_selected(Control::CustomAdvanced));
            assert_eq!(
                w.app.state.settings.value(Control::CustomDefinition),
                Some(raw)
            );
            activate(&mut w, Control::CustomApplyDefinition);
        }
        activate(&mut w, Control::CustomSave);
        let (
            operation,
            ClientMessage::UpdateWorkbench {
                revision, document, ..
            },
        ) = command(&w)
        else {
            panic!("expected the retained draft to save against the current revision");
        };
        assert_eq!(revision, next_revision);
        let WorkbenchOperation::WidgetMutation { action, .. } = &operation else {
            panic!("expected a typed widget update");
        };
        assert_eq!(action.id(), "widget.update");
        assert_eq!(document.widgets.len(), 1);
        let widget = &document.widgets[0];
        assert_eq!(widget.id, widget_id);
        if existing {
            assert_eq!(widget.name, "Newer name");
        } else {
            assert_eq!(
                widget.definition.as_ref().unwrap().display.icon.as_deref(),
                Some("reviewed")
            );
        }
        reply(
            &mut w,
            id,
            operation,
            ResponsePayload::Workbench(WorkbenchState {
                revision: next_revision + 1,
                document,
                repo_baseline: None,
            }),
        );
        assert!(w.app.state.settings.custom.draft.is_none());
    }
}

#[test]
fn a_missing_widget_name_reveals_definition_and_keeps_advanced_edits() {
    use daedalus_ui::settings::{AdvancedField, SettingsDialog};

    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Missing widget name".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(Control::CustomNew);
    dialog.activate(Control::CustomAdvanced);
    let sources = Control::CustomAdvancedField(AdvancedField::Sources);
    let source = r#"[{"id":"main","kind":"published","key":"ci.health"}]"#;
    dialog.set_value(sources, source);
    assert!(matches!(
        dialog.activate(Control::CustomSave),
        daedalus_ui::settings::SettingsAction::None
    ));
    assert_eq!(
        dialog.widget_editor_page(),
        Some(Control::CustomEditorDefinition)
    );
    assert_eq!(dialog.focus, Control::CustomName);
    assert_eq!(dialog.invalid_field, Some(Control::CustomName));
    assert_eq!(
        dialog.error.as_deref(),
        Some("Enter a name for the widget.")
    );
    dialog.set_value(Control::CustomName, "Status");
    dialog.activate(Control::CustomAdvanced);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(dialog.value(sources).unwrap()).unwrap(),
        serde_json::from_str::<serde_json::Value>(source).unwrap()
    );
}

#[test]
fn new_definition_id_conflict_keeps_edits_and_focuses_the_id_for_correction() {
    use daedalus_proto::workbench::WidgetInstance;
    use daedalus_ui::settings::AdvancedField;

    for template in [false, true] {
        let mut w = Workbench::new();
        daemon_capabilities(&mut w, true);
        let ws = workspace("Duplicate definition ID");
        let workspace_id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        w.app
            .handle_daemon_event(UiEvent::WorkbenchCapability(true));
        w.app.open_workspace_settings();
        let (read, _) = command(&w);
        let (library, _) = command(&w);
        let mut document = WorkspaceDocument::new("Duplicate definition ID".into());
        reply(
            &mut w,
            workspace_id,
            read,
            ResponsePayload::Workbench(WorkbenchState {
                revision: 3,
                document: document.clone(),
                repo_baseline: None,
            }),
        );
        reply(
            &mut w,
            workspace_id,
            library,
            ResponsePayload::WidgetLibrary(WidgetLibrary {
                revision: 3,
                templates: vec![],
            }),
        );
        w.commands.try_iter().for_each(drop);
        activate(
            &mut w,
            if template {
                Control::TemplatesPage
            } else {
                Control::CustomWidgetsPage
            },
        );
        activate(
            &mut w,
            if template {
                Control::NewLibraryTemplate
            } else {
                Control::CustomNew
            },
        );
        w.app
            .state
            .settings
            .set_value(Control::CustomName, "My draft");
        activate(&mut w, Control::CustomAdvanced);
        let field = Control::CustomAdvancedField(AdvancedField::Id);
        w.app.state.settings.set_value(field, "shared-id");
        activate(&mut w, Control::CustomEditorDefinition);
        activate(&mut w, Control::CustomSave);
        let (operation, _) = command(&w);
        let saved = WidgetTemplate {
            id: "shared-id".into(),
            name: "Saved elsewhere".into(),
            definition: WidgetDefinition::default(),
        };
        let conflict = if template {
            ResponsePayload::WidgetLibraryConflict(WidgetLibrary {
                revision: 4,
                templates: vec![saved],
            })
        } else {
            document.widgets.push(WidgetInstance {
                id: saved.id,
                name: saved.name,
                pinned: false,
                template: None,
                definition: Some(saved.definition),
            });
            ResponsePayload::WorkbenchConflict(WorkbenchState {
                revision: 4,
                document,
                repo_baseline: None,
            })
        };
        reply(&mut w, workspace_id, operation, conflict);
        w.commands.try_iter().for_each(drop);
        activate(&mut w, Control::CustomReloadDefinition);
        let settings = &w.app.state.settings;
        assert_eq!(settings.value(Control::CustomName), Some("My draft"));
        assert_eq!(settings.widget_editor_page(), Some(Control::CustomAdvanced));
        assert_eq!(settings.focus, field);
        assert_eq!(settings.invalid_field, Some(field));
        assert_eq!(settings.value(field), Some("shared-id"));
        assert_eq!(settings.selection(field), 0.."shared-id".len());
        activate(&mut w, Control::CustomEditorDefinition);
        activate(&mut w, Control::CustomSave);
        assert!(w.idle(), "a duplicate ID must not reach the daemon");
        assert_eq!(w.app.state.settings.focus, field);
        w.app.state.settings.set_value(field, "my-new-id");
        activate(&mut w, Control::CustomSave);
        let (_, request) = command(&w);
        let ids = match request {
            ClientMessage::UpdateWidgetTemplates {
                revision: 4,
                templates,
            } => templates
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            ClientMessage::UpdateWorkbench {
                revision: 4,
                document,
                ..
            } => document.widgets.into_iter().map(|item| item.id).collect(),
            other => panic!("expected a save using the reviewed revision: {other:?}"),
        };
        assert_eq!(ids, ["shared-id", "my-new-id"]);
    }
}

#[test]
fn widget_conflict_recovery_loads_the_latest_definition_or_keeps_a_deleted_draft() {
    use daedalus_proto::workbench::WidgetInstance;
    for deleted in [false, true] {
        let mut w = Workbench::new();
        daemon_capabilities(&mut w, true);
        let id = {
            let ws = workspace("Widget conflict");
            let id = ws.id;
            w.app.state.set_workspaces(vec![ws]);
            id
        };
        w.app
            .handle_daemon_event(UiEvent::WorkbenchCapability(true));
        w.app.open_workspace_settings();
        let (read, _) = command(&w);
        let mut document = WorkspaceDocument::new("Widget conflict".into());
        document.widgets.push(WidgetInstance {
            id: "health".into(),
            name: "Original widget".into(),
            pinned: false,
            template: None,
            definition: Some(WidgetDefinition::default()),
        });
        if deleted {
            let mut definition = WidgetDefinition::default();
            definition.display.icon = Some("retained icon".into());
            document.templates.push(WidgetTemplate {
                id: "shared".into(),
                name: "Shared".into(),
                definition,
            });
            document.widgets[0].template = Some("shared".into());
            document.widgets[0].definition = None;
        }
        reply(
            &mut w,
            id,
            read,
            ResponsePayload::Workbench(WorkbenchState {
                revision: 3,
                document: document.clone(),
                repo_baseline: None,
            }),
        );
        w.commands.try_iter().for_each(drop);
        activate(&mut w, Control::CustomWidgetsPage);
        activate(&mut w, Control::CustomEdit);
        w.app
            .state
            .settings
            .set_value(Control::CustomName, "Local draft");
        activate(&mut w, Control::CustomSave);
        let (operation, _) = command(&w);
        if deleted {
            document.widgets.clear();
            document.templates.clear();
        } else {
            document.widgets[0].name = "Saved elsewhere".into();
        }
        reply(
            &mut w,
            id,
            operation,
            ResponsePayload::WorkbenchConflict(WorkbenchState {
                revision: 4,
                document,
                repo_baseline: None,
            }),
        );
        w.commands.try_iter().for_each(drop);
        let settings = &mut w.app.state.settings;
        assert_eq!(settings.value(Control::CustomName), Some("Local draft"));
        let recovery = settings
            .control_order()
            .find(|control| {
                settings.label(*control)
                    == if deleted {
                        "Keep as new widget"
                    } else {
                        "Load current definition"
                    }
            })
            .expect("conflict offers explicit recovery");
        let layout = settings.layout(settings.modal_rect(400., 600., 1.), 1.);
        let rect = |control| {
            layout
                .controls
                .iter()
                .find(|(candidate, _)| *candidate == control)
                .unwrap()
                .1
        };
        assert!(layout.hint.height > 0.);
        assert!(layout.hint.bottom() <= rect(recovery).y);
        assert!(rect(recovery).bottom() < rect(Control::CustomSave).y);
        assert!(!settings.enabled(Control::CustomSave));
        activate(&mut w, recovery);
        let settings = &w.app.state.settings;
        assert_eq!(settings.focus, Control::CustomName);
        assert_eq!(
            settings.value(Control::CustomName),
            Some(if deleted {
                "Local draft"
            } else {
                "Saved elsewhere"
            })
        );
        assert!(!settings.control_order().any(|control| control == recovery));
        activate(&mut w, Control::CustomSave);
        let (
            operation,
            ClientMessage::UpdateWorkbench {
                revision: 4,
                document,
                ..
            },
        ) = command(&w)
        else {
            panic!("expected next save to use the current revision");
        };
        let WorkbenchOperation::WidgetMutation { action, .. } = operation else {
            panic!("expected typed widget write");
        };
        assert_eq!(
            action.id(),
            if deleted {
                "widget.create"
            } else {
                "widget.update"
            }
        );
        if deleted {
            assert!(document.widgets[0].template.is_none());
            assert_eq!(
                document.widgets[0]
                    .definition
                    .as_ref()
                    .unwrap()
                    .display
                    .icon
                    .as_deref(),
                Some("retained icon")
            );
        }
        assert_eq!(document.widgets[0].id, "health");
    }
}

#[test]
fn widget_template_picker_reports_loading_failure_and_empty_results() {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Template picker");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    let (read, _) = command(&w);
    let (library, _) = command(&w);
    reply(
        &mut w,
        id,
        read,
        ResponsePayload::Workbench(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Template picker".into()),
            repo_baseline: None,
        }),
    );
    w.commands.try_iter().for_each(drop);
    activate(&mut w, Control::CustomWidgetsPage);
    activate(&mut w, Control::CustomNew);
    let picker = |w: &Workbench, label| {
        let settings = &w.app.state.settings;
        assert_eq!(settings.label(Control::CustomTemplate), label);
        assert!(!settings.enabled(Control::CustomTemplate));
        assert!(!settings.enabled(Control::LoadWidgetTemplate));
    };
    picker(&w, "Template · Loading templates…");
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation: library.clone(),
        response: Box::new(Err("Unable to read template library".into())),
    });
    picker(&w, "Template · Templates unavailable");

    w.app
        .request_workbench(id, ClientMessage::ListWidgetTemplates);
    let (retry, _) = command(&w);
    assert_ne!(library, retry);
    reply(
        &mut w,
        id,
        library,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates: vec![WidgetTemplate {
                id: "stale".into(),
                name: "Stale template".into(),
                definition: WidgetDefinition::default(),
            }],
        }),
    );
    picker(&w, "Template · Loading templates…");
    // A write can publish a library snapshot while the retry is still in flight.
    w.app
        .state
        .settings
        .receive_template_library(WidgetLibrary {
            revision: 1,
            templates: vec![],
        });
    picker(&w, "Template · Loading templates…");
    reply(
        &mut w,
        id,
        retry,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 1,
            templates: vec![],
        }),
    );
    picker(&w, "Template · No templates available");

    w.app
        .request_workbench(id, ClientMessage::ListWidgetTemplates);
    let (refresh, _) = command(&w);
    reply(
        &mut w,
        id,
        refresh,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 2,
            templates: vec![WidgetTemplate {
                id: "current".into(),
                name: "Current template".into(),
                definition: WidgetDefinition::default(),
            }],
        }),
    );
    assert!(w.app.state.settings.enabled(Control::CustomTemplate));
    assert_eq!(
        w.app.state.settings.label(Control::CustomTemplate),
        "Template · No template"
    );
    activate(&mut w, Control::CustomTemplate);
    activate(&mut w, Control::ChooseWidgetTemplate(Some(0)));
    activate(&mut w, Control::LoadWidgetTemplate);
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Current template")
    );
}

#[test]
fn templates_can_be_saved_applied_reordered_and_shared_from_the_editor() {
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    let ws = workspace("Widgets");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    let (read, _) = command(&w);
    let (templates_request, _) = command(&w);
    let make_template = |id: &str, name: &str| WidgetTemplate {
        id: id.into(),
        name: name.into(),
        definition: WidgetDefinition::default(),
    };
    let templates = vec![
        make_template("first", "First"),
        make_template("second", "Second"),
    ];
    let library = WidgetLibrary {
        revision: 1,
        templates,
    };
    reply(
        &mut w,
        id,
        read,
        ResponsePayload::Workbench(WorkbenchState {
            revision: 2,
            document: WorkspaceDocument::new("Widgets".into()),
            repo_baseline: None,
        }),
    );
    reply(
        &mut w,
        id,
        templates_request,
        ResponsePayload::WidgetLibrary(library.clone()),
    );
    w.commands.try_iter().for_each(drop);

    activate(&mut w, Control::CustomWidgetsPage);
    activate(&mut w, Control::CustomNew);
    activate(&mut w, Control::CustomTemplate);
    assert_eq!(
        w.app
            .state
            .settings
            .picker_expanded(Control::CustomTemplate),
        Some(true)
    );
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomTemplate)
            .contains("No template")
    );
    let settings = &mut w.app.state.settings;
    for key in [NamedKey::ArrowDown, NamedKey::ArrowDown, NamedKey::Enter] {
        settings.key(&Key::Named(key), ModifiersState::empty());
    }
    assert_eq!(
        settings.picker_expanded(Control::CustomTemplate),
        Some(false)
    );
    assert_eq!(settings.focus, Control::CustomTemplate);
    assert_eq!(settings.checkbox_checked(Control::CustomPin), Some(true));
    assert_eq!(w.app.state.settings.value(Control::CustomName), Some(""));
    activate(&mut w, Control::LoadWidgetTemplate);
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("First")
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Retained name");
    activate(&mut w, Control::CustomTemplate);
    activate(&mut w, Control::ChooseWidgetTemplate(None));
    activate(&mut w, Control::LoadWidgetTemplate);
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Retained name")
    );
    assert!(!w.app.state.settings.enabled(Control::LoadWidgetTemplate));

    activate(&mut w, Control::CustomTemplate);
    activate(&mut w, Control::ChooseWidgetTemplate(Some(1)));
    assert!(
        w.app
            .state
            .settings
            .label(Control::CustomTemplate)
            .contains("Second")
    );
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Retained name")
    );
    activate(&mut w, Control::LoadWidgetTemplate);
    assert_eq!(
        w.app.state.settings.value(Control::CustomName),
        Some("Second")
    );
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Second variant");
    activate(&mut w, Control::CustomSaveTemplate);
    let (
        operation,
        ClientMessage::UpdateWidgetTemplates {
            revision,
            templates,
        },
    ) = command(&w)
    else {
        panic!("Expected template save");
    };
    assert_eq!(revision, library.revision);
    assert_eq!(templates.last().unwrap().name, "Second variant");
    reply(
        &mut w,
        id,
        operation.clone(),
        ResponsePayload::WidgetLibraryConflict(library.clone()),
    );
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("library changed")
    );
    reply(
        &mut w,
        id,
        operation,
        ResponsePayload::WidgetLibrary(WidgetLibrary {
            revision: 2,
            templates,
        }),
    );
    activate(&mut w, Control::CustomPin);
    activate(&mut w, Control::CustomSave);
    let document = accept_edit(&mut w, id, "widget.create");
    assert_eq!(document.templates, [library.templates[1].clone()]);
    assert_eq!(document.widgets[0].name, "Second variant");
    assert!(!document.widgets[0].pinned);

    activate(&mut w, Control::SelectWidget(0));
    activate(&mut w, Control::CustomEdit);
    w.app
        .state
        .settings
        .set_value(Control::CustomName, "Reviewed widget");
    activate(&mut w, Control::CustomSave);
    let updated = accept_edit(&mut w, id, "widget.update");
    assert_eq!(updated.widgets[0].id, document.widgets[0].id);
    assert_eq!(updated.widgets[0].name, "Reviewed widget");

    activate(&mut w, Control::CustomDuplicate);
    let duplicated = accept_edit(&mut w, id, "widget.duplicate");
    assert_eq!(duplicated.widgets.len(), 2);
    assert_ne!(duplicated.widgets[0].id, duplicated.widgets[1].id);
    activate(&mut w, Control::SelectWidget(1));
    activate(&mut w, Control::CustomMove);
    let reordered = accept_edit(&mut w, id, "widget.move");
    assert_eq!(reordered.widgets[0].id, duplicated.widgets[1].id);
    assert_eq!(w.app.state.settings.focus, Control::SelectWidget(0));
    assert!(!w.app.state.settings.enabled(Control::CustomMove));
    assert!(w.app.state.settings.enabled(Control::CustomMoveLater));
    activate(&mut w, Control::CustomMoveLater);
    let restored = accept_edit(&mut w, id, "widget.move");
    assert_eq!(restored.widgets, duplicated.widgets);
    let settings = &w.app.state.settings;
    assert_eq!(
        settings.custom.selected().unwrap().id,
        duplicated.widgets[1].id
    );
    assert!(settings.enabled(Control::CustomMove));
    assert!(!settings.enabled(Control::CustomMoveLater));
    assert_eq!(settings.focus, Control::SelectWidget(1));
    activate(&mut w, Control::SelectWidget(0));
    activate(&mut w, Control::CustomPin);
    let pinned = accept_edit(&mut w, id, "widget.pin");
    assert!(w.app.state.settings.custom.selected().unwrap().pinned);
    assert_eq!(pinned.widgets.len(), 2);
    activate(&mut w, Control::CustomRemove);
    let remaining = accept_edit(&mut w, id, "widget.remove");
    assert_eq!(remaining.widgets.len(), 1);

    activate(&mut w, Control::SelectWidget(0));
    activate(&mut w, Control::CustomSharing);
    let path = w.root.path().join("template.toml");
    w.app
        .state
        .settings
        .set_value(Control::CustomPath, path.to_str().unwrap());
    activate(&mut w, Control::CustomExportTemplate);
    let (export, ClientMessage::EncodeWidgetTemplate { template }) = command(&w) else {
        panic!("Expected template export");
    };
    assert_eq!(template.id, remaining.widgets[0].id);
    let text = "version = 1\n[template]\nname = 'Shared'\n";
    reply(
        &mut w,
        id,
        export,
        ResponsePayload::WorkbenchToml(text.into()),
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    activate(&mut w, Control::CustomImportTemplate);
    let (import, ClientMessage::DecodeWidgetTemplate { text: request }) = command(&w) else {
        panic!("Expected template import");
    };
    assert_eq!(request, text);
    reply(
        &mut w,
        id,
        import,
        ResponsePayload::WidgetTemplate(library.templates[0].clone()),
    );
    assert!(
        w.app
            .state
            .settings
            .error
            .as_deref()
            .unwrap()
            .contains("already exists")
    );
    activate(&mut w, Control::CustomImportTemplate);
    let (import, ClientMessage::DecodeWidgetTemplate { .. }) = command(&w) else {
        panic!("Expected a new template import");
    };
    let shared = make_template("shared", "Shared");
    reply(
        &mut w,
        id,
        import,
        ResponsePayload::WidgetTemplate(shared.clone()),
    );
    let (
        _,
        ClientMessage::UpdateWidgetTemplates {
            revision,
            templates,
        },
    ) = command(&w)
    else {
        panic!("Expected library update for imported file");
    };
    assert_eq!(revision, 2);
    assert_eq!(templates.last(), Some(&shared));
}
