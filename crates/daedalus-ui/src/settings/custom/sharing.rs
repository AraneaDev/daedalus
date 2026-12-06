use super::{Control, SettingsDialog};
use crate::local_document::{SHARING_TEXT_LIMIT, read_text};
use Control::*;
use daedalus_proto::workbench::{ConflictChoice, WidgetTemplate, WorkspaceImportSource};
use daedalus_proto::{ClientMessage, WorkspaceId};
use std::path::Path;

impl SettingsDialog {
    pub(super) fn sharing_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![
            pages,
            vec![CustomPath, SharingChooseImport],
            vec![CustomRoot],
            vec![CustomImport, CustomRepo],
            vec![SharingChooseExport],
            vec![CustomImportTemplate, CustomExportTemplate],
        ];
        if self.custom.sharing.import.is_some() || self.custom.sharing.creation.is_some() {
            self.append_detail_rows(&mut rows);
            if self.next_import_conflict().is_some() {
                rows.push(vec![CustomResolve, CustomResolveIncoming]);
            }
            rows.push(vec![CustomApplyImport]);
        }
        rows.push(vec![CustomBack, Cancel]);
        rows
    }

    pub(super) fn sharing_label(&self, control: Control) -> Option<String> {
        Some(match control {
            CustomImport => "Preview workspace import".into(),
            SharingChooseImport => "Choose TOML file".into(),
            SharingChooseExport | CustomExport => "Export workspace TOML".into(),
            CustomImportTemplate => "Import widget template".into(),
            CustomExportTemplate => "Export selected template".into(),
            CustomRepo => "Preview shared repo file".into(),
            CustomApplyImport => "Apply workspace".into(),
            CustomResolve => format!(
                "Keep local · {}",
                self.import_conflict()
                    .and_then(|conflict| conflict.local.as_deref())
                    .unwrap_or("Remove")
            ),
            CustomResolveIncoming => format!(
                "Use repo · {}",
                self.import_conflict()
                    .and_then(|conflict| conflict.incoming.as_deref())
                    .unwrap_or("Remove")
            ),
            _ => return None,
        })
    }

    pub(super) fn sharing_command(
        &mut self,
        id: WorkspaceId,
        control: Control,
    ) -> Result<Option<ClientMessage>, String> {
        let editor = &mut self.custom;
        match control {
            CustomImport | CustomRepo => {
                editor.clear_import_review();
                let (source, source_label) = if control == CustomRepo {
                    (
                        WorkspaceImportSource::Repo,
                        "Repository configuration".into(),
                    )
                } else {
                    let path = self
                        .sharing_import_file
                        .as_deref()
                        .map_or_else(|| file_path(&editor.sharing.path).map(Path::new), Ok)?;
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    (
                        WorkspaceImportSource::Text(read_file(path)?),
                        name.into_owned(),
                    )
                };
                let root = editor.sharing.new_root.trim().to_owned();
                if !root.is_empty() {
                    editor.set_import_review_scope(source_label, format!("New workspace · {root}"));
                    return Ok(Some(ClientMessage::PreviewWorkspaceCreation {
                        root_dir: root.into(),
                        source,
                        linked: control == CustomRepo,
                    }));
                }
                let destination = if self.sharing_workspace_label.is_empty() {
                    "Current workspace"
                } else {
                    self.sharing_workspace_label.as_str()
                };
                editor.set_import_review_scope(source_label, destination.into());
                return Ok(Some(ClientMessage::PreviewWorkspaceImport {
                    workspace_id: id,
                    source,
                    linked: control == CustomRepo,
                }));
            }
            CustomExport => {
                file_path(&editor.sharing.path)?;
                return Ok(Some(ClientMessage::ExportWorkspace { workspace_id: id }));
            }
            CustomImportTemplate => {
                return Ok(Some(ClientMessage::DecodeWidgetTemplate {
                    text: read_file(Path::new(file_path(&editor.sharing.path)?))?,
                }));
            }
            CustomExportTemplate => {
                let widget = editor
                    .selected()
                    .cloned()
                    .ok_or("Select a widget to export")?;
                let definition = editor
                    .state
                    .as_ref()
                    .and_then(|state| state.document.widget_definition(&widget))
                    .cloned()
                    .ok_or("No widget definition")?;
                file_path(&editor.sharing.path)?;
                return Ok(Some(ClientMessage::EncodeWidgetTemplate {
                    template: WidgetTemplate {
                        id: widget.id,
                        name: widget.name,
                        definition,
                    },
                }));
            }
            CustomResolve | CustomResolveIncoming => {
                if let Some(preview) = &editor.sharing.import
                    && preview.workspace_id == id
                    && let Some(conflict) = preview.conflicts.first()
                {
                    editor.sharing.resolutions.insert(
                        conflict.path.clone(),
                        if control == CustomResolve {
                            ConflictChoice::Local
                        } else {
                            ConflictChoice::Incoming
                        },
                    );
                    return Ok(Some(ClientMessage::ResolveWorkspaceImport {
                        workspace_id: id,
                        revision: preview.revision,
                        incoming: preview.incoming.clone(),
                        linked: preview.linked,
                        resolutions: editor.sharing.resolutions.clone(),
                    }));
                }
            }
            CustomApplyImport => {
                if let Some(preview) = &editor.sharing.creation {
                    return Ok(Some(ClientMessage::ApplyWorkspaceCreation {
                        preview: preview.clone(),
                    }));
                }
                let preview = editor
                    .sharing
                    .import
                    .as_ref()
                    .ok_or("Preview the import first")?;
                if preview.workspace_id != id {
                    return Err("The workspace changed. Preview the import again.".into());
                }
                return Ok(Some(ClientMessage::ApplyWorkspaceImport {
                    workspace_id: id,
                    revision: preview.revision,
                    expected_assignments: Some(preview.current.assignments.clone()),
                    incoming: preview.incoming.clone(),
                    linked: preview.linked,
                    resolutions: editor.sharing.resolutions.clone(),
                }));
            }
            _ => {}
        }
        Ok(None)
    }

    pub(in crate::settings) fn next_import_conflict(&self) -> Option<&str> {
        self.import_conflict()
            .map(|conflict| conflict.path.as_str())
    }

    fn import_conflict(&self) -> Option<&daedalus_proto::workbench::MergeConflict> {
        self.custom.sharing.conflict()
    }

    pub(super) fn can_apply_import(&self) -> bool {
        self.custom.sharing.active
            && !self.custom.is_reviewing_import()
            && (self.custom.sharing.creation.is_some()
                || self.custom.sharing.import.as_ref().is_some_and(|preview| {
                    self.widget_workspace == Some(preview.workspace_id)
                        && preview.conflicts.is_empty()
                        && self
                            .custom
                            .state
                            .as_ref()
                            .is_none_or(|state| state.revision <= preview.revision)
                }))
    }
}

fn file_path(path: &str) -> Result<&str, String> {
    let path = path.trim();
    if path.is_empty() {
        Err("Enter a TOML file path on this computer.".into())
    } else {
        Ok(path)
    }
}

fn read_file(path: &Path) -> Result<String, String> {
    read_text(path, Some(SHARING_TEXT_LIMIT)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_imports_reject_files_over_the_text_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("share.toml");
        let mut settings = SettingsDialog::default();
        settings.custom.sharing.path = path.to_str().unwrap().into();
        let workspace = WorkspaceId::new();
        for control in [CustomImport, CustomImportTemplate] {
            std::fs::write(&path, "name = 'Example'").unwrap();
            assert!(
                settings
                    .sharing_command(workspace, control)
                    .unwrap()
                    .is_some()
            );

            std::fs::File::create(&path)
                .unwrap()
                .set_len(SHARING_TEXT_LIMIT as u64 + 1)
                .unwrap();
            assert_eq!(
                settings
                    .sharing_command(workspace, control)
                    .err()
                    .as_deref(),
                Some("The selected file exceeds the text limit.")
            );
        }
    }
}
