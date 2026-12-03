use super::*;
use crate::settings::{Control, SettingsAction, SettingsDialog};
use daedalus_proto::workbench::{NamedSource, WidgetSource, WidgetTemplate, WorkspaceDocument};

fn snapshot(revision: u64, ids: &[&str]) -> WorkbenchState {
    let mut document = WorkspaceDocument::new("Workbench".into());
    document.widgets = ids
        .iter()
        .map(|id| WidgetInstance {
            id: (*id).into(),
            name: (*id).into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition::default()),
        })
        .collect();
    WorkbenchState {
        revision,
        document,
        repo_baseline: None,
    }
}

#[test]
fn widget_template_selection_checks_the_reviewed_definition_and_unlinks_without_losing_edits() {
    let template = WidgetTemplate {
        id: "health".into(),
        name: "Library health".into(),
        definition: WidgetDefinition::default(),
    };
    let mut embedded = template.clone();
    embedded.name = "Workspace health".into();
    let mut state = snapshot(1, &[]);
    state.document.templates.push(embedded.clone());
    let mut editor = WidgetEditor::default();
    editor.accept_snapshot(state.clone());
    editor.accept_template_library(WidgetLibrary {
        revision: 1,
        templates: vec![template],
    });
    editor.create();
    assert_eq!(
        editor.widget_template_options().collect::<Vec<_>>(),
        [&embedded]
    );
    editor.stage_widget_template(Some(0));
    state.revision += 1;
    state.document.templates[0].name = "Updated workspace health".into();
    editor.accept_snapshot(state);
    assert!(
        editor
            .load_widget_template()
            .unwrap_err()
            .contains("changed")
    );
    let draft = editor.draft.as_ref().unwrap();
    assert!(draft.widget.template.is_none());
    assert!(draft.widget.name.is_empty());

    editor.stage_widget_template(Some(0));
    editor.load_widget_template().unwrap();
    let draft = editor.draft.as_mut().unwrap();
    assert_eq!(draft.widget.name, "Updated workspace health");
    assert_eq!(draft.widget.template.as_deref(), Some("health"));
    draft.summary = "scope=Current scope".into();
    let summary = draft.summary.clone();
    editor.stage_widget_template(None);
    editor.load_widget_template().unwrap();
    let draft = editor.draft.as_ref().unwrap();
    assert!(draft.widget.template.is_none());
    assert!(draft.template.is_none());
    assert_eq!(draft.summary, summary);
}

#[test]
fn draft_exit_reversions_ignore_inactive_quick_fields() {
    let mut editor = WidgetEditor::default();
    editor.accept_snapshot(snapshot(1, &["Health"]));
    editor.edit();
    let draft = editor.draft.as_mut().unwrap();
    draft.open_advanced_fields().unwrap();
    let field = AdvancedField::Sources;
    *draft.advanced_fields.as_mut().unwrap().value_mut(field) =
        r#"[{"id":"health","kind":"published","key":"ci.health"}]"#.into();
    draft.commit_advanced_fields().unwrap();
    draft.advanced_fields = None;
    assert_eq!(draft.publish_key, "ci.health");
    assert!(draft.has_unsaved_edits());
    draft.open_advanced_fields().unwrap();
    *draft.advanced_fields.as_mut().unwrap().value_mut(field) = "[]".into();
    assert_eq!(draft.publish_key, "ci.health");
    assert!(!draft.has_unsaved_edits());
}

#[test]
fn draft_exit_protects_inheritance_restoration_and_deleted_widget_copies() {
    let mut state = snapshot(1, &["Health"]);
    state.document.widgets[0].template = Some("health-template".into());
    state.document.templates.push(WidgetTemplate {
        id: "health-template".into(),
        name: "Health".into(),
        definition: WidgetDefinition::default(),
    });
    let mut editor = WidgetEditor::default();
    editor.accept_snapshot(state.clone());
    editor.edit();
    assert!(!editor.draft.as_ref().unwrap().has_unsaved_edits());
    editor.load_widget_template().unwrap();
    assert!(editor.draft.as_ref().unwrap().has_unsaved_edits());

    editor.edit();
    state.revision += 1;
    state.document.widgets.clear();
    editor.accept_snapshot(state);
    assert!(!editor.draft.as_ref().unwrap().has_unsaved_edits());
    assert_eq!(editor.reload_widget_draft(), Some(false));
    assert!(editor.draft.as_ref().unwrap().has_unsaved_edits());
}

#[test]
fn widget_chooser_scrolls_directly_to_later_entries_and_keeps_focus_by_identity() {
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.open_custom_page();
    let names = [
        "Build", "Checks", "Health", "Worktree", "Lint", "Release", "Preview", "Deploy",
    ];
    dialog.accept_widget_snapshot(snapshot(1, &names));
    let choices: Vec<_> = dialog
        .control_order()
        .filter_map(|control| match control {
            Control::SelectWidget(index) => Some(index),
            _ => None,
        })
        .collect();
    assert_eq!(choices, (0..names.len()).collect::<Vec<_>>());

    let (width, height) = (350., 650.);
    let rect = |dialog: &SettingsDialog, control| {
        dialog
            .layout(dialog.modal_rect(width, height, 1.), 1.)
            .controls
            .into_iter()
            .find_map(|(candidate, area)| (candidate == control).then_some(area))
    };
    dialog.set_focus(Control::SelectWidget(0));
    let first = rect(&dialog, Control::SelectWidget(0)).unwrap();
    let second = rect(&dialog, Control::SelectWidget(1)).unwrap();
    assert_eq!(first.x, second.x);
    assert!(first.bottom() <= second.y);
    assert!(rect(&dialog, Control::SelectWidget(7)).is_none());
    for index in 1..names.len() {
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, Control::SelectWidget(index));
        assert!(rect(&dialog, dialog.focus).is_some());
    }
    assert_eq!(dialog.custom.selected().unwrap().id, "Build");
    assert!(rect(&dialog, Control::SelectWidget(0)).is_none());

    let mut reordered = names;
    reordered.swap(5, 7);
    dialog.accept_widget_snapshot(snapshot(2, &reordered));
    assert_eq!(dialog.focus, Control::SelectWidget(5));
    assert_eq!(dialog.label(dialog.focus), "Deploy");
    dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
    dialog.activate(Control::CustomEdit);
    assert_eq!(dialog.custom.draft.as_ref().unwrap().widget.id, "Deploy");
    dialog.activate(Control::CustomBack);
    dialog.set_focus(Control::SelectWidget(5));
    let remaining: Vec<_> = reordered
        .into_iter()
        .filter(|name| *name != "Deploy")
        .collect();
    dialog.accept_widget_snapshot(snapshot(3, &remaining));
    assert_eq!(dialog.focus, Control::CustomNew);
    assert!(dialog.custom.selected().is_none());
}

#[test]
fn decompose_widget_remove_keeps_its_target_across_snapshot_changes() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.open_custom_page();
    dialog.custom.accept_snapshot(snapshot(1, &["a", "b"]));
    dialog.activate(Control::SelectWidget(1));
    dialog.custom.accept_snapshot(snapshot(2, &["c", "a", "b"]));

    let SettingsAction::Workbench { request, .. } = dialog.activate(Control::CustomRemove) else {
        panic!("expected widget removal");
    };
    let ClientMessage::UpdateWorkbench {
        revision, document, ..
    } = *request
    else {
        panic!("expected workbench update");
    };
    assert_eq!(revision, 2);
    assert_eq!(
        document
            .widgets
            .iter()
            .map(|widget| widget.id.as_str())
            .collect::<Vec<_>>(),
        ["c", "a"]
    );

    dialog.custom.accept_snapshot(snapshot(3, &["a"]));
    assert!(dialog.custom.selected().is_none());
    assert!(matches!(
        dialog.activate(Control::CustomRemove),
        SettingsAction::None
    ));
    dialog.activate(Control::SelectWidget(0));
    assert_eq!(dialog.custom.selected().unwrap().id, "a");
}

#[test]
fn decompose_widget_metadata_preserves_template_inheritance() {
    let mut state = snapshot(1, &["widget"]);
    let definition = WidgetDefinition {
        sources: vec![NamedSource {
            id: "main".into(),
            source: WidgetSource::Published {
                key: "before".into(),
            },
        }],
        ..Default::default()
    };
    state.document.templates.push(WidgetTemplate {
        id: "shared".into(),
        name: "Shared".into(),
        definition,
    });
    let widget = &mut state.document.widgets[0];
    widget.template = Some("shared".into());
    widget.definition = None;
    let mut editor = WidgetEditor::default();
    editor.accept_snapshot(state);
    editor.edit();
    let draft = editor.draft.as_mut().unwrap();
    draft.widget.name = "Renamed".into();
    draft.widget.pinned = false;

    let ClientMessage::UpdateWorkbench { mut document, .. } =
        editor.save(WorkspaceId::new()).unwrap()
    else {
        panic!("expected workbench update");
    };
    assert_eq!(document.widgets[0].name, "Renamed");
    assert!(!document.widgets[0].pinned);
    assert!(document.widgets[0].definition.is_none());
    let changed = &mut document.templates[0].definition;
    changed.sources[0].source = WidgetSource::Published {
        key: "changed".into(),
    };
    assert_eq!(
        document.widget_definition(&document.widgets[0]),
        Some(&document.templates[0].definition)
    );

    let draft = editor.draft.as_mut().unwrap();
    draft.publish_key = "override".into();
    draft.change_source = true;
    let ClientMessage::UpdateWorkbench { document, .. } = editor.save(WorkspaceId::new()).unwrap()
    else {
        panic!("expected workbench update");
    };
    let source = &document.widgets[0].definition.as_ref().unwrap().sources[0].source;
    assert!(matches!(source, WidgetSource::Published { key } if key == "override"));
}

#[test]
fn a_widget_save_cannot_rebase_over_an_external_template_change() {
    let mut baseline = snapshot(1, &["widget"]);
    baseline.document.widgets[0].template = Some("shared".into());
    baseline.document.widgets[0].definition = None;
    baseline.document.templates.push(WidgetTemplate {
        id: "shared".into(),
        name: "Shared".into(),
        definition: WidgetDefinition::default(),
    });
    let mut editor = WidgetEditor::default();
    editor.accept_snapshot(baseline);
    editor.edit();
    editor.draft.as_mut().unwrap().widget.name = "Submitted".into();
    let workspace = WorkspaceId::new();
    let request = editor.save(workspace).unwrap();
    let token = editor.start_widget_save(&request).unwrap();
    let ClientMessage::UpdateWorkbench { document, .. } = request else {
        panic!("expected widget save");
    };
    let accepted = WorkbenchState {
        revision: 2,
        document,
        repo_baseline: None,
    };
    editor.draft.as_mut().unwrap().widget.name = "Local draft".into();
    let mut external = accepted.clone();
    external.revision = 3;
    external.document.templates[0].definition.display.icon = Some("new icon".into());
    editor.accept_snapshot(external);

    assert!(matches!(
        editor.finish_widget_save(token, &accepted),
        Some(WidgetSaveOutcome::Changed)
    ));
    assert_eq!(editor.draft.as_ref().unwrap().widget.name, "Local draft");
    assert!(!editor.is_saving_widget());
    assert!(
        editor
            .save(workspace)
            .unwrap_err()
            .contains("workspace changed")
    );

    editor.edit();
    editor.draft.as_mut().unwrap().widget.name = "Reopened draft".into();
    assert!(editor.finish_widget_save(token, &accepted).is_none());
    assert_eq!(editor.draft.as_ref().unwrap().widget.name, "Reopened draft");
}
