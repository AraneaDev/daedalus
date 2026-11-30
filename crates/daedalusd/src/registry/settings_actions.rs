use super::Registry;
use super::actions::validate_dimensions;
use super::widget_actions::WidgetEdit;
use crate::workbench::documents::{parse_template, serialize_template};
use crate::workbench::store::Change;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::agent_bus::Request as AgentRequest;
use daedalus_proto::workbench::{TemplateDocument, WORKSPACE_FORMAT_VERSION, WorkbenchState};
use daedalus_proto::{ProtoError, ResponsePayload, WorkspaceId};

type ActionOutcome = (ActionValue, Option<WorkspaceId>, bool);

impl Registry {
    pub(crate) async fn execute_settings_action(
        &self,
        request: ActionRequest,
    ) -> Result<ActionOutcome, ProtoError> {
        use ActionRequest::*;
        use ResponsePayload as Reply;

        let result = match request {
            GetSettings { workspace_id } => read(
                Reply::Workbench(self.workbench(workspace_id).await?),
                Some(workspace_id),
            ),
            UpdateSettings {
                workspace_id,
                revision,
                document,
                scope,
            } => settings_changed(
                self.update_reviewed_workbench(workspace_id, revision, document, scope)
                    .await?,
                workspace_id,
                revision,
            ),
            WidgetCreate {
                workspace_id,
                revision,
                widget,
            } => {
                self.execute_widget_edit(workspace_id, revision, WidgetEdit::Create(widget))
                    .await?
            }
            WidgetUpdate {
                workspace_id,
                revision,
                widget,
            } => {
                self.execute_widget_edit(workspace_id, revision, WidgetEdit::Update(widget))
                    .await?
            }
            WidgetDuplicate {
                workspace_id,
                revision,
                widget_id,
                new_id,
            } => {
                self.execute_widget_edit(
                    workspace_id,
                    revision,
                    WidgetEdit::Duplicate {
                        id: widget_id,
                        new_id,
                    },
                )
                .await?
            }
            WidgetRemove {
                workspace_id,
                revision,
                widget_id,
            } => {
                self.execute_widget_edit(workspace_id, revision, WidgetEdit::Remove(widget_id))
                    .await?
            }
            WidgetMove {
                workspace_id,
                revision,
                widget_id,
                position,
            } => {
                self.execute_widget_edit(
                    workspace_id,
                    revision,
                    WidgetEdit::Move {
                        id: widget_id,
                        position,
                    },
                )
                .await?
            }
            WidgetPin {
                workspace_id,
                revision,
                widget_id,
                pinned,
            } => {
                self.execute_widget_edit(
                    workspace_id,
                    revision,
                    WidgetEdit::Pin {
                        id: widget_id,
                        pinned,
                    },
                )
                .await?
            }
            WidgetPreview {
                workspace_id,
                name,
                definition,
            } => read(
                Reply::WidgetResult(self.preview_widget(workspace_id, name, definition).await?),
                Some(workspace_id),
            ),
            WidgetResults { workspace_id } => read(
                Reply::WidgetResults(self.widget_results(workspace_id, None).await?),
                Some(workspace_id),
            ),
            WidgetRefresh {
                workspace_id,
                widget,
            } => {
                let (results, changed) = self
                    .widget_results_tracked(workspace_id, Some(widget))
                    .await?;
                (
                    Reply::WidgetResults(results).into(),
                    Some(workspace_id),
                    changed,
                )
            }
            WidgetActivate {
                workspace_id,
                widget,
                revision,
                action_id,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                let (result, changed) = self
                    .activate_widget_tracked(
                        workspace_id,
                        &widget,
                        revision,
                        action_id.as_deref(),
                        (cols, rows),
                    )
                    .await?;
                (
                    Reply::WidgetAction(result).into(),
                    Some(workspace_id),
                    changed,
                )
            }
            ListTemplates {} => read(
                Reply::WidgetLibrary(self.workbench_store.library().await?),
                None,
            ),
            UpdateTemplates {
                revision,
                templates,
            } => match self
                .workbench_store
                .update_library(revision, templates)
                .await?
            {
                Change::Applied(library) => {
                    let changed = library.revision != revision;
                    (Reply::WidgetLibrary(library).into(), None, changed)
                }
                Change::Conflict(library) => read(Reply::WidgetLibraryConflict(library), None),
            },
            DecodeTemplate { text } => {
                let document = parse_template(&text)
                    .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
                read(Reply::WidgetTemplate(document.template), None)
            }
            EncodeTemplate { template } => {
                let text = serialize_template(&TemplateDocument {
                    version: WORKSPACE_FORMAT_VERSION,
                    template,
                })
                .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
                read(Reply::WorkbenchToml(text), None)
            }
            PreviewImport {
                workspace_id,
                source,
                linked,
            } => read(
                Reply::WorkspaceImportPreview(
                    self.preview_workspace_import(workspace_id, source, linked)
                        .await?,
                ),
                Some(workspace_id),
            ),
            ResolveImport {
                workspace_id,
                revision,
                incoming,
                linked,
                resolutions,
            } => read(
                Reply::WorkspaceImportPreview(
                    self.resolve_workspace_import(
                        workspace_id,
                        revision,
                        incoming,
                        linked,
                        resolutions,
                    )
                    .await?,
                ),
                Some(workspace_id),
            ),
            ApplyImport {
                workspace_id,
                revision,
                expected_assignments,
                incoming,
                linked,
                resolutions,
            } => settings_changed(
                self.apply_workspace_import(
                    workspace_id,
                    revision,
                    Some(expected_assignments),
                    incoming,
                    linked,
                    resolutions,
                )
                .await?,
                workspace_id,
                revision,
            ),
            ExportWorkspace { workspace_id } => read(
                Reply::WorkbenchToml(self.export_workbench(workspace_id).await?),
                Some(workspace_id),
            ),
            PreviewCreation {
                root_dir,
                source,
                linked,
            } => read(
                Reply::WorkspaceCreationPreview(
                    self.preview_workspace_creation(root_dir, source, linked)
                        .await?,
                ),
                None,
            ),
            ApplyCreation { preview } => {
                let mut workspace = self.apply_workspace_creation(preview).await?;
                workspace.injected_env.clear();
                let id = workspace.id;
                (Reply::WorkbenchCreated(workspace).into(), Some(id), true)
            }
            RepoStatus { workspace_id } => read(
                Reply::WorkspaceRepoStatus(self.workspace_repo_status(workspace_id).await?),
                Some(workspace_id),
            ),
            AgentJoin {
                workspace_id,
                name,
                pane,
            } => {
                self.execute_bus_action(workspace_id, AgentRequest::Join { name, pane })
                    .await?
            }
            AgentLeave { workspace_id, name } => {
                self.execute_bus_action(workspace_id, AgentRequest::Leave { name })
                    .await?
            }
            AgentSelectOrchestrator { workspace_id, name } => {
                self.execute_bus_action(workspace_id, AgentRequest::SelectOrchestrator { name })
                    .await?
            }
            AgentList { workspace_id } => {
                self.execute_bus_action(workspace_id, AgentRequest::List)
                    .await?
            }
            AgentBoard { workspace_id } => {
                self.execute_bus_action(workspace_id, AgentRequest::Board)
                    .await?
            }
            AgentSetApprovalMode { workspace_id, mode } => {
                self.execute_bus_action(workspace_id, AgentRequest::SetApprovalMode { mode })
                    .await?
            }
            AgentDispatch {
                workspace_id,
                from,
                to,
                goal,
                done_when,
                artifacts,
            } => {
                self.execute_bus_action(
                    workspace_id,
                    AgentRequest::Dispatch {
                        from,
                        to,
                        goal,
                        done_when,
                        artifacts,
                    },
                )
                .await?
            }
            AgentDispatchChecked {
                workspace_id,
                from,
                to,
                goal,
                done_when,
                artifacts,
                expected_mode,
            } => {
                let (reply, changed) = self
                    .agent_bus_with_expected_mode(
                        workspace_id,
                        AgentRequest::Dispatch {
                            from,
                            to,
                            goal,
                            done_when,
                            artifacts,
                        },
                        Some(expected_mode),
                    )
                    .await?;
                (Reply::AgentBus(reply).into(), Some(workspace_id), changed)
            }
            AgentApprove { workspace_id, task } => {
                self.execute_bus_action(workspace_id, AgentRequest::Approve { task })
                    .await?
            }
            AgentReject { workspace_id, task } => {
                self.execute_bus_action(workspace_id, AgentRequest::Reject { task })
                    .await?
            }
            AgentClaim { workspace_id, name } => {
                self.execute_bus_action(workspace_id, AgentRequest::Claim { name })
                    .await?
            }
            AgentFinish {
                workspace_id,
                name,
                task,
                outcome,
                result,
            } => {
                self.execute_bus_action(
                    workspace_id,
                    AgentRequest::Finish {
                        name,
                        task,
                        outcome,
                        result,
                    },
                )
                .await?
            }
            AgentCancel {
                workspace_id,
                from,
                task,
            } => {
                self.execute_bus_action(workspace_id, AgentRequest::Cancel { from, task })
                    .await?
            }
            AgentSend {
                workspace_id,
                from,
                to,
                text,
            } => {
                self.execute_bus_action(workspace_id, AgentRequest::Send { from, to, text })
                    .await?
            }
            AgentInbox {
                workspace_id,
                name,
                after,
            } => {
                self.execute_bus_action(workspace_id, AgentRequest::Inbox { name, after })
                    .await?
            }
            AgentTimeline {
                workspace_id,
                after,
            } => {
                self.execute_bus_action(workspace_id, AgentRequest::Timeline { after })
                    .await?
            }
            PublishStatus {
                workspace_id,
                source,
                level,
                label,
                detail,
            } => {
                let (_, workspace_id, changed) = self
                    .publish_external_status_tracked(
                        Some(workspace_id),
                        None,
                        source,
                        level,
                        label,
                        detail,
                    )
                    .await?;
                (Reply::Ok.into(), Some(workspace_id), changed)
            }
            ClearStatus {
                workspace_id,
                source,
            } => {
                let (workspace_id, changed) = self
                    .clear_external_status_tracked(Some(workspace_id), None, source)
                    .await?;
                (Reply::Ok.into(), Some(workspace_id), changed)
            }
            SetAgentStatus { pane_id, state } => {
                let (workspace_id, changed) = self
                    .set_agent_state_tracked(Some(pane_id), None, None, state)
                    .await?;
                (Reply::Ok.into(), Some(workspace_id), changed)
            }
            ReadActivity {
                workspace_id,
                after,
            } => read(
                Reply::Activity(self.read_activity(workspace_id, after).await?),
                Some(workspace_id),
            ),
            _ => {
                return Err(ProtoError::Internal(
                    "The action does not belong to the settings and coordination domain.".into(),
                ));
            }
        };
        Ok(result)
    }

    async fn execute_widget_edit(
        &self,
        workspace_id: WorkspaceId,
        revision: u64,
        edit: WidgetEdit,
    ) -> Result<ActionOutcome, ProtoError> {
        let result = self.edit_widget(workspace_id, revision, edit).await?;
        Ok(settings_changed(result, workspace_id, revision))
    }

    async fn execute_bus_action(
        &self,
        workspace_id: WorkspaceId,
        request: AgentRequest,
    ) -> Result<ActionOutcome, ProtoError> {
        let (reply, changed) = self.agent_bus_tracked(workspace_id, request).await?;
        Ok((
            ResponsePayload::AgentBus(reply).into(),
            Some(workspace_id),
            changed,
        ))
    }
}

fn read(payload: ResponsePayload, workspace: Option<WorkspaceId>) -> ActionOutcome {
    (payload.into(), workspace, false)
}

fn settings_changed(
    result: Change<WorkbenchState>,
    workspace: WorkspaceId,
    expected_revision: u64,
) -> ActionOutcome {
    match result {
        Change::Applied(state) => {
            let changed = state.revision != expected_revision;
            (
                ResponsePayload::Workbench(state).into(),
                Some(workspace),
                changed,
            )
        }
        Change::Conflict(state) => read(ResponsePayload::WorkbenchConflict(state), Some(workspace)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::Registry;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::actions_v2::{ActionRequest, ActionValue, SettingsScope};
    use daedalus_proto::agent_bus::{ApprovalMode, Reply};
    use daedalus_proto::workbench::{WidgetInstance, WorkbenchState};
    use daedalus_proto::{PaneRole, ResponsePayload, WorkspaceId};

    async fn workspace(root: &std::path::Path) -> (Registry, WorkspaceId) {
        let (events, _) = tokio::sync::broadcast::channel(16);
        let registry = Registry::new(
            Supervisor::with_mode(if cfg!(windows) {
                IsolationMode::WindowsProcessTree
            } else {
                IsolationMode::PgidFallback
            }),
            ShellIntegration::prepare(root).unwrap(),
            events,
        );
        let id = registry
            .create_workspace("Settings fixture".into(), root.into(), Default::default())
            .await
            .unwrap()
            .id;
        (registry, id)
    }

    fn applied(value: ActionValue) -> WorkbenchState {
        let ActionValue::Rpc(payload) = value else {
            panic!("expected RPC reply")
        };
        let ResponsePayload::Workbench(state) = *payload else {
            panic!("expected workbench state")
        };
        state
    }

    #[tokio::test]
    async fn stale_first_settings_and_import_writes_preserve_newer_launch_assignments() {
        use daedalus_proto::{Assignment, PaneRole};
        let directory = tempfile::TempDir::new().unwrap();
        let (registry, workspace_id) = workspace(directory.path()).await;
        let mut draft = registry.workbench(workspace_id).await.unwrap().document;
        let assignment = Assignment {
            id: "runner".into(),
            name: "Check".into(),
            role: PaneRole::Runner,
            argv: vec!["cargo".into(), "check".into()],
        };
        registry
            .set_project_setup(workspace_id, vec![assignment.clone()])
            .await
            .unwrap();
        draft.name = "Stale settings".into();
        let (result, _, committed) = registry
            .execute_settings_action(ActionRequest::UpdateSettings {
                workspace_id,
                revision: 0,
                document: draft,
                scope: None,
            })
            .await
            .unwrap();
        assert!(!committed);
        assert!(matches!(result, ActionValue::Rpc(reply)
            if matches!(reply.as_ref(), ResponsePayload::WorkbenchConflict(state)
                if state.revision == 0 && state.document.assignments == [assignment.clone()])));
        let incoming = daedalus_proto::workbench::WorkspaceDocument::new("Stale import".into());
        let (result, _, committed) = registry
            .execute_settings_action(ActionRequest::ApplyImport {
                workspace_id,
                revision: 0,
                expected_assignments: Vec::new(),
                incoming,
                linked: false,
                resolutions: Default::default(),
            })
            .await
            .unwrap();
        assert!(!committed);
        assert!(matches!(result, ActionValue::Rpc(reply)
            if matches!(reply.as_ref(), ResponsePayload::WorkbenchConflict(state)
                if state.revision == 0 && state.document.assignments == [assignment.clone()])));
        assert_eq!(
            registry
                .workbench(workspace_id)
                .await
                .unwrap()
                .document
                .assignments,
            [assignment]
        );
    }

    #[tokio::test]
    async fn widget_template_creation_is_guarded_and_noop_edits_keep_the_revision() {
        let directory = tempfile::TempDir::new().unwrap();
        let (registry, workspace_id) = workspace(directory.path()).await;
        let template = registry
            .workbench_store
            .library()
            .await
            .unwrap()
            .templates
            .remove(0);
        let widget = WidgetInstance {
            id: "my-widget".into(),
            name: "My widget".into(),
            pinned: false,
            template: Some(template.id.clone()),
            definition: None,
        };
        let create = ActionRequest::WidgetCreate {
            workspace_id,
            revision: 0,
            widget: widget.clone(),
        };
        let (reply, Some(changed_id), true) = registry
            .execute_settings_action(create.clone())
            .await
            .unwrap()
        else {
            panic!("expected widget creation");
        };
        let state = applied(reply);
        assert_eq!(changed_id, workspace_id);
        assert_eq!(state.revision, 1);
        assert_eq!(state.document.widgets, vec![widget.clone()]);
        assert_eq!(state.document.templates, vec![template]);

        let (ActionValue::Rpc(reply), _, false) =
            registry.execute_settings_action(create).await.unwrap()
        else {
            panic!("expected stale creation to leave state untouched");
        };
        assert_eq!(*reply, ResponsePayload::WorkbenchConflict(state.clone()));
        let (reply, _, false) = registry
            .execute_settings_action(ActionRequest::WidgetPin {
                workspace_id,
                revision: state.revision,
                widget_id: widget.id,
                pinned: false,
            })
            .await
            .unwrap()
        else {
            panic!("pinning an already unpinned widget is a no-op");
        };
        assert_eq!(applied(reply), state);
    }

    #[tokio::test]
    async fn scoped_layout_update_preserves_other_fields_and_blocks_a_stale_import() {
        let directory = tempfile::TempDir::new().unwrap();
        let (registry, workspace_id) = workspace(directory.path()).await;
        let initial = registry.workbench(workspace_id).await.unwrap();
        assert_eq!(
            registry
                .execute_settings_action(ActionRequest::UpdateSettings {
                    workspace_id,
                    revision: initial.revision,
                    document: initial.document.clone(),
                    scope: Some(SettingsScope::Layout),
                })
                .await
                .unwrap(),
            (
                ResponsePayload::Workbench(initial.clone()).into(),
                Some(workspace_id),
                false
            )
        );
        let mut draft = initial.document.clone();
        draft.name = "Ignore other fields".into();
        draft.layout.split_view = true;
        let (reply, _, true) = registry
            .execute_settings_action(ActionRequest::UpdateSettings {
                workspace_id,
                revision: initial.revision,
                document: draft,
                scope: Some(SettingsScope::Layout),
            })
            .await
            .unwrap()
        else {
            panic!("expected settings to commit");
        };
        let current = applied(reply);
        assert_eq!(current.document.name, initial.document.name);
        assert!(current.document.layout.split_view);
        let (ActionValue::Rpc(reply), _, false) = registry
            .execute_settings_action(ActionRequest::ApplyImport {
                workspace_id,
                revision: initial.revision,
                expected_assignments: Vec::new(),
                incoming: initial.document,
                linked: false,
                resolutions: Default::default(),
            })
            .await
            .unwrap()
        else {
            panic!("expected import conflict");
        };
        assert_eq!(*reply, ResponsePayload::WorkbenchConflict(current));
    }

    #[tokio::test]
    async fn clear_all_removes_only_published_sources_and_a_second_clear_is_a_noop() {
        let directory = tempfile::TempDir::new().unwrap();
        let (registry, workspace_id) = workspace(directory.path()).await;
        for source in ["checks", "deployment"] {
            assert!(
                registry
                    .execute_settings_action(ActionRequest::PublishStatus {
                        workspace_id,
                        source: source.into(),
                        level: daedalus_proto::StatusLevel::Info,
                        label: "Ready".into(),
                        detail: None,
                    })
                    .await
                    .unwrap()
                    .2
            );
        }
        let missing = ActionRequest::ClearStatus {
            workspace_id,
            source: Some("missing".into()),
        };
        assert!(!registry.execute_settings_action(missing).await.unwrap().2);
        assert_eq!(
            registry
                .workspace_state(workspace_id)
                .await
                .unwrap()
                .external_statuses
                .len(),
            2
        );
        let clear = ActionRequest::ClearStatus {
            workspace_id,
            source: None,
        };
        assert!(
            registry
                .execute_settings_action(clear.clone())
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .workspace_state(workspace_id)
                .await
                .unwrap()
                .external_statuses
                .is_empty()
        );
        assert!(!registry.execute_settings_action(clear).await.unwrap().2);
    }

    #[tokio::test]
    async fn agent_actions_preserve_eligibility_approval_and_commit_once_on_concurrent_approval() {
        let directory = tempfile::TempDir::new().unwrap();
        let (registry, workspace_id) = workspace(directory.path()).await;
        let mut members = Vec::new();
        for role in [PaneRole::Runner, PaneRole::Agent, PaneRole::Agent] {
            members.push(
                registry
                    .spawn_pane(workspace_id, role, None, None, 80, 24, Default::default())
                    .await
                    .unwrap()
                    .id,
            );
        }
        let join = |name: &str, pane| ActionRequest::AgentJoin {
            workspace_id,
            name: name.into(),
            pane,
        };
        assert!(
            registry
                .execute_settings_action(join("runner", members[0]))
                .await
                .is_err()
        );
        assert!(
            registry
                .execute_settings_action(join("lead", members[1]))
                .await
                .unwrap()
                .2
        );
        assert!(
            !registry
                .execute_settings_action(join("lead", members[1]))
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .execute_settings_action(join("member", members[2]))
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .execute_settings_action(ActionRequest::AgentSelectOrchestrator {
                    workspace_id,
                    name: "lead".into(),
                })
                .await
                .unwrap()
                .2
        );
        assert!(
            !registry
                .execute_settings_action(ActionRequest::AgentSetApprovalMode {
                    workspace_id,
                    mode: ApprovalMode::RequireApproval,
                })
                .await
                .unwrap()
                .2
        );

        let (ActionValue::Rpc(proposal), _, true) = registry
            .execute_settings_action(ActionRequest::AgentDispatch {
                workspace_id,
                from: "lead".into(),
                to: "member".into(),
                goal: "Review the fixture".into(),
                done_when: "Review recorded".into(),
                artifacts: Vec::new(),
            })
            .await
            .unwrap()
        else {
            panic!("expected a proposal");
        };
        let ResponsePayload::AgentBus(Reply::Proposed { task }) = *proposal else {
            panic!("default mode needs approval");
        };
        let claim = || ActionRequest::AgentClaim {
            workspace_id,
            name: "member".into(),
        };
        let (none, _, false) = registry.execute_settings_action(claim()).await.unwrap() else {
            panic!("claiming an unapproved task cannot commit");
        };
        assert_eq!(
            none,
            ResponsePayload::AgentBus(Reply::Claimed { task: None }).into()
        );

        let approve = || ActionRequest::AgentApprove {
            workspace_id,
            task: task.id,
        };
        let (a, b) = tokio::join!(
            registry.execute_settings_action(approve()),
            registry.execute_settings_action(approve())
        );
        let (a, _, a_changed) = a.unwrap();
        let (b, _, b_changed) = b.unwrap();
        assert_eq!(a, b);
        assert_ne!(a_changed, b_changed);
        assert!(registry.execute_settings_action(claim()).await.unwrap().2);
        assert!(!registry.execute_settings_action(claim()).await.unwrap().2);
        registry.close_all().await;
    }
}
