use super::subscription::Subscription;
use crate::registry::Registry;
use daedalus_proto::actions_v2::ActionKind;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use daedalus_proto::{actions::ActionOrigin, actions_v2::SettingsScope, workbench::WorkbenchEdit};

pub(super) async fn dispatch(
    registry: &Registry,
    filter: &Subscription,
    request: ClientMessage,
    origin: ActionOrigin,
) -> Result<ResponsePayload, ProtoError> {
    match request {
        ClientMessage::GetWorkbench { workspace_id } => Ok(ResponsePayload::Workbench(
            registry.workbench(workspace_id).await?,
        )),
        ClientMessage::WatchWorkbench { workspace_id } => {
            filter.watch_workbench(workspace_id).await;
            Ok(ResponsePayload::Workbench(
                registry.workbench(workspace_id).await?,
            ))
        }
        ClientMessage::UpdateWorkbench {
            workspace_id,
            revision,
            document,
            layout_only,
            edit,
        } => {
            let scope = match edit {
                Some(WorkbenchEdit::Widgets) => Some(SettingsScope::Widgets),
                Some(WorkbenchEdit::PaneWidgets) => Some(SettingsScope::PaneWidgets),
                None if layout_only => Some(SettingsScope::Layout),
                None => None,
            };
            Ok(workbench_response(
                registry
                    .update_workbench_settings(workspace_id, revision, document, scope)
                    .await?,
            ))
        }
        ClientMessage::SeedLegacyWorkbench {
            workspace_id,
            document,
        } => {
            let result = registry
                .edit_workbench(workspace_id, None, |current| {
                    let assignments = std::mem::take(&mut current.assignments);
                    *current = document;
                    current.assignments = assignments;
                })
                .await?;
            Ok(workbench_response(result))
        }
        ClientMessage::ListWidgetTemplates => Ok(ResponsePayload::WidgetLibrary(
            registry.workbench_store.library().await?,
        )),
        ClientMessage::UpdateWidgetTemplates {
            revision,
            templates,
        } => {
            use crate::workbench::store::Change;
            Ok(
                match registry
                    .workbench_store
                    .update_library(revision, templates)
                    .await?
                {
                    Change::Applied(library) => ResponsePayload::WidgetLibrary(library),
                    Change::Conflict(library) => ResponsePayload::WidgetLibraryConflict(library),
                },
            )
        }
        ClientMessage::PreviewWorkspaceImport {
            workspace_id,
            source,
            linked,
        } => Ok(ResponsePayload::WorkspaceImportPreview(
            registry
                .preview_workspace_import(workspace_id, source, linked)
                .await?,
        )),
        ClientMessage::ApplyWorkspaceImport {
            workspace_id,
            revision,
            expected_assignments,
            incoming,
            linked,
            resolutions,
        } => Ok(workbench_response(
            registry
                .apply_workspace_import(
                    workspace_id,
                    revision,
                    expected_assignments,
                    incoming,
                    linked,
                    resolutions,
                )
                .await?,
        )),
        ClientMessage::ResolveWorkspaceImport {
            workspace_id,
            revision,
            incoming,
            linked,
            resolutions,
        } => Ok(ResponsePayload::WorkspaceImportPreview(
            registry
                .resolve_workspace_import(workspace_id, revision, incoming, linked, resolutions)
                .await?,
        )),
        ClientMessage::ExportWorkspace { workspace_id } => Ok(ResponsePayload::WorkbenchToml(
            registry.export_workbench(workspace_id).await?,
        )),
        ClientMessage::PreviewWorkspaceCreation {
            root_dir,
            source,
            linked,
        } => Ok(ResponsePayload::WorkspaceCreationPreview(
            registry
                .preview_workspace_creation(root_dir, source, linked)
                .await?,
        )),
        ClientMessage::ApplyWorkspaceCreation { preview } => Ok(ResponsePayload::WorkbenchCreated(
            registry.apply_workspace_creation(preview).await?,
        )),
        ClientMessage::CheckWorkspaceRepo { workspace_id } => {
            Ok(ResponsePayload::WorkspaceRepoStatus(
                registry.workspace_repo_status(workspace_id).await?,
            ))
        }
        ClientMessage::DecodeWidgetTemplate { text } => {
            let document = crate::workbench::documents::parse_template(&text)
                .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
            Ok(ResponsePayload::WidgetTemplate(document.template))
        }
        ClientMessage::EncodeWidgetTemplate { template } => {
            use daedalus_proto::workbench::{TemplateDocument, WORKSPACE_FORMAT_VERSION};
            let text = crate::workbench::documents::serialize_template(&TemplateDocument {
                version: WORKSPACE_FORMAT_VERSION,
                template,
            })
            .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
            Ok(ResponsePayload::WorkbenchToml(text))
        }
        ClientMessage::PreviewWidget {
            workspace_id,
            name,
            definition,
        } => Ok(ResponsePayload::WidgetResult(
            registry
                .preview_widget(workspace_id, name, definition)
                .await?,
        )),
        ClientMessage::GetWidgetResults {
            workspace_id,
            refresh,
        } => {
            let (results, committed) = registry
                .widget_results_tracked(workspace_id, refresh)
                .await?;
            if committed {
                registry
                    .record_action(Some(workspace_id), ActionKind::WidgetRefresh, origin)
                    .await;
            }
            Ok(ResponsePayload::WidgetResults(results))
        }
        ClientMessage::InvokeWidgetAction {
            workspace_id,
            widget,
            action,
        } => {
            let (result, committed) = registry
                .invoke_widget_action_tracked(workspace_id, &widget, &action)
                .await?;
            if committed {
                registry
                    .record_action(Some(workspace_id), ActionKind::WidgetInvoke, origin)
                    .await;
            }
            Ok(ResponsePayload::WidgetAction(result))
        }
        ClientMessage::ActivateWidget {
            workspace_id,
            widget,
            revision,
            action,
            cols,
            rows,
        } => {
            let (result, committed) = registry
                .activate_widget_tracked(
                    workspace_id,
                    &widget,
                    revision,
                    action.as_deref(),
                    (cols, rows),
                )
                .await?;
            if committed {
                registry
                    .record_action(Some(workspace_id), ActionKind::WidgetActivate, origin)
                    .await;
            }
            Ok(ResponsePayload::WidgetAction(result))
        }
        _ => unreachable!("only workbench requests are routed here"),
    }
}

fn workbench_response(
    result: crate::workbench::store::Change<daedalus_proto::workbench::WorkbenchState>,
) -> ResponsePayload {
    use crate::workbench::store::Change;
    match result {
        Change::Applied(state) => ResponsePayload::Workbench(state),
        Change::Conflict(state) => ResponsePayload::WorkbenchConflict(state),
    }
}
