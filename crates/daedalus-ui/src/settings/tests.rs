use super::*;
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::workbench::{WidgetDensity, WidgetStyle, WidgetSurface};
use daedalus_proto::{PaneRole, StatusLevel};
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[test]
fn compact_preferences_scroll_from_the_close_button() {
    let mut dialog = SettingsDialog::default();
    dialog.begin_local_preferences();
    dialog.set_focus(CloseSettings);
    assert_eq!(dialog.focus, CloseSettings);
    let (width, height, dpi) = (400., 330., 1.);
    let modal = dialog.modal_rect(width, height, dpi);
    let top = dialog.layout(modal, dpi);
    let initial_thumb = top
        .scrollbar
        .expect("Preferences scroll in a short window")
        .1;

    assert!(dialog.scroll_output_key(&Key::Named(NamedKey::PageDown), width, height, dpi));
    let page = dialog.layout(modal, dpi);
    assert!(page.scrollbar.unwrap().1.y > initial_thumb.y);
    assert!(dialog.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
    let end = dialog.layout(modal, dpi);
    assert_eq!(end.first_row, end.max_first_row);
    assert!(dialog.scroll_output_key(&Key::Named(NamedKey::PageUp), width, height, dpi));
    assert!(dialog.layout(modal, dpi).first_row < end.first_row);
    assert!(dialog.scroll_output_key(&Key::Named(NamedKey::Home), width, height, dpi));
    assert_eq!(dialog.layout(modal, dpi).scrollbar, top.scrollbar);
    assert_eq!(dialog.focus, CloseSettings);

    dialog.set_focus(PreferenceFont);
    assert!(!dialog.scroll_output_key(&Key::Named(NamedKey::End), width, height, dpi));
}

#[test]
fn widget_editor_reserves_footer_space_only_for_feedback() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    let modal = dialog.modal_rect(320., 640., 1.);
    let idle = dialog.layout(modal, 1.);
    assert_eq!(idle.hint.height, 0.);
    assert!((modal.bottom() - idle.hint.y - 50. * idle.unit).abs() < 0.001);
    let action = |layout: &SettingsLayout, control| {
        layout
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1
    };
    assert!(action(&idle, CustomPreview).y > idle.hint.y);

    dialog.error = Some("Preview failed.".into());
    let feedback = dialog.layout(modal, 1.);
    assert_eq!(feedback.unit, idle.unit);
    assert!(idle.hint.y - feedback.hint.y >= 30. * feedback.unit);
    assert!(feedback.hint.height > 0.);
    assert!(feedback.hint.bottom() <= action(&feedback, CustomPreview).y);
    for control in [CustomBack, CustomPreview, CustomSave] {
        assert_eq!(action(&feedback, control), action(&idle, control));
    }
    dialog.error = None;
    assert_eq!(dialog.layout(modal, 1.).hint, idle.hint);
}

#[test]
fn widget_editor_uses_its_own_section_rail_and_keeps_draft_when_switching() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    let nav = |dialog: &SettingsDialog| {
        dialog
            .control_order()
            .filter(|control| control.is_settings_navigation())
            .collect::<Vec<_>>()
    };
    let parents = nav(&dialog);
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Build");
    let pages = nav(&dialog);
    assert_eq!(
        pages
            .iter()
            .map(|&page| dialog.label(page))
            .collect::<Vec<_>>(),
        ["Definition", "Appearance", "Elements", "Advanced"]
    );
    assert_eq!(dialog.dialog_title(), "New widget");
    assert!(dialog.page_selected(pages[0]));
    for width in [320., 420., 1050.] {
        let layout = dialog.layout(dialog.modal_rect(width, 800., 1.), 1.);
        let bounds = |control| {
            layout
                .controls
                .iter()
                .find(|(kind, _)| *kind == control)
                .unwrap()
                .1
        };
        assert_eq!(layout.section.height, 22. * layout.unit);
        if width < 500. {
            assert!((layout.section.x - layout.modal.x - 13. * layout.unit).abs() < 0.001);
            assert!(bounds(CustomTemplate).bottom() < bounds(LoadWidgetTemplate).y);
            assert!(bounds(LoadWidgetTemplate).bottom() < bounds(CustomPin).y);
        }
        for control in [
            CustomEditorDefinition,
            CustomAdvanced,
            CustomBack,
            CustomPreview,
            CustomSave,
        ] {
            assert_eq!(
                bounds(control).height,
                crate::geometry::BUTTON_HEIGHT * layout.unit
            );
        }
        assert_eq!(
            bounds(CustomExecutable).height,
            crate::geometry::FIELD_HEIGHT * layout.unit
        );
        assert!(
            !layout
                .controls
                .iter()
                .any(|(control, _)| *control == CustomPublish)
        );
        let (left, right) = (bounds(CustomInterval), bounds(CustomOutput));
        if width < 500. {
            assert_eq!(left.x, right.x);
            assert!(left.bottom() <= right.y);
        } else {
            assert_eq!(left.y, right.y);
            assert!(left.right() <= right.x);
        }
    }
    for (index, &page) in pages.iter().enumerate() {
        dialog.activate(page);
        assert!(dialog.page_selected(page));
        assert_eq!(dialog.value(CustomName), Some("Build"));
        for (w, h) in [(1050., 800.), (320., 460.)] {
            let layout = dialog.layout(dialog.modal_rect(w, h, 1.), 1.);
            assert_eq!(layout.title.height, crate::geometry::MODAL_HEADER_HEIGHT);
            if w > 1000. {
                let rail = layout.rail.unwrap();
                assert_eq!(rail.width, 186.);
                assert_eq!(rail.y - layout.modal.y, 51.);
            }
            assert_eq!(
                layout
                    .controls
                    .iter()
                    .filter(|(control, rect)| {
                        control.is_settings_navigation()
                            && (rect.right() <= layout.section.x
                                || rect.bottom() <= layout.section.y)
                    })
                    .count(),
                pages.len(),
                "section {index} at {w}px"
            );
        }
    }
    dialog.activate(CustomOpenDefinition);
    dialog.set_value(CustomDefinition, "{ invalid");
    dialog.activate(pages[1]);
    assert!(dialog.page_selected(pages[3]));
    assert_eq!(dialog.focus, CustomDefinition);
    assert_eq!(dialog.value(CustomDefinition), Some("{ invalid"));
    assert!(dialog.error.is_some());
    dialog.activate(CustomDiscardDefinition);
    assert!(dialog.page_selected(pages[3]));
    dialog.activate(CustomOpenDefinition);
    dialog.activate(CustomApplyDefinition);
    assert!(dialog.page_selected(pages[3]));
    dialog.activate(CustomBack);
    assert_eq!(dialog.focus, CustomKeepEditing);
    dialog.activate(CustomDiscardDraft);
    assert_eq!(dialog.dialog_title(), "Workspace settings");
    assert_eq!(nav(&dialog), parents);
}

#[test]
fn widget_and_template_exit_confirm_only_when_the_draft_changes() {
    use daedalus_proto::workbench::{
        WidgetInstance, WidgetLibrary, WidgetTemplate, WorkbenchState, WorkspaceDocument,
    };

    for entry in [
        CustomNew,
        CustomEdit,
        NewLibraryTemplate,
        EditLibraryTemplate,
    ] {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.custom_supported = true;
        dialog.widget_workspace = Some(WorkspaceId::new());
        let mut document = WorkspaceDocument::new("Project".into());
        document.widgets.push(WidgetInstance {
            id: "original".into(),
            name: "Original widget".into(),
            pinned: true,
            template: None,
            definition: Some(Default::default()),
        });
        dialog.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
        dialog.receive_template_library(WidgetLibrary {
            revision: 1,
            templates: vec![WidgetTemplate {
                id: "test".into(),
                name: "Original template".into(),
                definition: Default::default(),
            }],
        });
        let parent = if matches!(entry, CustomNew | CustomEdit) {
            CustomWidgetsPage
        } else {
            TemplatesPage
        };
        dialog.activate(parent);
        if entry == EditLibraryTemplate {
            dialog.activate(SelectTemplate(0));
        }
        dialog.activate(entry);
        assert!(dialog.widget_editor_page().is_some(), "{entry:?}");
        dialog.activate(CustomAppearance);
        dialog.activate(CustomElements);
        dialog.activate(CustomAdvanced);
        dialog.activate(CustomEditorDefinition);
        dialog.activate(CustomBack);
        assert!(dialog.widget_editor_page().is_none(), "{entry:?}");

        dialog.activate(entry);
        dialog.set_value(CustomName, "Unsaved draft");
        dialog.activate(CustomBack);
        assert_eq!(
            dialog.widget_exit_prompt(),
            Some("Discard unsaved changes?")
        );
        assert_eq!(dialog.focus, CustomKeepEditing);
        assert_eq!(dialog.value(CustomName), Some("Unsaved draft"));
        assert!(!dialog.enabled(CustomName));
        assert!(!dialog.enabled(CustomSave));
        let (width, height) = (320., 460.);
        let layout = dialog.layout(dialog.modal_rect(width, height, 1.), 1.);
        assert_eq!(
            layout
                .controls
                .iter()
                .filter(|(control, _)| dialog.enabled(*control))
                .map(|(control, _)| *control)
                .collect::<Vec<_>>(),
            [CustomKeepEditing, CustomDiscardDraft]
        );

        dialog.activate(CustomKeepEditing);
        assert_eq!(dialog.focus, CustomBack);
        dialog.set_focus(CustomName);
        dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
        dialog.key(&Key::Named(NamedKey::ArrowRight), ModifiersState::empty());
        let selection = dialog.selection(CustomName);
        assert_eq!(selection, 1..1);
        let escape = Key::Named(NamedKey::Escape);
        dialog.key(&escape, ModifiersState::empty());
        assert_eq!(dialog.focus, CustomKeepEditing);
        dialog.key(&escape, ModifiersState::empty());
        assert_eq!(dialog.focus, CustomName);
        assert_eq!(dialog.selection(CustomName), selection);
        assert_eq!(dialog.value(CustomName), Some("Unsaved draft"));

        dialog.activate(CustomAdvanced);
        dialog.set_value(CustomAdvancedField(AdvancedField::Sources), "[invalid");
        dialog.key(&escape, ModifiersState::empty());
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, CustomDiscardDraft);
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
        assert!(dialog.widget_editor_page().is_none(), "{entry:?}");
        assert!(dialog.page_selected(parent));
    }
}

#[test]
fn widget_exit_protects_output_choice_without_an_executable() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.activate(CustomOutput);
    dialog.activate(ChooseWidgetOutput(WidgetOutputChoice::Json));
    dialog.activate(CustomBack);
    assert_eq!(dialog.focus, CustomKeepEditing);
}

#[test]
fn advanced_widget_definition_edits_multiple_lines_and_returns_to_invalid_json() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "JSON health");
    dialog.activate(CustomAdvanced);
    assert!(
        !dialog
            .control_order()
            .any(|control| control == CustomDefinition),
        "Advanced should open the structured fields before the full JSON editor"
    );
    let actions = CustomAdvancedField(AdvancedField::Actions);
    let modal = dialog.modal_rect(900., 720., 1.);
    let structured = dialog.layout(modal, 1.);
    let action_rect = structured
        .controls
        .iter()
        .find(|(kind, _)| *kind == actions)
        .unwrap()
        .1;
    assert_eq!(action_rect.bottom(), structured.hint.y);
    dialog.set_focus(actions);
    let focused = dialog.layout(modal, 1.);
    assert!(focused.first_row > 0);
    dialog.scroll_at(20, 900., 720., 1.);
    assert_eq!(dialog.layout(modal, 1.).first_row, 0);
    assert_eq!(dialog.focus, CustomAdvanced);
    dialog.activate(CustomOpenDefinition);
    assert!(dialog.value(CustomDefinition).unwrap().starts_with("{\n"));
    let compact = dialog.layout(dialog.modal_rect(320., 640., 1.), 1.);
    let bounds = |control| {
        compact
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1
    };
    let apply = bounds(CustomApplyDefinition);
    let save = bounds(CustomSave);
    assert_eq!(apply.height, crate::geometry::BUTTON_HEIGHT);
    assert_eq!(apply.y, bounds(CustomDiscardDefinition).y);
    assert_eq!(save.y, bounds(CustomPreview).y);
    assert!(bounds(CustomDefinition).bottom() <= apply.y);
    assert!(apply.bottom() < save.y);
    let layout = dialog.layout(dialog.modal_rect(940., 710., 1.), 1.);
    let panel = layout
        .controls
        .iter()
        .find(|(control, _)| *control == CustomDefinition)
        .unwrap()
        .1;
    assert!(panel.height >= 240.);
    assert!(panel.bottom() < layout.hint.y);
    dialog.activate(CustomAppearance);
    assert!(
        dialog.page_selected(CustomAppearance),
        "unchanged JSON should allow switching"
    );
    dialog.activate(CustomAdvanced);
    dialog.activate(CustomOpenDefinition);
    assert!(matches!(
        dialog.activate(CustomPreview),
        SettingsAction::Workbench { request, .. }
            if matches!(*request, daedalus_proto::ClientMessage::PreviewWidget { .. })
    ));
    assert!(dialog.page_selected(CustomAdvanced));
    dialog.activate(CustomOpenDefinition);

    dialog.set_value(
        CustomDefinition,
        "{\r\n  \"display\": {\n    \"icon\": \"二\"\n  }\n}",
    );
    let raw = dialog.value(CustomDefinition).unwrap().to_owned();
    assert!(raw.contains("\r\n"));
    let key = |dialog: &mut SettingsDialog, key, mods| dialog.key(&Key::Named(key), mods);
    key(&mut dialog, NamedKey::Home, ModifiersState::CONTROL);
    key(&mut dialog, NamedKey::ArrowDown, ModifiersState::empty());
    assert_eq!(dialog.selection(CustomDefinition), 3..3);
    key(&mut dialog, NamedKey::End, ModifiersState::empty());
    key(&mut dialog, NamedKey::Enter, ModifiersState::empty());
    assert!(
        dialog
            .value(CustomDefinition)
            .unwrap()
            .contains("{\n\n    \"icon\"")
    );
    let lines = (1..=28)
        .map(|row| format!("line {row}"))
        .collect::<Vec<_>>()
        .join("\n");
    dialog.set_value(CustomDefinition, &lines);
    key(&mut dialog, NamedKey::Home, ModifiersState::CONTROL);
    let before_scroll = dialog.selection(CustomDefinition);
    dialog.scroll_at(-4, 940., 710., 1.);
    assert_eq!(dialog.selection(CustomDefinition), before_scroll);
    assert!(
        dialog.multiline_display_lines(CustomDefinition, 60, panel.height)[0].contains("line 5")
    );
    key(&mut dialog, NamedKey::ArrowDown, ModifiersState::empty());
    assert!(
        dialog.multiline_display_lines(CustomDefinition, 60, panel.height)[0].contains("line 1")
    );
    dialog.set_value(CustomDefinition, "{\n  invalid");
    let before = dialog.value(CustomDefinition).unwrap().to_owned();
    assert!(matches!(
        key(&mut dialog, NamedKey::Escape, ModifiersState::empty()),
        SettingsAction::None
    ));
    for control in [CustomBack, CustomPreview, CustomSave] {
        assert!(matches!(dialog.activate(control), SettingsAction::None));
        assert!(dialog.page_selected(CustomAdvanced));
        assert_eq!(dialog.focus, CustomDefinition);
        assert_eq!(dialog.value(CustomDefinition), Some(before.as_str()));
    }

    dialog.activate(CustomApplyDefinition);
    assert_eq!(dialog.focus, CustomDefinition);
    assert_eq!(dialog.invalid_field, Some(CustomDefinition));
    assert_eq!(dialog.value(CustomDefinition), Some(before.as_str()));
    dialog.set_value(CustomDefinition, &raw);
    dialog.activate(CustomApplyDefinition);
    assert!(dialog.page_selected(CustomAdvanced));
    assert_eq!(dialog.value(CustomIcon), Some("二"));
    dialog.activate(CustomOpenDefinition);
    dialog.set_value(
        CustomDefinition,
        r#"{"display":{"appearance":{"accent":"not-a-color"}}}"#,
    );
    dialog.activate(CustomApplyDefinition);
    assert!(matches!(dialog.activate(CustomSave), SettingsAction::None));
    assert!(dialog.page_selected(CustomAppearance));
    assert_eq!(dialog.focus, CustomAccent);
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomAccent)
    );
}

#[test]
fn short_launch_preset_pickers_keep_options_open_when_scrolled() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.activate(AddAgent(DefaultAgent::Claude));
    let (width, height, dpi) = (320., 435., 1.);
    let modal = dialog.modal_rect(width, height, dpi);
    for trigger in [Role, ExecutablePreset] {
        dialog.set_focus(trigger);
        let layout = dialog.layout(modal, dpi);
        let (_, rect) = layout
            .controls
            .iter()
            .find(|(control, _)| *control == trigger)
            .unwrap();
        dialog.click(
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            width,
            height,
            dpi,
        );
        assert_eq!(dialog.picker_expanded(trigger), Some(true));
        dialog.scroll_at(-1, width, height, dpi);
        let layout = dialog.layout(modal, dpi);
        let (_, option) = layout
            .controls
            .iter()
            .find(|(control, _)| *control != trigger && control.picker() == Some(trigger))
            .unwrap_or_else(|| panic!("scroll closed {trigger:?}"));
        dialog.click(
            option.x + option.width * 0.5,
            option.y + option.height * 0.5,
            width,
            height,
            dpi,
        );
        assert_eq!(dialog.picker_expanded(trigger), Some(false));
    }
}

#[test]
fn settings_keeps_navigation_and_header_positions_across_pages() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    let nav = |layout: &SettingsLayout| {
        layout
            .controls
            .iter()
            .copied()
            .filter(|(control, _)| control.is_settings_navigation())
            .collect::<Vec<_>>()
    };
    for (w, h, dpi) in [
        (320., 460., 1.),
        (470., 600., 1.),
        (584., 640., 1.),
        (743., 640., 1.),
        (744., 640., 1.),
        (1050., 780., 1.),
        (1280., 920., 2.),
    ] {
        dialog.activate(AssignmentsPage);
        let original = dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
        let (_, close) = original
            .controls
            .iter()
            .find(|(control, _)| *control == CloseSettings)
            .copied()
            .unwrap();
        let unit = original.unit;
        if let Some(rail) = original.rail {
            let scoped = |scope| {
                original
                    .controls
                    .iter()
                    .find(|(control, _)| *control == scope)
                    .unwrap()
                    .1
            };
            let workspace = scoped(WorkspaceScopeHeading);
            let client = scoped(ClientScopeHeading);
            assert!(workspace.y < client.y);
            assert!(workspace.bottom() <= scoped(WorkspacePage).y);
            assert!(scoped(StatusPage).bottom() <= client.y);
            assert!(client.bottom() <= scoped(PreferencesPage).y);
            assert!((rail.x - original.modal.x - 13. * unit).abs() < 0.001);
            assert!((rail.y - original.title.bottom() - 13. * unit).abs() < 0.001);
            assert!((workspace.x - rail.x - 9. * unit).abs() < 0.001);
            assert!((workspace.y - rail.y - 9. * unit).abs() < 0.001);
        }
        for tab in [WidgetsPage, CustomWidgetsPage] {
            let (_, bounds) = nav(&original)
                .into_iter()
                .find(|(control, _)| *control == tab)
                .unwrap();
            dialog.click(
                bounds.x + bounds.width / 2.,
                bounds.y + bounds.height / 2.,
                w,
                h,
                dpi,
            );
            let layout = dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
            assert!(dialog.page_selected(tab));
            assert_eq!(dialog.heading(), dialog.label(tab));
            assert_eq!(layout.modal, original.modal);
            assert_eq!(layout.section, original.section);
            assert_eq!(nav(&layout), nav(&original));
            for (control, rect) in &layout.controls {
                let valid = if *control == CloseSettings {
                    *rect == close
                        && rect.y >= layout.title.y
                        && rect.bottom() <= layout.title.bottom()
                        && (rect.height - crate::geometry::BUTTON_HEIGHT * dpi).abs() < 0.001
                        && (rect.width - rect.height).abs() < 0.001
                        && (layout.modal.right() - rect.right() - 13. * dpi).abs() <= 1.
                } else if control.is_settings_navigation()
                    || control.settings_scope_heading().is_some()
                {
                    rect.right() <= layout.section.x || rect.bottom() <= layout.section.y
                } else {
                    rect.y >= layout.guidance.bottom()
                };
                assert!(
                    valid,
                    "{control:?} on {tab:?} at {w} × {h}, dpi {dpi}: {rect:?}, title {:?}, guidance {:?}, previous close {close:?}",
                    layout.title, layout.guidance
                );
            }
        }
        assert!(matches!(
            dialog.click(
                close.x + close.width / 2.,
                close.y + close.height / 2.,
                w,
                h,
                dpi
            ),
            SettingsAction::Cancel
        ));
    }
}

#[test]
fn settings_keeps_standard_control_sizes_in_a_tall_compact_window() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.activate(WorkspacePage);
    let modal = dialog.modal_rect(320., 640., 1.);
    let layout = dialog.layout(modal, 1.);
    let size = |control| {
        layout
            .controls
            .iter()
            .find(|(candidate, _)| *candidate == control)
            .unwrap()
            .1
            .height
    };
    assert_eq!(layout.unit, 1.);
    assert_eq!(size(WorkspacePage), crate::geometry::BUTTON_HEIGHT);
    assert_eq!(size(CloseSettings), crate::geometry::BUTTON_HEIGHT);
    assert_eq!(size(WorkspaceName), crate::geometry::FIELD_HEIGHT);
}

#[test]
fn pane_widget_actions_have_room_for_full_labels_on_a_wide_view() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.set_automatic_widgets(true, true);
    dialog.activate(WidgetsPage);
    let layout = dialog.layout(dialog.modal_rect(1000., 720., 1.), 1.);
    for control in [ServiceWidget, RunnerWidget] {
        let (_, bounds) = layout.controls.iter().find(|(c, _)| *c == control).unwrap();
        assert!(dialog.label(control).starts_with("Remove "));
        assert!(bounds.width >= 170. * layout.unit);
    }
}

#[test]
fn standalone_output_scrolls_through_a_compact_viewport() {
    let (width, height, dpi) = (375., 320., 1.);
    let mut dialog = SettingsDialog::default();
    dialog.open_runner_failure(
        WorkspaceId::new(),
        daedalus_proto::FailureTrace {
            pane_id: PaneId::new(),
            command: None,
            exit_code: 9,
            cwd: None,
            output: (1..=35)
                .map(|row| format!("Output line {row}"))
                .collect::<Vec<_>>()
                .join("\n"),
            captured_at_ms: 0,
            git_branch: None,
            git_diff_stat: None,
            runner_assignment: None,
        },
    );
    let modal = dialog.modal_rect(width, height, dpi);
    let start = dialog.layout(modal, dpi);
    assert!(start.scrollbar.is_some());
    assert!(start.guidance.height > 0.);
    let last_line = CustomDetail(36);
    let last_line_visible = |layout: &SettingsLayout| {
        layout
            .controls
            .iter()
            .any(|(control, _)| *control == last_line)
    };
    assert!(!last_line_visible(&start));
    let footer = |layout: &SettingsLayout| {
        layout
            .controls
            .iter()
            .find(|(control, _)| *control == ForwardOutput)
            .unwrap()
            .1
    };
    dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
    assert_eq!(dialog.focus, RunnerRecipient);
    dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
    assert_eq!(dialog.focus, ForwardOutput);
    let press = |dialog: &mut SettingsDialog, key| {
        assert!(dialog.scroll_output_key(&Key::Named(key), width, height, dpi));
    };
    press(&mut dialog, NamedKey::PageDown);
    assert!(dialog.first_row > 1);
    press(&mut dialog, NamedKey::End);
    let end = dialog.layout(modal, dpi);
    assert!(last_line_visible(&end));
    assert_eq!(footer(&start), footer(&end));
    assert_eq!(dialog.focus, ForwardOutput);
    press(&mut dialog, NamedKey::PageUp);
    assert!(!last_line_visible(&dialog.layout(modal, dpi)));
    press(&mut dialog, NamedKey::Home);
    press(&mut dialog, NamedKey::ArrowDown);
    assert_eq!(dialog.first_row, 1);
    dialog.scroll_at(1, width, height, dpi);
    assert_eq!(dialog.first_row, 0);
    let close = start
        .controls
        .iter()
        .find(|(control, _)| *control == Cancel)
        .unwrap()
        .1;
    let size = crate::geometry::BUTTON_HEIGHT * start.unit;
    assert_eq!((close.width, close.height), (size, size));
    assert_eq!(footer(&start).height, size);
    let forward = footer(&start);
    assert!(matches!(
        dialog.click(forward.x + 1., forward.y + 1., width, height, dpi),
        SettingsAction::ForwardRunnerFailure(_, _)
    ));
}

#[test]
fn compact_widget_report_scrolls_to_the_first_and_last_reading() {
    use daedalus_proto::workbench::{
        WidgetInstance, WidgetResult, WorkbenchState, WorkspaceDocument,
    };
    let (width, height, dpi) = (600., 480., 1.5);
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.open_custom_page();
    let mut document = WorkspaceDocument::new("Build".into());
    document.widgets.push(WidgetInstance {
        id: "checks".into(),
        name: "Checks".into(),
        pinned: true,
        template: None,
        definition: Some(Default::default()),
    });
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    });
    dialog.widget_workspace = Some(WorkspaceId::new());
    assert!(dialog.open_widget_report(0));
    dialog.custom.preview = Some(WidgetResult {
        label: "Ready".into(),
        level: StatusLevel::Ok,
        details: (1..=15)
            .map(|row| (format!("Reading {row}"), "Value".into()))
            .collect(),
        observed_keys: Default::default(),
        element_values: Default::default(),
    });
    let modal = dialog.modal_rect(width, height, dpi);
    let visible = |dialog: &SettingsDialog, control| {
        dialog
            .layout(modal, dpi)
            .controls
            .iter()
            .any(|(candidate, _)| *candidate == control)
    };
    let key = |dialog: &mut SettingsDialog, key| {
        assert!(dialog.scroll_output_key(&Key::Named(key), width, height, dpi));
    };
    assert!(visible(&dialog, CustomDetail(0)));
    assert!(visible(&dialog, CustomRefresh));
    assert!(
        dialog
            .control_order()
            .any(|control| control == CustomDetail(14))
    );
    assert!(!visible(&dialog, CustomDetail(14)));
    key(&mut dialog, NamedKey::PageDown);
    assert!(dialog.layout(modal, dpi).first_row > 0);
    key(&mut dialog, NamedKey::End);
    assert!(visible(&dialog, CustomDetail(14)));
    assert!(visible(&dialog, CustomRefresh));
    assert_eq!(dialog.focus, CloseSettings);
    key(&mut dialog, NamedKey::Home);
    assert!(visible(&dialog, CustomDetail(0)));
    assert!(!visible(&dialog, CustomDetail(14)));
    assert_eq!(dialog.focus, CloseSettings);

    dialog.scroll_at(-8, width, height, dpi);
    assert!(visible(&dialog, CustomDetail(8)));
    assert_eq!(dialog.focus, CloseSettings);

    let output = dialog.custom.preview.clone().unwrap();
    dialog.show_inline_widget_output(output);
    key(&mut dialog, NamedKey::End);
    assert!(visible(&dialog, CustomDetail(14)));
    key(&mut dialog, NamedKey::Home);
    assert_eq!(dialog.layout(modal, dpi).first_row, 0);
    assert!(!visible(&dialog, CustomDetail(14)));
    key(&mut dialog, NamedKey::ArrowDown);
    assert!(visible(&dialog, CustomDetail(0)));
}

#[test]
fn compact_pane_widget_groups_stack_controls_and_keep_save_visible() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(WidgetsPage);
    let modal = dialog.modal_rect(440., 620., 1.);
    let initial = dialog.layout(modal, 1.);
    let rect = |layout: &SettingsLayout, control| {
        layout
            .controls
            .iter()
            .find(|(c, _)| *c == control)
            .unwrap()
            .1
    };
    let service_heading = initial
        .pane_widget_groups
        .iter()
        .find(|group| group.group == PaneWidgetGroup::Service)
        .unwrap()
        .heading
        .unwrap();
    let visibility = rect(
        &initial,
        PaneWidgetVisibility(daedalus_proto::PaneRole::Service),
    );
    let preset = rect(&initial, ServicePreset);
    assert!(service_heading.bottom() <= visibility.y);
    assert!(visibility.bottom() <= preset.y);
    assert_eq!(visibility.x, preset.x);

    dialog.set_focus(RunnerWarnings);
    let end = dialog.layout(modal, 1.);
    let warnings = rect(&end, RunnerWarnings);
    let save = rect(&end, Save);
    assert!(warnings.bottom() <= save.y);
    assert_eq!(save, rect(&initial, Save));

    dialog.activate(RunnerWarnings);
    let expanded = dialog.layout(modal, 1.);
    let first = rect(&expanded, ChooseRunnerWarnings(None));
    let last = rect(&expanded, ChooseRunnerWarnings(Some(false)));
    assert!(rect(&expanded, RunnerWarnings).bottom() <= first.y);
    assert!(first.bottom() <= last.y);
    assert!(last.bottom() <= save.y);
    assert_eq!(rect(&expanded, Save), save);
}

#[test]
fn launch_presets_scroll_to_choices_beyond_the_first_four() {
    let entries = (0..10)
        .map(|index| Assignment {
            id: format!("checks-{index}"),
            name: format!("Checks {index}"),
            role: PaneRole::Runner,
            argv: vec!["cargo".into(), "test".into()],
        })
        .collect();
    let mut dialog = SettingsDialog::default();
    dialog.begin(entries);
    dialog.activate(AssignmentsPage);
    let choices: Vec<_> = dialog
        .control_order()
        .filter(|control| matches!(control, SelectAssignment(_)))
        .collect();
    assert_eq!(choices, (0..10).map(SelectAssignment).collect::<Vec<_>>());

    let (w, h, dpi) = (900., 420., 1.);
    let modal = dialog.modal_rect(w, h, dpi);
    let last = SelectAssignment(9);
    let (_, save) = dialog
        .layout(modal, dpi)
        .controls
        .into_iter()
        .find(|(control, _)| *control == Save)
        .unwrap();
    dialog.set_focus(last);
    let layout = dialog.layout(modal, dpi);
    assert!(layout.scrollbar.is_some());
    let (_, preset) = layout
        .controls
        .iter()
        .find(|(control, _)| *control == last)
        .expect("the last preset is visible");
    assert_eq!(preset.height, crate::geometry::BUTTON_HEIGHT * layout.unit);
    assert!(layout.controls.contains(&(Save, save)));
    dialog.activate(last);
    assert_eq!(dialog.value(Name), Some("Checks 9"));
    let expanded_revision = dialog.revision();
    dialog.activate(TogglePresetList);
    assert_ne!(dialog.revision(), expanded_revision);
    assert_eq!(dialog.picker_expanded(TogglePresetList), Some(false));
    assert_eq!(
        dialog
            .control_order()
            .filter(|control| matches!(control, SelectAssignment(_)))
            .collect::<Vec<_>>(),
        [SelectAssignment(8), SelectAssignment(9)],
    );
    dialog.activate(TogglePresetList);
    assert_eq!(dialog.picker_expanded(TogglePresetList), Some(true));
    assert_eq!(dialog.focus, SelectAssignment(0));
    assert_eq!(dialog.value(Name), Some("Checks 9"));
    dialog.activate(Next);
    assert_eq!(dialog.value(Name), Some("Checks 0"));
}

#[test]
fn settings_scrolls_content_without_shrinking_and_keeps_actions_visible() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let id = WorkspaceId::new();
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(id);
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    let (w, h, dpi) = (700., 450., 1.);
    let layout_for = |dialog: &SettingsDialog| dialog.layout(dialog.modal_rect(w, h, dpi), dpi);
    let initial = layout_for(&dialog);
    let rect = |layout: &SettingsLayout, control| {
        layout
            .controls
            .iter()
            .find(|(c, _)| *c == control)
            .map(|(_, r)| *r)
    };
    assert_eq!(initial.unit, 1.);
    assert!(initial.scrollbar.is_some());
    assert!(rect(&initial, CustomName).is_some());
    let save = rect(&initial, CustomSave).unwrap();

    dialog.scroll_at(-10, w, h, dpi);
    let end = layout_for(&dialog);
    assert_eq!(rect(&end, CustomSave), Some(save));
    assert!(rect(&end, CustomPreview).is_some());
    assert!(rect(&end, CustomName).is_none());
    assert_eq!(dialog.focus, CustomEditorDefinition);

    dialog.set_focus(CustomName);
    assert!(rect(&layout_for(&dialog), CustomName).is_some());
}

#[test]
fn direct_appearance_choices_update_local_preview_before_keyboard_save() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(WorkspaceId::new());
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Project".into()),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Build");
    dialog.activate(CustomAppearance);
    assert!(matches!(
        dialog.activate(StyleChoice(WidgetStyle::Led)),
        SettingsAction::None
    ));
    dialog.key(&Key::Named(NamedKey::ArrowRight), ModifiersState::empty());
    assert_eq!(dialog.focus, StyleChoice(WidgetStyle::Badge));
    assert!(dialog.page_selected(dialog.focus));
    dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
    assert_eq!(dialog.focus, StyleChoice(WidgetStyle::Led));
    dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
    assert_eq!(dialog.focus, DensityChoice(WidgetDensity::Standard));
    assert!(matches!(
        dialog.activate(SurfaceChoice(WidgetSurface::Outline)),
        SettingsAction::None
    ));
    dialog.set_value(CustomAccent, "#ffa62e");

    let layout = dialog.layout(dialog.modal_rect(1000., 700., 1.), 1.);
    let sample = dialog
        .appearance_sample(layout.preview.unwrap(), layout.unit)
        .unwrap();
    assert_eq!(sample.display.style, WidgetStyle::Led);
    assert_eq!(sample.display.appearance.surface, WidgetSurface::Outline);
    assert_eq!(sample.display.appearance.accent_rgb(), Some([255, 166, 46]));
    assert_eq!(sample.name, "Build");
    assert_eq!(sample.result.label, "Ready");
    assert_eq!((sample.bounds.width, sample.bounds.height), (190., 24.));

    dialog.set_focus(CustomAppearance);
    let reference = dialog.layout(dialog.modal_rect(816., 568., 1.), 1.);
    assert_eq!(
        reference
            .widget_appearance_groups
            .iter()
            .map(|section| section.group.label())
            .collect::<Vec<_>>(),
        ["Style", "Density", "Surface", "Status display"]
    );
    assert!(
        reference
            .controls
            .iter()
            .any(|(control, _)| *control == CustomWidth)
    );

    assert!(matches!(
        dialog.key(&Key::Character("s".into()), ModifiersState::CONTROL),
        SettingsAction::Workbench { .. }
    ));
}

#[test]
fn assignments_omit_cargo_presets_and_keep_saved_cargo_commands_editable() {
    let mut dialog = SettingsDialog::default();
    let saved = crate::assignments::CargoPreset::Check.assignment();
    dialog.begin(vec![saved.clone()]);
    let labels: Vec<_> = dialog.control_order().map(|c| dialog.label(c)).collect();
    assert!(
        !labels
            .iter()
            .any(|label| matches!(label.as_str(), "+ Cargo Test" | "+ Cargo Check"))
    );
    assert!(labels.iter().any(|label| label == "+ Command"));
    dialog.set_value(Argument(1), "--all-targets");
    let SettingsAction::Launch(entries, id) = dialog.activate(Launch) else {
        panic!("expected launch");
    };
    assert_eq!(entries[0].role, PaneRole::Runner);
    assert_eq!(entries[0].argv, ["cargo", "check", "--all-targets"]);
    assert_eq!(entries[0].id, saved.id);
    assert_eq!(id, [saved.id]);
}

#[test]
fn failed_launches_offer_a_focused_retry_in_launch_presets() {
    let mut dialog = SettingsDialog::default();
    let entry = crate::assignments::CargoPreset::Check.assignment();
    let workspace = WorkspaceId::new();
    dialog.begin(vec![entry.clone()]);
    assert!(!dialog.enabled(RetryPresetLaunch));
    let request = dialog.start_preset_launch(workspace);
    assert!(dialog.is_saving());
    assert_eq!(dialog.hint(), "Starting terminals…");
    assert!(!dialog.finish_preset_launch(workspace, request + 1, Ok(Vec::new())));
    assert!(dialog.finish_preset_launch(
        workspace,
        request,
        Ok(vec![(entry.clone(), "Executable missing".into())])
    ));
    assert!(dialog.open);
    assert_eq!(dialog.focus, RetryPresetLaunch);
    assert!(dialog.enabled(RetryPresetLaunch));
    assert_eq!(dialog.failed_presets(), vec![entry]);
    assert!(
        dialog
            .label(PresetLaunchFailure(0))
            .contains("Executable missing")
    );
    let layout = dialog.layout(dialog.modal_rect(550., 420., 1.), 1.);
    let (_, retry_rect) = layout
        .controls
        .iter()
        .find(|(control, _)| *control == RetryPresetLaunch)
        .expect("focus keeps Retry visible at this window size");
    assert!(retry_rect.width <= 192. * layout.unit);
    assert!(matches!(
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
        SettingsAction::RetryPresetLaunch
    ));

    let request = dialog.start_preset_launch(workspace);
    dialog.fail_uncertain_preset_launch();
    assert_eq!(dialog.focus, Cancel);
    assert!(!dialog.enabled(RetryPresetLaunch));
    assert!(!dialog.finish_preset_launch(workspace, request, Ok(Vec::new())));
    assert!(dialog.hint().contains("Check which terminals started"));
}

#[test]
fn successful_preset_launch_keeps_the_editor_open_with_safe_focus() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(AddAgent(DefaultAgent::Codex));
    dialog.activate(SelectAssignment(0));
    dialog.activate(Launch);
    let workspace = WorkspaceId::new();
    let launch = dialog.start_preset_launch(workspace);
    assert!(dialog.finish_preset_launch(workspace, launch, Ok(Vec::new())));
    assert!(dialog.open);
    assert_eq!(dialog.value(Name), Some("claude"));
    assert_eq!(dialog.focus, SelectAssignment(0));
    assert!(!dialog.enabled(RetryPresetLaunch));
    assert_eq!(
        dialog.preset_launch_feedback(),
        Some((
            "Shared settings saved and selected terminals started.",
            false
        ))
    );
    assert!(matches!(
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
        SettingsAction::None
    ));
    assert!(dialog.open);
    dialog.activate(Name);
    assert!(dialog.hint().contains("All text selected"));
    dialog.insert_text("Post-launch edit");
    assert_eq!(dialog.preset_launch_feedback(), None);
}

#[test]
fn plain_preset_save_preserves_unchanged_marks_and_clears_an_old_retry() {
    let saved = crate::assignments::CargoPreset::Check.assignment();
    let workspace = WorkspaceId::new();
    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![saved.clone()]);
    dialog.activate(LaunchAfterSaving);
    dialog.adopt_saved_assignments(vec![saved.clone()], false);
    assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(true));

    let request = dialog.start_preset_launch(workspace);
    assert!(dialog.finish_preset_launch(
        workspace,
        request,
        Ok(vec![(saved.clone(), "Executable missing".into())])
    ));
    assert!(dialog.enabled(RetryPresetLaunch));
    let request = dialog.start_save(workspace, Vec::new(), vec![saved.clone()]);
    assert_eq!(
        dialog.finish_save(workspace, request, true),
        Some(Vec::new())
    );
    dialog.confirm_preset_save();
    assert_eq!(dialog.focus, SelectAssignment(0));
    assert_eq!(
        dialog.preset_launch_feedback(),
        Some(("Shared settings saved.", false))
    );
    assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(true));
    assert!(!dialog.enabled(RetryPresetLaunch));

    dialog.set_value(Name, "Next edit");
    let SettingsAction::Save(changed) = dialog.activate(Save) else {
        panic!("expected save")
    };
    let request = dialog.start_save(workspace, Vec::new(), changed.clone());
    assert_eq!(
        dialog.finish_save(workspace, request, true),
        Some(Vec::new())
    );
    dialog.confirm_preset_save();
    assert_eq!(dialog.value(Name), Some("Next edit"));
    assert_eq!(dialog.setup_baseline.assignments, Some(changed));
    assert_eq!(dialog.checkbox_checked(LaunchAfterSaving), Some(false));

    dialog.begin(Vec::new());
    dialog.confirm_preset_save();
    assert_eq!(dialog.focus, AssignmentsPage);
    assert!(matches!(
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
        SettingsAction::None
    ));
    assert!(dialog.open);
}

#[test]
fn launch_presets_keep_marks_by_draft_until_removed_or_reopened() {
    let kinds = [
        AddAgent(DefaultAgent::Claude),
        AddAgent(DefaultAgent::Agy),
        AddAgent(DefaultAgent::Codex),
    ];
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    for preset in kinds {
        dialog.activate(preset);
    }
    let mark = LaunchAfterSaving;
    assert!(dialog.control_order().any(|control| control == mark));
    assert_eq!(dialog.checkbox_checked(mark), Some(false));
    dialog.activate(SelectAssignment(1));
    dialog.set_focus(mark);
    dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
    dialog.activate(SelectAssignment(0));
    dialog.activate(mark);
    dialog.activate(SelectAssignment(2));
    let SettingsAction::Save(saved) = dialog.activate(Save) else {
        panic!("plain Save must never launch a marked preset");
    };
    let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
        panic!("expected a launch plan");
    };
    assert_eq!(planned, [saved[0].id.as_str(), saved[1].id.as_str()]);

    dialog.activate(SelectAssignment(0));
    assert_eq!(dialog.checkbox_checked(mark), Some(true));
    dialog.activate(Remove);
    let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
        panic!("expected the remaining mark to survive removal");
    };
    assert_eq!(planned, [saved[1].id.as_str()]);
    dialog.begin(saved.clone());
    dialog.activate(SelectAssignment(2));
    let SettingsAction::Launch(_, planned) = dialog.activate(Launch) else {
        panic!("expected the open preset to launch without marks");
    };
    assert_eq!(planned, [saved[2].id.as_str()]);
}

#[test]
fn editing_preserves_argument_boundaries_and_selection() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Codex));
    dialog.activate(Add);
    dialog.insert_text("Test");
    dialog.activate(Executable);
    dialog.insert_text("printf");
    for arg in ["", "two words", "$HOME", "discard", "α"] {
        dialog.activate(AddArgument);
        dialog.insert_text(arg);
    }
    dialog.activate(DropArgument(3));
    let SettingsAction::Launch(entries, id) = dialog.activate(Launch) else {
        panic!("expected launch");
    };
    assert_eq!(id, [entries[1].id.clone()]);
    assert_eq!(entries[1].argv, ["printf", "", "two words", "$HOME", "α"]);
    dialog.begin(entries);
    dialog.activate(Next);
    dialog.activate(Remove);
    let SettingsAction::Save(entries) = dialog.activate(Save) else {
        panic!("expected save");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "codex");
}

#[test]
fn keyboard_edits_and_mouse_presets_share_the_same_controls() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    let (w, h, dpi) = (850.0, 600.0, 1.5);
    let click = |dialog: &mut SettingsDialog, control| {
        let (_, r) = dialog
            .layout(dialog.modal_rect(w, h, dpi), dpi)
            .controls
            .into_iter()
            .find(|(c, _)| *c == control)
            .unwrap();
        dialog.click(r.x + r.width * 0.5, r.y + r.height * 0.5, w, h, dpi)
    };
    click(&mut dialog, AddAgent(DefaultAgent::Claude));
    dialog.insert_text("αβ");
    dialog.key(&Key::Named(NamedKey::ArrowLeft), ModifiersState::empty());
    dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
    assert!(dialog.accessibility_description().contains("α β"));
    dialog.key(&Key::Named(NamedKey::Backspace), ModifiersState::empty());
    dialog.scroll_at(20, w, h, dpi);
    click(&mut dialog, AddAgent(DefaultAgent::Agy));
    dialog.activate(SelectAssignment(0));
    let SettingsAction::Launch(entries, id) = click(&mut dialog, Launch) else {
        panic!()
    };
    assert_eq!(entries[0].name, "αβ");
    assert_eq!(id, [entries[0].id.clone()]);
}

#[test]
fn keyboard_presets_and_long_unicode_names_keep_focus_visible() {
    use unicode_width::UnicodeWidthStr;
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.key(&Key::Named(NamedKey::Space), ModifiersState::empty());
    assert_eq!(dialog.focus, Name);
    dialog.insert_text("Example 長いコマンド é");
    dialog.activate(Name);
    assert!(dialog.hint().contains("All text selected"));
    let visible = dialog.visible_label(Name, 18);
    assert!(visible.starts_with("Name   …") && visible.ends_with("é│"));
    assert!(visible.width() <= 18);
    dialog.key(&Key::Named(NamedKey::Home), ModifiersState::empty());
    assert!(
        dialog
            .visible_label(Name, 18)
            .starts_with("Name   │Example")
    );
}

#[test]
fn invalid_drafts_focus_the_field_and_block_launch() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(Executable);
    dialog.insert_text("");
    assert!(matches!(dialog.activate(Launch), SettingsAction::None));
    assert_eq!(dialog.focus, Executable);
    assert!(dialog.error.is_some());
}

#[test]
fn arguments_scroll_with_keyboard_focus_and_reveal_validation_errors() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.activate(AddAgent(DefaultAgent::Codex));
    let last = 11;
    for i in 0..=last {
        dialog.activate(AddArgument);
        dialog.insert_text(&format!("arg{i}"));
    }
    let visible = |dialog: &SettingsDialog, control| {
        let modal = dialog.modal_rect(640., 480., 1.);
        dialog
            .layout(modal, 1.)
            .controls
            .iter()
            .any(|(item, _)| *item == control)
    };
    assert_eq!(dialog.focus, Argument(last));
    assert!(visible(&dialog, Argument(last)));
    let arguments: Vec<_> = dialog
        .control_order()
        .filter_map(|control| match control {
            Argument(index) => Some(index),
            _ => None,
        })
        .collect();
    assert_eq!(arguments, (0..=last).collect::<Vec<_>>());

    dialog.activate(Argument(0));
    assert!(visible(&dialog, Argument(0)));
    assert!(!visible(&dialog, Argument(last)));
    for _ in 0..(2 * last) {
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
    }
    assert_eq!(dialog.focus, Argument(last));
    assert!(visible(&dialog, Argument(last)));
    assert!(!visible(&dialog, Argument(0)));

    let SettingsAction::Save(mut saved) = dialog.activate(Save) else {
        panic!("valid arguments should save");
    };
    saved[0].argv[1 + last] = "bad\0argument".into();
    dialog.begin(saved);
    dialog.activate(Save);
    assert_eq!(dialog.focus, Argument(last));
    assert!(visible(&dialog, Argument(last)));
    assert!(
        dialog
            .accessibility_description()
            .contains("null character")
    );
    dialog.activate(DropArgument(last));
    assert_eq!(dialog.focus, Argument(last - 1));
    assert!(visible(&dialog, Argument(last - 1)));
    let SettingsAction::Save(entries) = dialog.activate(Save) else {
        panic!("could not save corrected arguments");
    };
    assert_eq!(entries[0].argv.len(), 1 + last);
}

#[test]
fn enter_edits_one_multiline_argument_without_splitting_argv() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(AddArgument);
    dialog.insert_text("first");
    dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
    dialog.insert_text("second");
    assert_eq!(dialog.value(Argument(0)), Some("first\nsecond"));
    assert_eq!(
        dialog.multiline_display_lines(Argument(0), 30, 56.),
        ["first", "second│"]
    );
    let key =
        |dialog: &mut SettingsDialog, key| dialog.key(&Key::Named(key), ModifiersState::empty());
    key(&mut dialog, NamedKey::Home);
    assert_eq!(dialog.selection(Argument(0)), 6..6);
    key(&mut dialog, NamedKey::ArrowUp);
    assert_eq!(dialog.selection(Argument(0)), 0..0);
    key(&mut dialog, NamedKey::End);
    key(&mut dialog, NamedKey::ArrowDown);
    assert_eq!(dialog.selection(Argument(0)), 11..11);
    let modal = dialog.modal_rect(470., 360., 1.);
    let layout = dialog.layout(modal, 1.);
    let argument = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Argument(0))
        .unwrap()
        .1;
    assert!(argument.bottom() <= layout.hint.y);
    assert!(
        dialog
            .multiline_display_lines(Argument(0), 30, argument.height / layout.unit)
            .iter()
            .any(|line| line.contains("secon│d"))
    );
    let SettingsAction::Save(entries) = dialog.activate(Save) else {
        panic!("expected Save")
    };
    assert_eq!(entries[0].argv, ["claude", "first\nsecond"]);
}

#[test]
fn multiline_argument_navigation_treats_crlf_as_one_break() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(AddArgument);
    let key =
        |dialog: &mut SettingsDialog, key| dialog.key(&Key::Named(key), ModifiersState::empty());
    dialog.set_value(Argument(0), "a\r\nβ");
    key(&mut dialog, NamedKey::Home);
    key(&mut dialog, NamedKey::ArrowLeft);
    assert_eq!(dialog.selection(Argument(0)), 1..1);
    key(&mut dialog, NamedKey::Delete);
    assert_eq!(dialog.value(Argument(0)), Some("aβ"));

    dialog.set_value(Argument(0), "a\r\nβ");
    key(&mut dialog, NamedKey::Home);
    key(&mut dialog, NamedKey::Backspace);
    assert_eq!(dialog.value(Argument(0)), Some("aβ"));
}

#[test]
fn single_line_fields_edit_by_grapheme() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    let key =
        |dialog: &mut SettingsDialog, key| dialog.key(&Key::Named(key), ModifiersState::empty());
    dialog.set_value(Name, "xe\u{301}\u{1F44D}\u{1F3FD}");
    key(&mut dialog, NamedKey::Backspace);
    assert_eq!(dialog.value(Name), Some("xe\u{301}"));
    key(&mut dialog, NamedKey::ArrowLeft);
    assert_eq!(dialog.selection(Name), 1..1);
    key(&mut dialog, NamedKey::Delete);
    assert_eq!(dialog.value(Name), Some("x"));
    key(&mut dialog, NamedKey::ArrowRight);
    assert_eq!(dialog.selection(Name), 1..1);
}

#[test]
fn executable_presets_replace_only_the_command() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    assert!(!dialog.enabled(ExecutablePreset));
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(AddArgument);
    dialog.set_value(Argument(0), "two words");

    dialog.activate(ExecutablePreset);
    assert!(
        dialog
            .picker_option_selected(ChooseExecutablePreset(PresetExecutable::Agent(
                daedalus_proto::actions::DefaultAgent::Claude
            )))
            .unwrap()
    );
    for _ in 0..3 {
        dialog.key(&Key::Named(NamedKey::ArrowDown), ModifiersState::empty());
    }
    let cargo = ChooseExecutablePreset(PresetExecutable::Cargo);
    assert_eq!(dialog.focus, cargo);
    let layout = dialog.layout(dialog.modal_rect(550., 420., 1.), 1.);
    assert!(layout.controls.iter().any(|(control, _)| *control == cargo));
    dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
    assert_eq!(dialog.focus, ExecutablePreset);
    assert_eq!(dialog.value(Executable), Some("cargo"));

    dialog.activate(ExecutablePreset);
    dialog.key(&Key::Named(NamedKey::Escape), ModifiersState::empty());
    assert_eq!(dialog.picker_expanded(ExecutablePreset), Some(false));
    assert_eq!(dialog.value(Executable), Some("cargo"));
    dialog.activate(ExecutablePreset);
    dialog.activate(ChooseExecutablePreset(PresetExecutable::Custom));
    assert_eq!(dialog.focus, Executable);
    assert_eq!(dialog.selection(Executable), 0.."cargo".len());
    dialog.insert_text("./my tool");
    assert_eq!(
        dialog.label(ExecutablePreset),
        "Executable preset · Custom executable"
    );
    let SettingsAction::Save(entries) = dialog.activate(Save) else {
        panic!("expected the draft to be saved");
    };
    assert_eq!(entries[0].argv, ["./my tool", "two words"]);
    assert_eq!(entries[0].name, "claude");
    assert_eq!(entries[0].role, PaneRole::Agent);
}

#[test]
fn assignment_role_opens_choices_and_escape_leaves_the_draft_unchanged() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    dialog.activate(AddAgent(DefaultAgent::Claude));
    dialog.activate(Role);
    assert!(
        dialog
            .control_order()
            .any(|control| dialog.label(control) == "Runner")
    );
    assert_eq!(dialog.label(Role), "Role · Agent");
    assert!(matches!(
        dialog.key(&Key::Named(NamedKey::Escape), ModifiersState::empty()),
        SettingsAction::None
    ));
    assert_eq!(dialog.focus, Role);
    assert!(
        !dialog
            .control_order()
            .any(|control| dialog.label(control) == "Runner")
    );
    let SettingsAction::Save(entries) = dialog.activate(Save) else {
        panic!("expected the draft to be saved");
    };
    assert_eq!(entries[0].role, PaneRole::Agent);
}

#[test]
fn keyboard_navigation_replaces_selection_and_saves_a_changed_assignment_role() {
    let mut dialog = SettingsDialog::default();
    dialog.begin(vec![]);
    let named =
        |dialog: &mut SettingsDialog, key| dialog.key(&Key::Named(key), ModifiersState::empty());
    dialog.activate(AddAgent(DefaultAgent::Claude));
    named(&mut dialog, NamedKey::ArrowLeft);
    assert_eq!(dialog.selection(Name), 0..0);
    named(&mut dialog, NamedKey::Delete);
    assert_eq!(dialog.value(Name), Some("laude"));
    named(&mut dialog, NamedKey::End);
    named(&mut dialog, NamedKey::Backspace);
    dialog.key(&Key::Character("a".into()), ModifiersState::CONTROL);
    assert_eq!(dialog.selection(Name), 0..4);
    dialog.key(&Key::Character("build".into()), ModifiersState::empty());
    named(&mut dialog, NamedKey::Tab);
    assert_eq!(dialog.focus, Role);
    named(&mut dialog, NamedKey::Enter);
    named(&mut dialog, NamedKey::Tab);
    assert_eq!(dialog.focus, ChooseRole(PaneRole::Agent));
    named(&mut dialog, NamedKey::ArrowDown);
    named(&mut dialog, NamedKey::ArrowDown);
    assert_eq!(dialog.focus, ChooseRole(PaneRole::Runner));
    named(&mut dialog, NamedKey::Enter);
    assert_eq!(dialog.focus, Role);
    assert_eq!(dialog.label(Role), "Role · Runner");
    dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
    assert_eq!(dialog.focus, Name);
    let SettingsAction::Save(entries) =
        dialog.key(&Key::Character("s".into()), ModifiersState::CONTROL)
    else {
        panic!("save shortcut was ignored");
    };
    assert_eq!(entries[0].name, "build");
    assert_eq!(entries[0].role, PaneRole::Runner);
    assert_eq!(entries[0].argv, ["claude"]);
    assert!(matches!(
        named(&mut dialog, NamedKey::Escape),
        SettingsAction::Cancel
    ));
}

#[test]
fn worktree_folder_controls_require_preview_capability_and_reset_a_saved_choice() {
    let mut dialog = SettingsDialog::default();
    dialog.begin_local_preferences();
    assert!(matches!(
        dialog.activate(ChooseWorktreeParent),
        SettingsAction::None
    ));
    dialog.set_profile_preferences(ProfilePreferences {
        worktree_preview: true,
        ..Default::default()
    });
    assert!(matches!(
        dialog.activate(ChooseWorktreeParent),
        SettingsAction::ChooseWorktreeParent
    ));
    assert!(matches!(
        dialog.activate(ResetWorktreeParent),
        SettingsAction::None
    ));
    dialog.set_profile_preferences(ProfilePreferences {
        worktree_preview: true,
        worktree_parent: Some("/my trees".into()),
        ..Default::default()
    });
    assert!(matches!(
        dialog.activate(ResetWorktreeParent),
        SettingsAction::ResetWorktreeParent
    ));
}
