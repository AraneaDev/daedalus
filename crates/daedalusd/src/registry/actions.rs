use super::panes::ProjectCommands;
use super::{DefaultPanes, Registry};
use crate::pane_actor::PaneHandle;
use daedalus_proto::actions::{
    ActionEventPage, ActionOrigin, ActionRequest, ActionResult, MAX_TERMINAL_COLS,
    MAX_TERMINAL_ROWS, MIN_TERMINAL_DIMENSION, PaneProvisionOptions, PaneProvisionOutcome,
    ProvisionState,
};
use daedalus_proto::actions_v2::ActionKind;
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
            ActionRequest::TerminalInput {
                text,
                submit: false,
                ..
            } if text.is_empty() => None,
            ActionRequest::ClosePane { pane_id } | ActionRequest::TerminalInput { pane_id, .. } => {
                Some(self.get_pane(*pane_id).await?.workspace_id())
            }
            ActionRequest::ProvisionWorkspace { workspace_id, .. } => Some(*workspace_id),
            _ => None,
        };
        let action = match &request {
            ActionRequest::WorkspaceState { .. } => ActionKind::WorkspaceState,
            ActionRequest::CreateWorkspace { .. } => ActionKind::CreateWorkspace,
            ActionRequest::ProvisionWorkspace { .. } => ActionKind::ProvisionWorkspace,
            ActionRequest::ClosePane { .. } => ActionKind::ClosePane,
            ActionRequest::TerminalSnapshot { .. } => ActionKind::TerminalSnapshot,
            ActionRequest::TerminalInput { .. } => ActionKind::TerminalInput,
            ActionRequest::SearchPane { .. } => ActionKind::SearchPane,
        };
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
            self.action_log
                .lock()
                .await
                .record(Some(id), action, origin);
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
                validate_dimensions(options.cols, options.rows)?;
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
                validate_dimensions(options.cols, options.rows)?;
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
                        !workspace.stopped
                            && matches!(workspace.default_panes, DefaultPanes::Pending(_)),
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
                send_terminal_input(&self.get_pane(pane_id).await?, text, submit).await?;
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

    pub(super) async fn provision_panes(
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
                    if options.launch_project_commands {
                        ProjectCommands::Launch
                    } else {
                        ProjectCommands::Skip
                    },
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

pub(super) fn validate_dimensions(cols: u16, rows: u16) -> Result<(), ProtoError> {
    if (MIN_TERMINAL_DIMENSION..=MAX_TERMINAL_COLS).contains(&cols)
        && (MIN_TERMINAL_DIMENSION..=MAX_TERMINAL_ROWS).contains(&rows)
    {
        Ok(())
    } else {
        Err(ProtoError::InvalidRequest(format!(
            "Terminal dimensions must be within {MIN_TERMINAL_DIMENSION}–{MAX_TERMINAL_COLS} \
             columns and {MIN_TERMINAL_DIMENSION}–{MAX_TERMINAL_ROWS} rows."
        )))
    }
}

pub(super) async fn send_terminal_input(
    pane: &PaneHandle,
    text: String,
    submit: bool,
) -> Result<(), ProtoError> {
    if text.chars().count() > 4096 {
        return Err(ProtoError::InvalidRequest(
            "Terminal input exceeds 4096 characters.".into(),
        ));
    }
    let mut data = text.into_bytes();
    if submit {
        data.push(b'\r');
    }
    pane.send_input(data).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use tempfile::TempDir;

    #[tokio::test]
    async fn reviewed_launch_keeps_successful_panes_and_retries_pending_assignments() {
        use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
        use daedalus_proto::{Assignment, PaneRole, ProjectSetupBaseline};

        let directory = TempDir::new().unwrap();
        let state_file = directory.path().join("state.json");
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Registry::new_with_state_store(
            Supervisor::with_mode(if cfg!(windows) {
                IsolationMode::WindowsProcessTree
            } else {
                IsolationMode::PgidFallback
            }),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
            Some(crate::persistence::StateStore::new(state_file.clone())),
        );
        let workspace = registry
            .create_workspace_with_mode(
                "Review".into(),
                directory.path().into(),
                Default::default(),
                true,
            )
            .await
            .unwrap();
        let missing = directory.path().join("daedalus-missing-review-command.exe");
        let repairable = Assignment {
            id: "runner".into(),
            name: "Test".into(),
            role: PaneRole::Runner,
            argv: vec![missing.to_string_lossy().into_owned()],
        };
        let assignments = vec![
            Assignment {
                id: "manifest-agent".into(),
                name: "Shell".into(),
                role: PaneRole::Agent,
                argv: vec!["shell".into()],
            },
            repairable,
        ];
        let (ActionValue::Setup(first), _, true) = registry
            .execute_workspace_action(
                ActionRequest::SaveAndLaunch {
                    workspace_id: workspace.id,
                    expected: ProjectSetupBaseline::default(),
                    assignments: assignments.clone(),
                    launch: vec!["manifest-agent".into(), "runner".into()],
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap()
        else {
            panic!("expected committed review");
        };
        let agent = first.outcomes[0].pane.as_ref().unwrap().id;
        assert!(first.outcomes[1].pane.is_none());
        assert_eq!(
            first.outcomes[1].error_code.as_deref(),
            Some("spawn_failed")
        );
        assert_eq!(first.baseline.assignments, Some(assignments.clone()));
        assert_eq!(
            registry.list_workspaces().await[0].setup,
            Some(assignments.clone())
        );
        let saved = crate::persistence::StateStore::new(state_file)
            .load()
            .unwrap();
        assert_eq!(saved.project_setups[0].assignments, assignments);

        let (ActionValue::Setup(retry), _, false) = registry
            .execute_workspace_action(
                ActionRequest::LaunchReviewed {
                    workspace_id: workspace.id,
                    expected: first.baseline,
                    launch: vec!["manifest-agent".into(), "runner".into()],
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap()
        else {
            panic!("retry should leave already-started panes intact");
        };
        assert!(retry.committed);
        assert_eq!(retry.outcomes[0].pane.as_ref().unwrap().id, agent);
        assert!(retry.outcomes[1].pane.is_none());
        assert_eq!(registry.list_workspaces().await[0].panes.len(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&missing, "#!/bin/sh\nprintf 'runner repaired\\n'\n").unwrap();
            std::fs::set_permissions(&missing, std::fs::Permissions::from_mode(0o755)).unwrap();
            let (ActionValue::Setup(repaired), _, true) = registry
                .execute_workspace_action(
                    ActionRequest::LaunchReviewed {
                        workspace_id: workspace.id,
                        expected: retry.baseline.clone(),
                        launch: vec!["manifest-agent".into(), "runner".into()],
                        cols: 80,
                        rows: 24,
                    },
                    None,
                )
                .await
                .unwrap()
            else {
                panic!("the pending command should launch once it is executable");
            };
            assert_eq!(repaired.outcomes[0].pane.as_ref().unwrap().id, agent);
            assert_eq!(
                repaired.outcomes[1].pane.as_ref().unwrap().role,
                PaneRole::Runner
            );
            assert_eq!(registry.list_workspaces().await[0].panes.len(), 2);
        }

        let (ActionValue::Setup(stale), _, false) = registry
            .execute_workspace_action(
                ActionRequest::LaunchReviewed {
                    workspace_id: workspace.id,
                    expected: ProjectSetupBaseline::default(),
                    launch: vec!["manifest-agent".into()],
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap()
        else {
            panic!("expected a stale review");
        };
        assert!(!stale.committed);
        assert!(stale.outcomes.is_empty());
        assert_eq!(stale.baseline, retry.baseline);
        registry.close_all().await;
    }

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
