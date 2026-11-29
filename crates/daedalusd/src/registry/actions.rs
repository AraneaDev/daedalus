use super::{DefaultPanes, Registry};
use daedalus_proto::actions::{
    ActionEventPage, ActionOrigin, ActionRequest, ActionResult, PaneProvisionOptions,
    PaneProvisionOutcome, ProvisionState,
};
use daedalus_proto::{ProtoError, ResponsePayload, WorkspaceId};

impl Registry {
    pub(crate) async fn workspace_action_index(&self) -> Vec<(WorkspaceId, String)> {
        let mut entries: Vec<_> = self
            .workspaces
            .read()
            .await
            .values()
            .map(|workspace| (workspace.slot_index, workspace.id, workspace.name.clone()))
            .collect();
        entries.sort_by_key(|(slot, ..)| *slot);
        let mut result = Vec::with_capacity(entries.len());
        for (_, id, name) in entries {
            result.push((id, self.effective_action_workspace_name(id, name).await));
        }
        result
    }

    async fn effective_action_workspace_name(&self, id: WorkspaceId, name: String) -> String {
        self.configured_workbench(id)
            .await
            .map_or(name, |state| state.document.name)
    }

    pub(crate) async fn action_events(&self, after: u64) -> ActionEventPage {
        self.action_log.lock().await.page(after)
    }

    pub(crate) async fn execute_action_from(
        &self,
        request: ActionRequest,
        origin: ActionOrigin,
    ) -> Result<ActionResult, ProtoError> {
        let workspace = match &request {
            ActionRequest::ClosePane { pane_id } | ActionRequest::TerminalInput { pane_id, .. } => {
                Some(self.get_pane(*pane_id).await?.workspace_id())
            }
            ActionRequest::ProvisionWorkspace { workspace_id, .. } => Some(*workspace_id),
            _ => None,
        };
        let action = request.id();
        let result = self.execute_action(request).await?;
        let workspace = match &result {
            ActionResult::WorkspaceCreated { workspace_id, .. } => Some(*workspace_id),
            ActionResult::WorkspaceProvisioned { outcomes, .. }
                if outcomes.iter().all(|outcome| {
                    !matches!(
                        outcome.state,
                        ProvisionState::Started | ProvisionState::StartedFallbackShell
                    )
                }) =>
            {
                None
            }
            _ => workspace,
        };
        if let Some(id) = workspace {
            self.action_log.lock().await.record(id, action, origin);
        }
        Ok(result)
    }

    pub(crate) async fn execute_action(
        &self,
        request: ActionRequest,
    ) -> Result<ActionResult, ProtoError> {
        match request {
            ActionRequest::CreateWorkspace {
                name,
                root_dir,
                options,
            } => {
                validate_dimensions(&options)?;
                let workspace_id = self
                    .create_workspace(name, root_dir, Default::default())
                    .await?
                    .id;
                let outcomes = self.provision_panes(workspace_id, options).await?;
                Ok(ActionResult::WorkspaceCreated {
                    workspace_id,
                    outcomes,
                })
            }
            ActionRequest::ProvisionWorkspace {
                workspace_id,
                options,
            } => {
                validate_dimensions(&options)?;
                let outcomes = self.provision_panes(workspace_id, options).await?;
                Ok(ActionResult::WorkspaceProvisioned {
                    workspace_id,
                    outcomes,
                })
            }
            ActionRequest::WorkspaceState { workspace_id } => {
                let (name, root_dir, pane_ids, provision_pending) = {
                    let workspaces = self.workspaces.read().await;
                    let workspace = workspaces
                        .get(&workspace_id)
                        .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
                    (
                        workspace.name.clone(),
                        workspace.root_dir.clone(),
                        workspace.pane_ids.clone(),
                        matches!(workspace.default_panes, DefaultPanes::Pending(_)),
                    )
                };
                Ok(ActionResult::WorkspaceState {
                    workspace_id,
                    name: self
                        .effective_action_workspace_name(workspace_id, name)
                        .await,
                    root_dir,
                    pane_ids,
                    provision_pending,
                })
            }
            ActionRequest::ClosePane { pane_id } => {
                self.close_pane(pane_id).await?;
                Ok(ActionResult::PaneClosed { pane_id })
            }
            ActionRequest::TerminalInput {
                pane_id,
                text,
                submit,
            } => {
                if text.chars().count() > 4096 {
                    return Err(ProtoError::InvalidRequest(
                        "Terminal input exceeds 4096 characters.".into(),
                    ));
                }
                let mut data = text.into_bytes();
                if submit {
                    data.push(b'\r');
                }
                self.get_pane(pane_id).await?.send_input(data).await?;
                Ok(ActionResult::TerminalInputAccepted { pane_id })
            }
            ActionRequest::TerminalSnapshot { pane_id } => {
                let snapshot = self.get_pane(pane_id).await?.snapshot().await?;
                let rows = snapshot
                    .rows_data
                    .into_iter()
                    .map(|row| {
                        let text: String = row.cells.into_iter().map(|cell| cell.text).collect();
                        text.trim_end().to_owned()
                    })
                    .collect();
                Ok(ActionResult::TerminalSnapshot { pane_id, rows })
            }
            ActionRequest::SearchPane {
                pane_id,
                query,
                case_sensitive,
            } => {
                let (total_scrollback, matches) = self
                    .get_pane(pane_id)
                    .await?
                    .search(query, case_sensitive)
                    .await?;
                Ok(ActionResult::SearchMatches {
                    pane_id,
                    total_scrollback,
                    matches,
                })
            }
        }
    }

    async fn provision_panes(
        &self,
        workspace_id: WorkspaceId,
        options: PaneProvisionOptions,
    ) -> Result<Vec<PaneProvisionOutcome>, ProtoError> {
        let manifest = self
            .workspaces
            .read()
            .await
            .get(&workspace_id)
            .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?
            .manifest
            .clone();
        let targets = daedalus_proto::project::manifest_launch_targets(
            manifest
                .as_ref()
                .filter(|_| options.launch_project_commands),
            Some(options.agent.as_str()),
        );
        let mut outcomes = Vec::with_capacity(targets.roles.len());
        for (role, target) in targets.roles {
            let (pane_id, state) = match self
                .ensure_default_pane_with_project_commands(
                    workspace_id,
                    role,
                    target.into_command(),
                    options.cols,
                    options.rows,
                    options.launch_project_commands,
                )
                .await
            {
                Ok(ResponsePayload::PaneSpawned(pane)) => {
                    let state = if pane.default_shell_fallback.is_some() {
                        ProvisionState::StartedFallbackShell
                    } else {
                        ProvisionState::Started
                    };
                    (Some(pane.id), state)
                }
                Ok(ResponsePayload::DefaultPaneExisting(Some(pane))) => {
                    (Some(pane.id), ProvisionState::Existing)
                }
                Ok(ResponsePayload::DefaultPaneExisting(None)) => (None, ProvisionState::Skipped),
                _ => (None, ProvisionState::Failed),
            };
            outcomes.push(PaneProvisionOutcome {
                role,
                pane_id,
                state,
            });
        }
        Ok(outcomes)
    }
}

fn validate_dimensions(options: &PaneProvisionOptions) -> Result<(), ProtoError> {
    if (1..=320).contains(&options.cols) && (1..=120).contains(&options.rows) {
        Ok(())
    } else {
        Err(ProtoError::InvalidRequest(
            "Terminal dimensions must be within 1–320 columns and 1–120 rows.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use tempfile::TempDir;

    #[tokio::test]
    async fn workspace_provisioning_retries_without_duplicating_panes() {
        use daedalus_proto::actions::{
            ActionResult, DefaultAgent, PaneProvisionOptions, ProvisionState,
        };

        let directory = TempDir::new().unwrap();
        std::fs::write(
            directory.path().join(".daedalus.toml"),
            "[agent]\ncommand = ['daedalus-unavailable-project-command']\n",
        )
        .unwrap();
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new_with_state_store(
            Supervisor::with_mode(if cfg!(windows) {
                IsolationMode::WindowsProcessTree
            } else {
                IsolationMode::PgidFallback
            }),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
            None,
        );
        let options = PaneProvisionOptions {
            agent: DefaultAgent::Shell,
            cols: 80,
            rows: 24,
            launch_project_commands: false,
        };
        let ActionResult::WorkspaceCreated {
            workspace_id,
            outcomes,
        } = registry
            .execute_action(ActionRequest::CreateWorkspace {
                name: "Shared".into(),
                root_dir: directory.path().into(),
                options: options.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected a created workspace")
        };
        assert_eq!(outcomes.len(), 3);
        assert!(
            outcomes.iter().all(
                |outcome| outcome.pane_id.is_some() && outcome.state == ProvisionState::Started
            )
        );
        let ActionResult::WorkspaceProvisioned {
            outcomes: retried, ..
        } = registry
            .execute_action(ActionRequest::ProvisionWorkspace {
                workspace_id,
                options,
            })
            .await
            .unwrap()
        else {
            panic!("expected provisioning outcomes")
        };
        assert!(retried.iter().zip(&outcomes).all(|(item, first)| {
            item.pane_id == first.pane_id && item.state == ProvisionState::Existing
        }));
        registry.close_all().await;
    }
}
