// Pins the typed action and the legacy transaction each widget control sends.
use super::*;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::workbench::{
    WidgetInstance, WidgetLibrary, WidgetTemplate, WorkbenchEdit, WorkbenchState, WorkspaceDocument,
};

const REVISION: u64 = 7;

fn widget(id: &str, name: &str, pinned: bool) -> WidgetInstance {
    WidgetInstance {
        id: id.into(),
        name: name.into(),
        pinned,
        template: None,
        definition: None,
    }
}

fn document() -> WorkspaceDocument {
    let mut document = WorkspaceDocument::new("Project".into());
    document.widgets = vec![widget("a", "Alpha", false), widget("b", "Beta", true)];
    document
}

fn dialog() -> (SettingsDialog, WorkspaceId) {
    let id = WorkspaceId::new();
    let mut dialog = SettingsDialog::default();
    dialog.begin(Vec::new());
    dialog.custom_supported = true;
    dialog.widget_workspace = Some(id);
    dialog.custom.accept_snapshot(WorkbenchState {
        revision: REVISION,
        document: document(),
        repo_baseline: None,
    });
    dialog.open_custom_page();
    (dialog, id)
}

fn legacy(id: WorkspaceId, document: WorkspaceDocument) -> ClientMessage {
    ClientMessage::UpdateWorkbench {
        workspace_id: id,
        revision: REVISION,
        document,
        layout_only: false,
        edit: Some(WorkbenchEdit::Widgets),
    }
}

fn workbench(action: SettingsAction) -> (WorkbenchOperation, ClientMessage) {
    let SettingsAction::Workbench { operation, request } = action else {
        panic!("expected a workbench request, got {action:?}");
    };
    (operation, *request)
}

fn mutation(action: ActionRequest) -> WorkbenchOperation {
    WorkbenchOperation::WidgetMutation {
        action: Box::new(action),
        save_draft: None,
    }
}

fn sent_document(request: &ClientMessage) -> WorkspaceDocument {
    let ClientMessage::UpdateWorkbench { document, .. } = request else {
        panic!("expected the legacy workspace transaction");
    };
    document.clone()
}

#[test]
fn duplicate_sends_widget_duplicate_and_inserts_the_copy() {
    let (mut dialog, id) = dialog();
    dialog.custom.select(0);
    let (operation, request) = workbench(dialog.activate(CustomDuplicate));
    let new_id = sent_document(&request).widgets[1].id.clone();
    assert!(uuid::Uuid::parse_str(&new_id).is_ok());
    let mut expected = document();
    expected
        .widgets
        .insert(1, widget(&new_id, "Alpha copy", false));
    assert_eq!(request, legacy(id, expected));
    assert_eq!(
        operation,
        mutation(ActionRequest::WidgetDuplicate {
            workspace_id: id,
            revision: REVISION,
            widget_id: "a".into(),
            new_id,
        })
    );
}

#[test]
fn move_earlier_and_later_send_the_one_based_position() {
    for (index, control, widget_id, position) in
        [(1, CustomMove, "b", 1), (0, CustomMoveLater, "a", 2)]
    {
        let (mut dialog, id) = dialog();
        dialog.custom.select(index);
        let (operation, request) = workbench(dialog.activate(control));
        let mut expected = document();
        expected.widgets.swap(0, 1);
        assert_eq!(request, legacy(id, expected));
        assert_eq!(
            operation,
            mutation(ActionRequest::WidgetMove {
                workspace_id: id,
                revision: REVISION,
                widget_id: widget_id.into(),
                position,
            })
        );
    }
}

#[test]
fn pin_sends_the_toggled_pin_state() {
    for (index, widget_id, pinned) in [(0, "a", true), (1, "b", false)] {
        let (mut dialog, id) = dialog();
        dialog.custom.select(index);
        let (operation, request) = workbench(dialog.activate(CustomPin));
        let mut expected = document();
        expected.widgets[index].pinned = pinned;
        assert_eq!(request, legacy(id, expected));
        assert_eq!(
            operation,
            mutation(ActionRequest::WidgetPin {
                workspace_id: id,
                revision: REVISION,
                widget_id: widget_id.into(),
                pinned,
            })
        );
    }
}

#[test]
fn remove_sends_widget_remove() {
    let (mut dialog, id) = dialog();
    dialog.custom.select(1);
    let (operation, request) = workbench(dialog.activate(CustomRemove));
    let mut expected = document();
    expected.widgets.remove(1);
    assert_eq!(request, legacy(id, expected));
    assert_eq!(
        operation,
        mutation(ActionRequest::WidgetRemove {
            workspace_id: id,
            revision: REVISION,
            widget_id: "b".into(),
        })
    );
}

fn save(dialog: &mut SettingsDialog) -> (WorkbenchOperation, ClientMessage, uuid::Uuid) {
    let (operation, request) = workbench(dialog.activate(CustomSave));
    let token = operation
        .widget_save_token()
        .expect("a widget save carries its draft token");
    (operation, request, token)
}

#[test]
fn saving_an_existing_widget_sends_widget_update() {
    let (mut dialog, id) = dialog();
    dialog.custom.select(0);
    dialog.activate(CustomEdit);
    dialog.set_value(CustomName, "Renamed");
    dialog.set_value(CustomExecutable, "true");
    let (operation, request, token) = save(&mut dialog);
    let saved = sent_document(&request).widgets[0].clone();
    assert_eq!((saved.id.as_str(), saved.name.as_str()), ("a", "Renamed"));
    let mut expected = document();
    expected.widgets[0] = saved.clone();
    assert_eq!(request, legacy(id, expected));
    assert_eq!(
        operation,
        WorkbenchOperation::WidgetMutation {
            action: Box::new(ActionRequest::WidgetUpdate {
                workspace_id: id,
                revision: REVISION,
                widget: saved,
            }),
            save_draft: Some(token),
        }
    );
}

#[test]
fn saving_a_new_widget_sends_widget_create() {
    let (mut dialog, id) = dialog();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Gamma");
    dialog.set_value(CustomExecutable, "true");
    let (operation, request, token) = save(&mut dialog);
    let created = sent_document(&request).widgets[2].clone();
    assert_eq!(created.name, "Gamma");
    let mut expected = document();
    expected.widgets.push(created.clone());
    assert_eq!(request, legacy(id, expected));
    assert_eq!(
        operation,
        WorkbenchOperation::WidgetMutation {
            action: Box::new(ActionRequest::WidgetCreate {
                workspace_id: id,
                revision: REVISION,
                widget: created,
            }),
            save_draft: Some(token),
        }
    );
}

fn load_library_template(dialog: &mut SettingsDialog) -> WidgetTemplate {
    let template = WidgetTemplate {
        id: "status-card".into(),
        name: "Team status".into(),
        definition: Default::default(),
    };
    dialog.custom.accept_template_library(WidgetLibrary {
        revision: 1,
        templates: vec![template.clone()],
    });
    dialog.custom.stage_widget_template(Some(0));
    dialog.custom.load_widget_template().unwrap();
    template
}

#[test]
fn saving_an_existing_widget_with_a_new_template_stays_a_legacy_edit() {
    let (mut dialog, id) = dialog();
    dialog.custom.select(0);
    dialog.activate(CustomEdit);
    let template = load_library_template(&mut dialog);
    let (operation, request, token) = save(&mut dialog);
    assert_eq!(operation, WorkbenchOperation::WidgetEdit(token));
    let sent = sent_document(&request);
    assert_eq!(sent.templates, [template]);
    assert_eq!(sent.widgets[0].template.as_deref(), Some("status-card"));
    let mut expected = document();
    expected.templates = sent.templates.clone();
    expected.widgets[0] = sent.widgets[0].clone();
    assert_eq!(request, legacy(id, expected));
}

#[test]
fn saving_a_new_widget_with_a_new_template_still_sends_widget_create() {
    let (mut dialog, id) = dialog();
    dialog.activate(CustomNew);
    dialog.set_value(CustomName, "Gamma");
    let template = load_library_template(&mut dialog);
    let (operation, request, token) = save(&mut dialog);
    let sent = sent_document(&request);
    assert_eq!(sent.templates, [template]);
    let created = sent.widgets[2].clone();
    let mut expected = document();
    expected.templates = sent.templates.clone();
    expected.widgets.push(created.clone());
    assert_eq!(request, legacy(id, expected));
    assert_eq!(
        operation,
        WorkbenchOperation::WidgetMutation {
            action: Box::new(ActionRequest::WidgetCreate {
                workspace_id: id,
                revision: REVISION,
                widget: created,
            }),
            save_draft: Some(token),
        }
    );
}
