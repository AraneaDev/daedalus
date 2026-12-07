use super::{DaedalusApp, import_review};
use daedalus_proto::{ResponsePayload, WorkspaceInfo};
use daedalus_ui::bridge::WorkbenchOperation;

impl DaedalusApp {
    pub(super) fn workspace_sharing_response(
        &mut self,
        settings: bool,
        operation: WorkbenchOperation,
        response: ResponsePayload,
    ) {
        match response {
            ResponsePayload::WorkspaceImportPreview(preview)
                if settings && matches!(operation, WorkbenchOperation::ImportPreview(_)) =>
            {
                let result = import_review::project(
                    format!(
                        "{} · Assignments {} · Widgets {} · Templates {}",
                        preview.proposed.name,
                        preview.proposed.assignments.len(),
                        preview.proposed.widgets.len(),
                        preview.proposed.templates.len()
                    ),
                    Some(&preview.current),
                    &preview.proposed,
                );
                let editor = &mut self.state.settings.custom;
                editor.show_import_review(result);
                editor.sharing.import = Some(preview);
            }
            ResponsePayload::WorkspaceCreationPreview(preview)
                if settings && matches!(operation, WorkbenchOperation::ImportPreview(_)) =>
            {
                let result = import_review::project(
                    format!(
                        "Create {} in {}",
                        preview.incoming.name,
                        preview.root_dir.display()
                    ),
                    None,
                    &preview.incoming,
                );
                let editor = &mut self.state.settings.custom;
                editor.set_import_review_destination(format!(
                    "New workspace · {}",
                    preview.root_dir.display()
                ));
                editor.show_import_review(result);
                editor.sharing.creation = Some(preview);
            }
            ResponsePayload::WorkbenchCreated(workspace)
                if matches!(operation, WorkbenchOperation::ImportCreation { .. }) =>
            {
                self.register_imported_workspace(workspace, true);
            }
            ResponsePayload::WorkbenchToml(text) => {
                if let WorkbenchOperation::Export(path) = operation {
                    match daedalus_ui::local_document::write_text(&path, &text) {
                        Ok(()) => self.show_toast(format!("Exported {}", path.display()), false),
                        Err(error) if settings => self.state.settings.show_error(error.to_string()),
                        Err(error) => self.show_toast(error.to_string(), true),
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn register_imported_workspace(&mut self, workspace: WorkspaceInfo, select: bool) {
        let id = workspace.id;
        self.project_setups.absorb(std::slice::from_ref(&workspace));
        self.state.upsert_workspace(workspace);
        if select {
            self.state.select_workspace(id);
            self.state.settings.close();
            self.ensure_active_workspace_panes();
        }
        self.schedule_resize_flush();
        self.request_redraw();
    }
}
