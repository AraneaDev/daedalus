use daedalus_proto::workbench::{
    CommandOutput, NamedAction, NamedSource, RefreshPolicy, WidgetAction, WidgetDefinition,
    WidgetElement, WidgetField, WidgetInstance, WidgetLibrary, WidgetResult, WidgetSource,
    WidgetStyle, WorkbenchState, WorkspaceCommand, WorkspaceDocument,
};
use daedalus_proto::{ClientMessage, StatusLevel, WorkspaceId};
use daedalus_ui::settings::{Control::*, SettingsAction, SettingsDialog};
use daedalus_ui::widget_editor::WidgetEditor;

fn editor(widget: WidgetInstance) -> WidgetEditor {
    let mut document = WorkspaceDocument::new("Editor".into());
    document.widgets.push(widget);
    let mut editor = WidgetEditor::default();
    editor.state = Some(WorkbenchState {
        revision: 5,
        document,
        repo_baseline: None,
    });
    editor.edit();
    editor
}

fn widget(definition: WidgetDefinition) -> WidgetInstance {
    WidgetInstance {
        id: "check".into(),
        name: "Check".into(),
        pinned: true,
        template: None,
        definition: Some(definition),
    }
}

#[test]
fn advanced_fields_share_one_draft_with_full_json_and_save() {
    use daedalus_ui::settings::AdvancedField::*;

    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: {
            let mut document = WorkspaceDocument::new("Editor".into());
            document.widgets.push(widget(WidgetDefinition::default()));
            document
        },
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Health");
    dialog.activate(CustomAdvanced);
    let field = CustomAdvancedField;
    assert_eq!(dialog.focus, CustomOpenDefinition);
    for (control, value) in [
        (Id, "  health-check  "),
        (PrimaryAction, "open"),
        (
            Sources,
            r#"[{"id":"build","kind":"published","key":"ci.health"}]"#,
        ),
        (Summary, r#"[{"source":"build","field":"state"}]"#),
        (Details, r#"[{"source":"build","field":"message"}]"#),
        (
            Rules,
            r#"[{"field":{"source":"build","field":"state"},"condition":{"kind":"equals","value":"failed"},"level":"error"}]"#,
        ),
        (
            Actions,
            r#"[{"id":"open","label":"Open","kind":"open_url","url":"https://example.invalid"}]"#,
        ),
    ] {
        dialog.set_value(field(control), value);
    }

    let detail = dialog.value(field(Details)).unwrap().to_owned();
    let original_actions = dialog.value(field(Actions)).unwrap().to_owned();
    dialog.set_value(field(Actions), "{invalid");
    for action in [
        CustomSave,
        CustomPreview,
        CustomOpenDefinition,
        CustomAppearance,
    ] {
        assert!(matches!(dialog.activate(action), SettingsAction::None));
        assert!(dialog.page_selected(CustomAdvanced));
        assert_eq!(dialog.focus, field(Actions));
        assert_eq!(dialog.value(field(Actions)), Some("{invalid"));
        assert_eq!(dialog.value(field(Details)), Some(detail.as_str()));
    }
    dialog.set_value(field(Actions), &original_actions);
    dialog.activate(CustomOpenDefinition);
    let mut full: WidgetDefinition =
        serde_json::from_str(dialog.value(CustomDefinition).unwrap()).unwrap();
    assert_eq!(full.sources[0].id, "build");
    assert_eq!(full.rules[0].level, StatusLevel::Error);
    assert_eq!(full.display.primary_action.as_deref(), Some("open"));
    full.display.icon = Some("◆".into());
    dialog.set_value(CustomDefinition, &serde_json::to_string(&full).unwrap());
    dialog.activate(CustomApplyDefinition);
    assert_eq!(dialog.focus, CustomOpenDefinition);
    assert_eq!(dialog.value(field(Id)), Some("health-check"));
    assert_eq!(dialog.value(field(PrimaryAction)), Some("open"));

    dialog.set_value(field(Id), "check");
    assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
    assert_eq!(
        dialog.error.as_deref(),
        Some("A widget with that ID already exists. Choose a different ID.")
    );
    assert_eq!(dialog.focus, field(Id));
    assert_eq!(dialog.invalid_field, Some(field(Id)));
    dialog.set_value(field(Id), "concurrent");
    assert!(matches!(
        dialog.activate(CustomPreview),
        SettingsAction::Workbench { .. }
    ));
    let mut concurrent = dialog.custom.state.clone().unwrap();
    concurrent.revision += 1;
    concurrent.document.widgets.push(WidgetInstance {
        id: "concurrent".into(),
        name: "Other saved definition".into(),
        ..widget(WidgetDefinition::default())
    });
    dialog.custom.accept_snapshot(concurrent);
    assert_eq!(dialog.label(CustomReloadDefinition), "Keep as new widget");
    dialog.activate(CustomReloadDefinition);
    assert_eq!(dialog.value(field(Id)), Some("concurrent"));
    assert_eq!(dialog.value(CustomName), Some("Health"));
    assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
    dialog.set_value(field(Id), "health-check");
    let SettingsAction::Workbench { request, operation } = dialog.activate(CustomSave) else {
        panic!("expected widget save");
    };
    let ClientMessage::UpdateWorkbench { document, .. } = *request else {
        panic!("expected workbench update");
    };
    assert_eq!(document.widgets[0], widget(WidgetDefinition::default()));
    assert_eq!(document.widgets[1].name, "Other saved definition");
    assert_eq!(document.widgets[2].id, "health-check");
    assert_eq!(document.widgets[2].definition.as_ref(), Some(&full));
    assert!(!dialog.enabled(field(Id)));
    let reflowed = format!("\n{}", dialog.value(field(Rules)).unwrap());
    dialog.set_value(field(Rules), &reflowed);
    let accepted = WorkbenchState {
        revision: 3,
        document,
        repo_baseline: None,
    };
    dialog.custom.accept_snapshot(accepted.clone());
    assert!(matches!(
        dialog
            .custom
            .finish_widget_save(operation.widget_save_token().unwrap(), &accepted),
        Some(daedalus_ui::widget_editor::WidgetSaveOutcome::Retained)
    ));
    assert_eq!(dialog.value(field(Rules)), Some(reflowed.as_str()));
}

#[test]
fn command_form_preserves_advanced_fields_and_rejects_invalid_input() {
    let command = WorkspaceCommand {
        argv: vec!["cargo".into(), "check".into()],
        env: vec!["CARGO_HOME".into()],
        timeout_seconds: Some(12),
    };
    let definition = WidgetDefinition {
        sources: vec![NamedSource {
            id: "primary".into(),
            source: WidgetSource::Command {
                command,
                refresh: RefreshPolicy {
                    interval_seconds: Some(2),
                    on_runner_completion: true,
                },
                output: CommandOutput::Json,
            },
        }],
        ..Default::default()
    };
    let mut editor = editor(widget(definition));
    let draft = editor.draft.as_mut().unwrap();
    assert_eq!(draft.executable, "cargo");
    assert_eq!(draft.arguments, r#"["check"]"#);
    assert_eq!(draft.interval, "2");
    assert_eq!(draft.output, CommandOutput::Json);
    draft.change_source = true;
    draft.arguments = "check".into();
    assert!(draft.build().unwrap_err().contains("JSON array"));
    draft.arguments = r#"["test", "--locked"]"#.into();
    draft.interval = "0".into();
    assert!(draft.build().unwrap_err().contains("positive"));
    draft.interval.clear();
    draft.widget.name = "  ".into();
    assert!(draft.build().unwrap_err().contains("Enter a name"));
    draft.widget.name = "  Workspace tests  ".into();
    draft.output = CommandOutput::WidgetResult;
    let edited = draft.build().unwrap();
    assert_eq!(edited.name, "Workspace tests");
    let definition = edited.definition.unwrap();
    assert_eq!(definition.sources[0].id, "primary");
    assert!(
        matches!(&definition.sources[0].source, WidgetSource::Command { command, refresh, output }
        if command.argv == ["cargo", "test", "--locked"]
            && command.env == ["CARGO_HOME"] && command.timeout_seconds == Some(12)
            && refresh.on_runner_completion && refresh.interval_seconds.is_none()
            && *output == CommandOutput::WidgetResult)
    );
}

#[test]
fn published_source_fields_and_url_edits_preserve_other_actions() {
    let definition = WidgetDefinition {
        sources: vec![NamedSource {
            id: "primary".into(),
            source: WidgetSource::Published { key: "old".into() },
        }],
        actions: vec![
            NamedAction {
                id: "diff".into(),
                label: "Diff".into(),
                action: WidgetAction::Diff,
            },
            NamedAction {
                id: "link".into(),
                label: "Link".into(),
                action: WidgetAction::OpenUrl {
                    url: "https://example.invalid/old".into(),
                },
            },
        ],
        ..Default::default()
    };
    let mut editor = editor(widget(definition));
    let draft = editor.draft.as_mut().unwrap();
    assert_eq!(draft.publish_key, "old");
    assert_eq!(draft.url, "https://example.invalid/old");
    draft.publish_key = " checks ".into();
    draft.change_source = true;
    draft.summary = "primary".into();
    assert!(draft.build().unwrap_err().contains("source:field"));
    draft.summary = "primary:label, primary:level".into();
    draft.details = "primary:detail".into();
    draft.url = "https://example.invalid/new".into();
    let edited = draft.build().unwrap().definition.unwrap();
    assert_eq!(
        edited.sources[0].source,
        WidgetSource::Published {
            key: "checks".into()
        }
    );
    assert_eq!(
        edited.display.summary[0],
        WidgetField {
            source: "primary".into(),
            field: "label".into(),
            label: None
        }
    );
    assert_eq!(edited.display.details[0].field, "detail");
    assert_eq!(edited.actions[1].id, "link");
    assert_eq!(
        edited.actions[1].action,
        WidgetAction::OpenUrl {
            url: "https://example.invalid/new".into()
        }
    );
    draft.url.clear();
    let ClientMessage::UpdateWorkbench {
        revision, document, ..
    } = editor.save(WorkspaceId::new()).unwrap()
    else {
        panic!("Expected a saved workspace")
    };
    assert_eq!(revision, 5);
    let saved = document.widgets[0].definition.as_ref().unwrap();
    assert_eq!(saved.actions.len(), 1);
    assert_eq!(saved.actions[0].action, WidgetAction::Diff);
}

#[test]
fn element_navigation_reviews_a_target_and_converts_a_counter_in_place() {
    use daedalus_ui::settings::WidgetElementKind;

    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Editor".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomUrl, "https://example.invalid");
    dialog.activate(CustomElements);
    dialog.activate(CustomElementAddCounter);
    dialog.set_value(CustomElementSource, "build");
    dialog.set_value(CustomElementField, "passed");
    dialog.set_value(CustomElementCaption, "Passing checks");
    dialog.activate(CustomElementAddLabel);
    dialog.set_value(CustomElementText, "Local draft");

    assert!(!dialog.enabled(GoToWidgetElement));
    dialog.activate(CustomElementTarget);
    assert_eq!(dialog.picker_expanded(CustomElementTarget), Some(true));
    assert_eq!(dialog.label(ChooseWidgetElement(0)), "Element 1 · Counter");
    dialog.activate(ChooseWidgetElement(0));
    assert_eq!(dialog.value(CustomElementText), Some("Local draft"));
    dialog.activate(GoToWidgetElement);
    assert_eq!(dialog.focus, CustomElementField);
    assert_eq!(dialog.value(CustomElementField), Some("passed"));

    dialog.activate(CustomElementType);
    assert_eq!(
        dialog.picker_option_selected(ChooseWidgetElementKind(WidgetElementKind::Counter)),
        Some(true)
    );
    dialog.activate(ChooseWidgetElementKind(WidgetElementKind::Progress));
    assert_eq!(dialog.label(CustomElementType), "Element type · Progress");
    assert_eq!(dialog.value(CustomElementSource), Some("build"));
    assert_eq!(dialog.value(CustomElementField), Some("passed"));
    assert_eq!(dialog.value(CustomElementCaption), Some("Passing checks"));
    assert_eq!(dialog.value(CustomElementMax), Some("100"));
    dialog.activate(CustomElementLater);
    assert_eq!(
        dialog.label(CustomElementTarget),
        "Go to element · Element 2 · Progress"
    );
    dialog.activate(CustomElementPrev);
    assert_eq!(dialog.value(CustomElementText), Some("Local draft"));
    dialog.activate(GoToWidgetElement);
    assert_eq!(dialog.value(CustomElementField), Some("passed"));
    dialog.activate(CustomElementEarlier);
    dialog.activate(CustomElementNext);
    assert_eq!(dialog.value(CustomElementText), Some("Local draft"));
    dialog.activate(CustomElementAddButton);
    let action_id = dialog.value(CustomElementActionId).unwrap().to_owned();
    assert!(!action_id.is_empty());
    dialog.set_value(CustomElementActionId, "");
    dialog.activate(CustomElementAction);
    assert_eq!(dialog.label(ChooseWidgetElementAction(0)), "Open link");
    dialog.activate(ChooseWidgetElementAction(0));
    assert_eq!(
        dialog.value(CustomElementActionId),
        Some(action_id.as_str())
    );
}

#[test]
fn all_elements_are_editable_and_the_active_element_survives_reordering() {
    use daedalus_ui::settings::{ElementCardControl as Card, WidgetElementKind};

    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Editor".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Widget");
    dialog.activate(CustomElements);
    for label in ["First", "Second", "Third"] {
        dialog.activate(CustomElementAddLabel);
        dialog.set_value(CustomElementText, label);
    }

    dialog.activate(ToggleAllWidgetElements);
    assert_eq!(
        dialog.label(ToggleAllWidgetElements),
        "Show selected element"
    );
    let text = |index| ElementCard(index, Card::Text);
    dialog.set_value(text(0), "Edited first");
    dialog.set_value(text(2), "Edited third");
    assert_eq!(dialog.value(text(0)), Some("Edited first"));
    assert_eq!(dialog.value(text(1)), Some("Second"));
    assert_eq!(dialog.value(text(2)), Some("Edited third"));

    let selector = ElementCard(1, Card::Type);
    dialog.activate(selector);
    let choice = ElementCard(1, Card::ChooseKind(WidgetElementKind::Status));
    assert!(dialog.enabled(choice));
    assert!(!dialog.enabled(ElementCard(0, Card::ChooseKind(WidgetElementKind::Status))));
    dialog.activate(choice);
    assert_eq!(dialog.label(selector), "Element type · Status");
    assert_eq!(dialog.value(text(0)), Some("Edited first"));
    dialog.activate(ElementCard(0, Card::MoveDown));
    assert_eq!(dialog.value(text(1)), Some("Edited first"));

    dialog.activate(CustomAppearance);
    dialog.activate(CustomElements);
    dialog.activate(ToggleAllWidgetElements);
    assert_eq!(dialog.value(CustomElementText), Some("Edited third"));
    assert!(!dialog.enabled(text(0)));
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSave) else {
        panic!("expected the workspace update")
    };
    let ClientMessage::UpdateWorkbench { document, .. } = *request else {
        panic!("expected the saved widget")
    };
    assert_eq!(
        document.widgets[0]
            .definition
            .as_ref()
            .unwrap()
            .display
            .elements,
        [
            WidgetElement::Status,
            WidgetElement::Label {
                text: "Edited first".into()
            },
            WidgetElement::Label {
                text: "Edited third".into()
            },
        ]
    );
    let mut reopened = SettingsDialog::default();
    reopened.custom_supported = true;
    reopened.widget_workspace = Some(WorkspaceId::new());
    reopened.custom.state = Some(WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    });
    reopened.open_custom_page();
    reopened.activate(SelectWidget(0));
    reopened.activate(CustomEdit);
    reopened.activate(CustomElements);
    assert_eq!(
        reopened.label(ToggleAllWidgetElements),
        "Show selected element"
    );
    assert_eq!(reopened.value(text(1)), Some("Edited first"));
    assert_eq!(reopened.value(text(2)), Some("Edited third"));
}

#[test]
fn all_elements_scroll_to_an_invalid_maximum_and_keep_the_actions_visible() {
    use daedalus_ui::settings::ElementCardControl as Card;

    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Editor".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Widget");
    dialog.activate(CustomElements);
    for _ in 0..14 {
        dialog.activate(CustomElementAddStatus);
    }
    dialog.activate(CustomElementAddProgress);
    dialog.activate(ToggleAllWidgetElements);
    let maximum = ElementCard(14, Card::Maximum);
    dialog.set_value(maximum, "0");
    dialog.activate(CustomAppearance);
    assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
    assert_eq!(dialog.focus, maximum);
    let layout = dialog.layout(dialog.modal_rect(350., 650., 1.), 1.);
    assert!(layout.scrollbar.is_some());
    assert!(
        layout
            .controls
            .iter()
            .any(|(control, _)| *control == maximum)
    );
    assert!(
        layout
            .controls
            .iter()
            .any(|(control, _)| *control == CustomSave)
    );
    assert!(!layout.element_cards.iter().any(|(index, _)| *index == 0));
}

#[test]
fn settings_saves_ordered_elements_through_advanced_and_template_edits() {
    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Editor".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomPublish, "checks");
    dialog.set_value(CustomUrl, "https://example.invalid");
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomElements)
    );
    dialog.activate(CustomElements);
    dialog.activate(CustomElementAddStatus);
    dialog.activate(CustomElementAddLabel);
    dialog.set_value(CustomElementText, "Build checks");
    dialog.activate(CustomElementEarlier);
    dialog.activate(CustomElementAddCounter);
    dialog.set_value(CustomElementField, "passed");
    dialog.activate(CustomElementAddProgress);
    dialog.set_value(CustomElementField, "passed");
    dialog.set_value(CustomElementCaption, "Coverage");
    for invalid_maximum in ["0", "9223372036854775808"] {
        dialog.set_value(CustomElementMax, invalid_maximum);
        dialog.activate(CustomEditorDefinition);
        dialog.set_value(CustomName, "Build");
        assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
        assert!(dialog.error.as_deref().unwrap().contains("maximum"));
        dialog.activate(CustomElements);
        dialog.activate(CustomElementNext);
        dialog.activate(CustomElementNext);
        dialog.activate(CustomElementNext);
    }
    dialog.set_value(CustomElementMax, "20");
    dialog.activate(CustomElementAddButton);
    dialog.activate(CustomElementAddLabel);
    dialog.activate(CustomElementRemove);
    dialog.activate(CustomEditorDefinition);
    dialog.set_value(CustomName, "");
    dialog.activate(CustomAdvanced);
    dialog.activate(CustomOpenDefinition);
    dialog.activate(CustomApplyDefinition);
    dialog.activate(CustomEditorDefinition);
    dialog.set_value(CustomName, "Build");

    dialog
        .custom
        .accept_template_library(WidgetLibrary::default());
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSaveTemplate) else {
        panic!("expected the template library update")
    };
    let ClientMessage::UpdateWidgetTemplates { templates, .. } = *request else {
        panic!("expected widget templates")
    };
    let definition = &templates[0].definition;
    let field = WidgetField {
        source: "main".into(),
        field: "passed".into(),
        label: None,
    };
    assert_eq!(
        definition.display.elements,
        [
            WidgetElement::Label {
                text: "Build checks".into()
            },
            WidgetElement::Status,
            WidgetElement::Counter {
                field: field.clone()
            },
            WidgetElement::Progress {
                field: WidgetField {
                    label: Some("Coverage".into()),
                    ..field
                },
                max: 20,
            },
            WidgetElement::Button {
                action: definition.actions[0].id.clone()
            },
        ]
    );
    assert_eq!(
        definition.sources[0].source,
        WidgetSource::Published {
            key: "checks".into()
        }
    );
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSave) else {
        panic!("expected the workspace update")
    };
    let ClientMessage::UpdateWorkbench { document, .. } = *request else {
        panic!("expected a saved workspace")
    };
    assert_eq!(document.widgets[0].definition.as_ref(), Some(definition));

    dialog.custom.library.templates = templates;
    dialog.activate(CustomBack);
    dialog.activate(CustomNew);
    dialog.activate(CustomTemplate);
    dialog.activate(ChooseWidgetTemplate(Some(0)));
    dialog.activate(LoadWidgetTemplate);
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSave) else {
        panic!("expected the workspace update")
    };
    let ClientMessage::UpdateWorkbench { document, .. } = *request else {
        panic!("expected a saved workspace")
    };
    assert!(document.widgets[0].definition.is_none());
    assert_eq!(
        document.widget_definition(&document.widgets[0]),
        Some(&dialog.custom.library.templates[0].definition)
    );
}

#[test]
fn appearance_form_validates_and_preserves_widget_edits() {
    fn control(dialog: &SettingsDialog, label: &str) -> daedalus_ui::settings::Control {
        dialog
            .control_order()
            .find(|&control| dialog.label(control).trim_end() == label)
            .unwrap_or_else(|| panic!("missing {label} in {}", dialog.heading()))
    }

    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.state = Some(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Editor".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Build");
    let appearance = control(&dialog, "Appearance");
    dialog.activate(appearance);

    let accent = control(&dialog, "Accent (#RRGGBB)");
    let width = control(&dialog, "Width (px)");
    let icon = control(&dialog, "Icon");
    let style = control(&dialog, "Button");
    let density = control(&dialog, "Spacious");
    let surface = control(&dialog, "Flat");
    let status = control(&dialog, "Light only");
    for label in ["Badge", "Standard", "Automatic", "Light + text"] {
        assert!(dialog.page_selected(control(&dialog, label)));
    }
    let back = control(&dialog, "Definition");
    dialog.set_value(accent, "purple");
    dialog.activate(back);
    assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
    assert_eq!(dialog.heading(), "Appearance");
    assert_eq!(dialog.focus, accent);
    assert_eq!(dialog.invalid_field, Some(accent));
    assert!(dialog.error.as_deref().unwrap().contains("#RRGGBB"));

    dialog.set_value(accent, "#3e62ff");
    for invalid in ["109", "1025", "wide"] {
        dialog.set_value(width, invalid);
        assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
        assert_eq!(dialog.focus, width);
        assert!(dialog.error.as_deref().unwrap().contains("110–1024"));
    }

    dialog.set_value(width, "232");
    dialog.set_value(icon, "◆");
    dialog.activate(style);
    dialog.activate(density);
    dialog.activate(surface);
    dialog.activate(status);
    for selected in [style, density, surface, status] {
        assert!(dialog.page_selected(selected));
    }
    dialog.activate(back);
    dialog.activate(CustomAdvanced);
    dialog.activate(CustomOpenDefinition);
    dialog.activate(CustomApplyDefinition);
    dialog.activate(CustomEditorDefinition);

    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomPreview) else {
        panic!("expected widget preview")
    };
    let ClientMessage::PreviewWidget { definition, .. } = *request else {
        panic!("expected a widget definition")
    };
    assert_eq!(definition.display.icon.as_deref(), Some("◆"));
    assert_eq!(definition.display.style, WidgetStyle::Button);
    assert_eq!(
        serde_json::to_value(&definition.display.appearance).unwrap(),
        serde_json::json!({
            "accent": "#3e62ff",
            "width": 232,
            "density": "spacious",
            "surface": "flat",
            "status": "light"
        })
    );
    dialog
        .custom
        .accept_template_library(WidgetLibrary::default());
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSaveTemplate) else {
        panic!("expected a template library update")
    };
    let ClientMessage::UpdateWidgetTemplates { templates, .. } = *request else {
        panic!("expected widget templates")
    };
    assert_eq!(templates[0].definition, definition);

    dialog.custom.accept_template_library(WidgetLibrary {
        revision: 1,
        templates,
    });
    dialog.activate(CustomBack);
    // Saving a template copy leaves the workspace widget draft unsaved.
    assert_eq!(
        dialog.widget_exit_prompt(),
        Some("Discard unsaved changes?")
    );
    dialog.activate(CustomDiscardDraft);
    dialog.activate(CustomNew);
    dialog.activate(CustomTemplate);
    dialog.activate(ChooseWidgetTemplate(Some(0)));
    dialog.activate(LoadWidgetTemplate);
    dialog.activate(appearance);
    assert_eq!(dialog.value(accent), Some("#3e62ff"));
    assert_eq!(dialog.value(width), Some("232"));
    assert_eq!(dialog.value(icon), Some("◆"));
    for selected in [style, density, surface, status] {
        assert!(dialog.page_selected(selected));
    }
    dialog.set_value(accent, "");
    dialog.set_value(width, "");
    dialog.set_value(icon, "");
    let SettingsAction::Workbench { request, .. } = dialog.activate(CustomSave) else {
        panic!("expected the workspace update")
    };
    let ClientMessage::UpdateWorkbench { document, .. } = *request else {
        panic!("expected a saved workspace")
    };
    let display = &document.widgets[0].definition.as_ref().unwrap().display;
    assert_eq!(display.icon, None);
    assert_eq!(display.appearance.accent, None);
    assert_eq!(display.appearance.width, None);
    assert_eq!(
        display.appearance.density,
        definition.display.appearance.density
    );
}

#[test]
fn widget_details_keep_every_action_in_one_scrollable_list() {
    use winit::keyboard::{Key, NamedKey};

    let mut definition = WidgetDefinition {
        actions: (0..14)
            .map(|index| NamedAction {
                id: format!("action-{index}"),
                label: format!("Action {index}"),
                action: WidgetAction::Diff,
            })
            .collect(),
        ..Default::default()
    };
    let field = WidgetField {
        source: "checks".into(),
        field: "passed".into(),
        label: Some("Tests".into()),
    };
    definition.display.elements = vec![
        WidgetElement::Label {
            text: "Build checks".into(),
        },
        WidgetElement::Status,
        WidgetElement::Counter {
            field: field.clone(),
        },
        WidgetElement::Progress { field, max: 20 },
        WidgetElement::Button {
            action: "action-5".into(),
        },
    ];
    definition
        .display
        .elements
        .extend((6..14).map(|index| WidgetElement::Button {
            action: format!("action-{index}"),
        }));
    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom = editor(widget(definition));
    dialog.open_custom_page();
    assert!(dialog.open_widget_report(0));
    dialog.custom.preview = Some(WidgetResult {
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: vec![("Log".into(), "Done".into())],
        observed_keys: Default::default(),
        element_values: [("checks".into(), [("passed".into(), "7".into())].into())].into(),
    });
    let controls: Vec<_> = dialog.control_order().collect();
    let lines: Vec<_> = controls
        .iter()
        .filter(|control| matches!(control, CustomDetail(_)))
        .map(|control| dialog.label(*control))
        .collect();
    assert_eq!(
        lines,
        [
            "Build checks",
            "Status · Ready (OK)",
            "Tests · 7",
            "Tests · 7 / 20",
            "Log · Done"
        ]
    );
    let actions: Vec<_> = controls
        .iter()
        .filter_map(|control| match control {
            CustomViewAction(index) => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(actions, [5, 6, 7, 8, 9, 10, 11, 12, 13, 0, 1, 2, 3, 4]);

    let (width, height, dpi) = (640., 480., 1.);
    let visible_last_action = |dialog: &SettingsDialog| {
        dialog
            .layout(dialog.modal_rect(width, height, dpi), dpi)
            .controls
            .into_iter()
            .find_map(|(control, rect)| (control == CustomViewAction(4)).then_some(rect))
    };
    assert!(visible_last_action(&dialog).is_none());
    let mut visited = Vec::new();
    for _ in 0..controls.len() {
        let layout = dialog.layout(dialog.modal_rect(width, height, dpi), dpi);
        for (control, _) in layout.controls {
            if let CustomViewAction(index) = control
                && !visited.contains(&index)
            {
                visited.push(index);
            }
        }
        if visible_last_action(&dialog).is_some() {
            break;
        }
        assert!(dialog.scroll_output_key(&Key::Named(NamedKey::ArrowDown), width, height, dpi));
    }
    assert_eq!(visited, actions);
    assert_eq!(dialog.focus, CloseSettings);
    let rect = visible_last_action(&dialog).expect("last action after scrolling");
    let SettingsAction::Workbench { request, .. } = dialog.click(
        rect.x + rect.width * 0.5,
        rect.y + rect.height * 0.5,
        width,
        height,
        dpi,
    ) else {
        panic!("expected the last widget action");
    };
    assert!(
        matches!(*request, ClientMessage::InvokeWidgetAction { action, .. } if action == "action-4")
    );
}

#[test]
fn widget_details_update_visible_readings_when_composition_shrinks() {
    let mut definition = WidgetDefinition::default();
    definition.display.elements = (1..=9)
        .map(|index| WidgetElement::Label {
            text: format!("Element {index}"),
        })
        .collect();
    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom = editor(widget(definition));
    dialog.open_custom_page();
    assert!(dialog.custom.open_details(0));
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomDetail(8))
    );

    let mut snapshot = dialog.custom.state.clone().unwrap();
    snapshot.revision += 1;
    dialog.custom.accept_snapshot(snapshot.clone());
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomDetail(8))
    );

    snapshot.revision += 1;
    snapshot.document.widgets[0]
        .definition
        .as_mut()
        .unwrap()
        .display
        .elements
        .truncate(1);
    dialog.custom.accept_snapshot(snapshot);
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomDetail(0))
    );
    assert_eq!(dialog.label(CustomDetail(0)), "Element 1");
}

#[test]
fn widget_details_remain_visible_when_cached_results_shrink() {
    let mut dialog = SettingsDialog::default();
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom = editor(widget(WidgetDefinition::default()));
    dialog.open_custom_page();
    assert!(dialog.custom.open_details(0));

    let result = |line_count| WidgetResult {
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: vec![(
            "Log".into(),
            (1..=line_count)
                .map(|index| format!("Line {index}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )],
        observed_keys: Default::default(),
        element_values: Default::default(),
    };
    dialog.update_widget_detail_result(result(17));
    let (width, height, dpi) = (600., 480., 1.);
    let visible = |dialog: &SettingsDialog, control| {
        dialog
            .layout(dialog.modal_rect(width, height, dpi), dpi)
            .controls
            .iter()
            .any(|&(candidate, _)| candidate == control)
    };
    dialog.scroll_at(-100, width, height, dpi);
    assert!(visible(&dialog, CustomDetail(16)));

    dialog.update_widget_detail_result(result(10));
    assert!(visible(&dialog, CustomDetail(8)));
    assert_eq!(dialog.label(CustomDetail(8)), "Line 9");

    dialog.update_widget_detail_result(result(1));
    assert!(visible(&dialog, CustomDetail(0)));
    assert_eq!(dialog.label(CustomDetail(0)), "Log · Line 1");
}
