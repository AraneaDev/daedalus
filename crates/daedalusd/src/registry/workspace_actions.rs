use super::Registry;
use super::actions::{send_terminal_input, validate_dimensions};
use crate::pane_actor::PaneHandle;
use daedalus_proto::actions::{PaneProvisionOutcome, ProvisionState};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue, BranchIntent, ProvisionedWorkspace};
use daedalus_proto::{
    PaneId, PaneRole, PaneStatus, ProtoError, ResponsePayload, SetupInspection, WorkspaceId,
    WorkspaceInfo,
};
use std::path::PathBuf;
use uuid::Uuid;

const MAX_TERMINAL_INPUT_BYTES: usize = 256 * 1024;
const MAX_SCROLLBACK_ROWS: usize = 256;

impl Registry {
    pub(crate) async fn execute_workspace_action(
        &self,
        request: ActionRequest,
        session: Option<Uuid>,
    ) -> Result<(ActionValue, Option<WorkspaceId>, bool), ProtoError> {
        use ActionRequest::*;
        use ResponsePayload as Reply;

        let result = match request {
            WorkspaceList {} => {
                let mut workspaces = self.list_workspaces().await;
                for workspace in &mut workspaces {
                    workspace.injected_env.clear();
                }
                (Reply::Workspaces(workspaces).into(), None, false)
            }
            WorkspaceState { workspace_id } => {
                let mut workspace = self.workspace_state(workspace_id).await?;
                workspace.injected_env.clear();
                (
                    Reply::WorkspaceResolved(workspace).into(),
                    Some(workspace_id),
                    false,
                )
            }
            RecentProjects {} => (
                Reply::RecentProjects(self.recent_projects().await).into(),
                None,
                false,
            ),
            CreateManualWorkspace { name, root_dir } => {
                let mut workspace = self
                    .create_workspace_with_mode(name, root_dir, Default::default(), true)
                    .await?;
                let id = workspace.id;
                workspace.injected_env.clear();
                (Reply::WorkspaceCreated(workspace).into(), Some(id), true)
            }
            CreateWorkspace {
                name,
                root_dir,
                options,
                env,
            } => {
                validate_dimensions(options.cols, options.rows)?;
                let workspace = self
                    .create_workspace(name, root_dir, env.unwrap_or_default())
                    .await?;
                let outcomes = self.provision_panes(workspace.id, options).await?;
                provisioned(workspace.id, outcomes, true)
            }
            ProvisionWorkspace {
                workspace_id,
                options,
            } => {
                validate_dimensions(options.cols, options.rows)?;
                let outcomes = self.provision_panes(workspace_id, options).await?;
                let changed = outcomes.iter().any(|outcome| {
                    matches!(
                        outcome.state,
                        ProvisionState::Started | ProvisionState::StartedFallbackShell
                    )
                });
                provisioned(workspace_id, outcomes, changed)
            }
            CloseWorkspace {
                workspace_id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
            } => {
                if force_remove_worktree && !remove_worktree {
                    return Err(ProtoError::InvalidRequest(
                        "Force removal requires requesting worktree removal.".into(),
                    ));
                }
                self.close_workspace(
                    workspace_id,
                    compose_down,
                    remove_worktree,
                    force_remove_worktree,
                )
                .await?;
                (Reply::Ok.into(), Some(workspace_id), true)
            }
            DiscoverWorktrees { repo_dir } => (
                Reply::Worktrees(self.discover_worktrees(repo_dir).await?).into(),
                None,
                false,
            ),
            CreateWorktree {
                repo_dir,
                branch,
                intent,
                options,
            } => {
                validate_dimensions(options.cols, options.rows)?;
                let workspace = self
                    .create_worktree_workspace(
                        repo_dir,
                        branch,
                        intent == BranchIntent::Create,
                        Default::default(),
                    )
                    .await?;
                let outcomes = self.provision_panes(workspace.id, options).await?;
                provisioned(workspace.id, outcomes, true)
            }
            InspectSetup {
                root_dir,
                executables,
            } => (
                Reply::SetupInspection(Self::inspect_project_setup(root_dir, executables).await?)
                    .into(),
                None,
                false,
            ),
            SaveAndLaunch {
                workspace_id,
                expected,
                assignments,
                launch,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                let (result, changed) = self
                    .launch_setup_review(
                        workspace_id,
                        expected,
                        Some(assignments),
                        launch,
                        cols,
                        rows,
                    )
                    .await?;
                (ActionValue::Setup(result), Some(workspace_id), changed)
            }
            LaunchReviewed {
                workspace_id,
                expected,
                launch,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                let (result, changed) = self
                    .launch_setup_review(workspace_id, expected, None, launch, cols, rows)
                    .await?;
                (ActionValue::Setup(result), Some(workspace_id), changed)
            }
            Install {
                workspace_id,
                argv,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                if argv.first().is_none_or(|entry| entry.trim().is_empty())
                    || argv.iter().any(|entry| entry.contains('\0'))
                {
                    return Err(ProtoError::InvalidRequest(
                        "Choose a valid installer command.".into(),
                    ));
                }
                let pane = self
                    .spawn_pane(
                        workspace_id,
                        PaneRole::Runner,
                        Some(argv),
                        None,
                        cols,
                        rows,
                        Default::default(),
                    )
                    .await?;
                (Reply::PaneSpawned(pane).into(), Some(workspace_id), true)
            }
            SpawnPane {
                workspace_id,
                role,
                command,
                shell,
                cols,
                rows,
                env,
            } => {
                validate_dimensions(cols, rows)?;
                let pane = self
                    .spawn_pane(workspace_id, role, command, shell, cols, rows, env)
                    .await?;
                (Reply::PaneSpawned(pane).into(), Some(workspace_id), true)
            }
            ReplaceAgent {
                workspace_id,
                old_pane_id,
                command,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                let pane = self
                    .replace_agent_pane(workspace_id, old_pane_id, command, cols, rows)
                    .await?;
                (Reply::PaneSpawned(pane).into(), Some(workspace_id), true)
            }
            ClosePane { pane_id } => {
                let workspace_id = self.get_pane(pane_id).await?.workspace_id();
                self.close_pane(pane_id).await?;
                (Reply::Ok.into(), Some(workspace_id), true)
            }
            TerminalInput {
                pane_id,
                text,
                submit,
            } => {
                let pane = self.get_pane(pane_id).await?;
                let changed = !text.is_empty() || submit;
                send_terminal_input(&pane, text, submit).await?;
                (Reply::Ok.into(), Some(pane.workspace_id()), changed)
            }
            TerminalBytes { pane_id, data } => {
                validate_input_bytes(data.len())?;
                let pane = self.get_pane(pane_id).await?;
                let changed = !data.is_empty();
                pane.send_input(data).await?;
                (Reply::Ok.into(), Some(pane.workspace_id()), changed)
            }
            TerminalPaste { pane_id, text } => {
                validate_input_bytes(text.len())?;
                let pane = self.get_pane(pane_id).await?;
                let changed = !text.is_empty();
                if changed {
                    pane.paste(text.into_bytes()).await?;
                }
                (Reply::Ok.into(), Some(pane.workspace_id()), changed)
            }
            TerminalResize {
                pane_id,
                cols,
                rows,
            } => {
                validate_dimensions(cols, rows)?;
                let pane = self.get_pane(pane_id).await?;
                let changed = pane.resize_for(session, cols, rows).await?;
                (Reply::Ok.into(), Some(pane.workspace_id()), changed)
            }
            TakeResizeOwnership { pane_id } => {
                let session = session.ok_or_else(|| {
                    ProtoError::InvalidRequest(
                        "A terminal session ID is required to take resize ownership.".into(),
                    )
                })?;
                let pane = self.get_pane(pane_id).await?;
                let changed = pane.take_resize_ownership(session).await?;
                (
                    ActionValue::ResizeOwner {
                        owner: Some(session),
                    },
                    Some(pane.workspace_id()),
                    changed,
                )
            }
            TerminalSnapshot { pane_id } => {
                let pane = self.get_pane(pane_id).await?;
                (
                    Reply::Snapshot(pane.snapshot().await?).into(),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            TerminalUpdates { pane_id, after } => {
                let pane = self.get_pane(pane_id).await?;
                (
                    ActionValue::Terminal(pane.updates(after).await?),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            TerminalScrollback {
                pane_id,
                offset_from_bottom,
                count,
            } => {
                let pane = self.get_pane(pane_id).await?;
                let (total_scrollback, rows) = pane
                    .scrollback(offset_from_bottom, count.min(MAX_SCROLLBACK_ROWS))
                    .await?;
                (
                    Reply::ScrollbackRows {
                        pane_id,
                        total_scrollback,
                        rows,
                    }
                    .into(),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            TerminalScrollbackAt {
                pane_id,
                abs_row,
                history_generation,
                count,
            } => {
                let pane = self.get_pane(pane_id).await?;
                let page = pane
                    .scrollback_at(abs_row, history_generation, count.min(MAX_SCROLLBACK_ROWS))
                    .await?;
                (
                    Reply::ScrollbackAt {
                        pane_id,
                        history_generation: page.history_generation,
                        total_scrollback: page.total_scrollback,
                        offset_from_bottom: page.offset_from_bottom,
                        rows: page.rows,
                    }
                    .into(),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            SearchPane {
                pane_id,
                query,
                case_sensitive,
            } => {
                let pane = self.get_pane(pane_id).await?;
                let (total_scrollback, matches) = pane.search(query, case_sensitive).await?;
                (
                    Reply::SearchMatches {
                        pane_id,
                        total_scrollback,
                        matches,
                    }
                    .into(),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            FailureTrace { pane_id } => {
                let pane = self.get_pane(pane_id).await?;
                let trace = self.get_failure_trace(pane_id).await?;
                (
                    Reply::FailureTrace(trace).into(),
                    Some(pane.workspace_id()),
                    false,
                )
            }
            ForwardFailure {
                runner_pane_id,
                agent_pane_id,
            } => {
                let (workspace_id, exit_code) =
                    self.forward_failure(runner_pane_id, agent_pane_id).await?;
                (
                    ActionValue::Forwarded { exit_code },
                    Some(workspace_id),
                    true,
                )
            }
            PreviewImage { workspace_id, path } => {
                let preview = self.preview_image(workspace_id, path).await?;
                (
                    Reply::ImagePreview(preview).into(),
                    Some(workspace_id),
                    false,
                )
            }
            RunWorkspaceAction {
                workspace_id,
                action_id,
            } => {
                self.run_workspace_action(workspace_id, &action_id).await?;
                (Reply::Ok.into(), Some(workspace_id), true)
            }
            _ => {
                return Err(ProtoError::InvalidRequest(
                    "This action is not a workspace or terminal operation.".into(),
                ));
            }
        };
        Ok(result)
    }

    pub(crate) async fn workspace_state(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let (workspace, handles) = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            workspace.snapshot_handles(&panes, &reserved)
        };
        let mut workspace = Self::with_pane_summaries(workspace, handles).await;
        self.attach_project_setup(&mut workspace).await;
        Ok(workspace)
    }

    pub(crate) async fn inspect_project_setup(
        root_dir: PathBuf,
        executables: Vec<String>,
    ) -> Result<SetupInspection, ProtoError> {
        tokio::task::spawn_blocking(move || crate::setup::inspect(&root_dir, executables))
            .await
            .map_err(|error| {
                ProtoError::Internal(format!("setup inspection task failed: {error}"))
            })?
    }

    async fn forward_failure(
        &self,
        runner_pane_id: PaneId,
        agent_pane_id: PaneId,
    ) -> Result<(WorkspaceId, i32), ProtoError> {
        let workspace_id = self.get_pane(runner_pane_id).await?.workspace_id();
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let runner = self.get_pane(runner_pane_id).await?;
        let agent = self.get_pane(agent_pane_id).await?;
        if runner.role() != PaneRole::Runner
            || agent.role() != PaneRole::Agent
            || agent.workspace_id() != workspace_id
        {
            return Err(ProtoError::InvalidRequest(
                "Choose a Runner and an Agent in the same workspace.".into(),
            ));
        }
        if matches!(agent.summary().await?.status, PaneStatus::Exited { .. }) {
            return Err(ProtoError::InvalidRequest(
                "The selected Agent has exited.".into(),
            ));
        }
        let trace = self
            .get_failure_trace(runner_pane_id)
            .await?
            .ok_or_else(|| {
                ProtoError::InvalidRequest(
                    "No failure trace captured in the Runner pane yet.".into(),
                )
            })?;
        agent.paste(trace.prompt_text().into_bytes()).await?;
        Ok((workspace_id, trace.exit_code))
    }

    /// Sends a manifest action to the first live pane with its target role.
    pub async fn run_workspace_action(
        &self,
        workspace_id: WorkspaceId,
        action_id: &str,
    ) -> Result<(), ProtoError> {
        let (action, candidates) = {
            let ws_map = self.workspaces.read().await;
            let pane_map = self.panes.read().await;
            let ws = ws_map
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let action = ws
                .manifest
                .as_ref()
                .and_then(|m| m.actions.iter().find(|a| a.id == action_id))
                .cloned()
                .ok_or_else(|| {
                    ProtoError::InvalidRequest(format!("unknown action '{action_id}'"))
                })?;
            let candidates = ws
                .pane_ids
                .iter()
                .filter_map(|pid| pane_map.get(pid))
                .filter(|handle| handle.role() == action.target)
                .cloned()
                .collect::<Vec<_>>();
            (action, candidates)
        };
        if candidates.is_empty() {
            return Err(ProtoError::InvalidRequest(format!(
                "no {} pane in workspace",
                action.target
            )));
        }
        let pane_handle = Self::first_live_action_pane(candidates)
            .await
            .ok_or_else(|| {
                ProtoError::InvalidRequest(format!("no live {} pane in workspace", action.target))
            })?;

        let mut data = action.command.into_bytes();
        if action.target == PaneRole::Agent {
            return pane_handle.paste_and_submit(data).await;
        }
        #[cfg(windows)]
        data.extend_from_slice(b"\r\n");
        #[cfg(not(windows))]
        data.push(b'\n');
        pane_handle.send_input(data).await
    }

    async fn first_live_action_pane(candidates: Vec<PaneHandle>) -> Option<PaneHandle> {
        for handle in candidates {
            if let Ok(summary) = handle.summary().await
                && !matches!(summary.status, PaneStatus::Exited { .. })
            {
                return Some(handle);
            }
        }
        None
    }
}

fn provisioned(
    workspace_id: WorkspaceId,
    outcomes: Vec<PaneProvisionOutcome>,
    changed: bool,
) -> (ActionValue, Option<WorkspaceId>, bool) {
    (
        ActionValue::Provisioned(ProvisionedWorkspace {
            workspace_id,
            outcomes,
        }),
        Some(workspace_id),
        changed,
    )
}

fn validate_input_bytes(bytes: usize) -> Result<(), ProtoError> {
    if bytes > MAX_TERMINAL_INPUT_BYTES {
        return Err(ProtoError::InvalidRequest(
            "Terminal input exceeds 256 KiB.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};

    fn registry(root: &std::path::Path) -> Registry {
        let (events, _) = tokio::sync::broadcast::channel(16);
        Registry::new(
            Supervisor::with_mode(if cfg!(windows) {
                IsolationMode::WindowsProcessTree
            } else {
                IsolationMode::PgidFallback
            }),
            ShellIntegration::prepare(root).unwrap(),
            events,
        )
    }

    #[tokio::test]
    async fn resize_ownership_follows_the_current_session_and_ends_on_pane_close() {
        let directory = tempfile::TempDir::new().unwrap();
        let registry = registry(directory.path());
        let workspace = registry
            .create_workspace("Shared".into(), directory.path().into(), Default::default())
            .await
            .unwrap();
        let pane_id = registry
            .replace_agent_pane(workspace.id, None, None, 80, 24)
            .await
            .unwrap()
            .id;
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let claim = || ActionRequest::TakeResizeOwnership { pane_id };
        let resize = || ActionRequest::TerminalResize {
            pane_id,
            cols: 100,
            rows: 30,
        };
        assert!(
            registry
                .execute_workspace_action(resize(), Some(first))
                .await
                .is_err()
        );
        assert_eq!(
            registry
                .execute_workspace_action(claim(), Some(first))
                .await
                .unwrap(),
            (
                ActionValue::ResizeOwner { owner: Some(first) },
                Some(workspace.id),
                true
            )
        );
        assert!(
            !registry
                .execute_workspace_action(claim(), Some(first))
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .execute_workspace_action(resize(), Some(second))
                .await
                .is_err()
        );
        assert!(
            registry
                .execute_workspace_action(resize(), None)
                .await
                .is_err()
        );

        let update = ActionRequest::TerminalUpdates {
            pane_id,
            after: None,
        };
        let (ActionValue::Terminal(view), _, false) = registry
            .execute_workspace_action(update.clone(), Some(second))
            .await
            .unwrap()
        else {
            panic!("expected terminal view");
        };
        assert_eq!(view.resize_owner, Some(first));
        let snapshot = view.snapshot.unwrap();
        assert_eq!((snapshot.cols, snapshot.rows), (80, 24));
        assert!(
            registry
                .execute_workspace_action(resize(), Some(first))
                .await
                .unwrap()
                .2
        );
        assert!(
            !registry
                .execute_workspace_action(resize(), Some(first))
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .execute_workspace_action(claim(), Some(second))
                .await
                .unwrap()
                .2
        );
        assert!(
            registry
                .execute_workspace_action(resize(), Some(first))
                .await
                .is_err()
        );
        let (ActionValue::Terminal(view), _, false) = registry
            .execute_workspace_action(update, Some(first))
            .await
            .unwrap()
        else {
            panic!("expected terminal view after handoff");
        };
        assert_eq!(view.resize_owner, Some(second));
        let snapshot = view.snapshot.unwrap();
        assert_eq!((snapshot.cols, snapshot.rows), (100, 30));

        let next = registry
            .replace_agent_pane(workspace.id, Some(pane_id), None, 80, 24)
            .await
            .unwrap();
        assert!(
            registry
                .execute_workspace_action(claim(), Some(first))
                .await
                .is_err()
        );
        let (ActionValue::Terminal(view), _, false) = registry
            .execute_workspace_action(
                ActionRequest::TerminalUpdates {
                    pane_id: next.id,
                    after: None,
                },
                Some(first),
            )
            .await
            .unwrap()
        else {
            panic!("expected a fresh terminal view");
        };
        assert_eq!(view.resize_owner, None);
        registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn direct_runner_failure_is_available_for_forwarding_to_its_workspace_agent() {
        let directory = tempfile::TempDir::new().unwrap();
        let registry = registry(directory.path());
        let workspace = registry
            .create_workspace("Shared".into(), directory.path().into(), Default::default())
            .await
            .unwrap();
        let agent = registry
            .replace_agent_pane(workspace.id, None, Some(vec!["/bin/sh".into()]), 80, 24)
            .await
            .unwrap();
        let runner = registry
            .spawn_pane(
                workspace.id,
                PaneRole::Runner,
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "echo REVIEW_RUNNER_FAILURE; exit 7".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap();
        let handle = registry.get_pane(runner.id).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !matches!(
                handle.summary().await.unwrap().status,
                PaneStatus::Exited { .. }
            ) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let trace = registry
            .get_failure_trace(runner.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(trace.exit_code, 7);
        assert!(trace.output.contains("REVIEW_RUNNER_FAILURE"));
        assert!(trace.command.unwrap().contains("exit 7"));
        assert_eq!(
            registry
                .execute_workspace_action(
                    ActionRequest::ForwardFailure {
                        runner_pane_id: runner.id,
                        agent_pane_id: agent.id
                    },
                    None,
                )
                .await
                .unwrap(),
            (
                ActionValue::Forwarded { exit_code: 7 },
                Some(workspace.id),
                true
            )
        );
        let view = registry.get_pane(agent.id).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let (_, matches) = view
                    .search("REVIEW_RUNNER_FAILURE".into(), true)
                    .await
                    .unwrap();
                if !matches.is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let other_dir = directory.path().join("other");
        std::fs::create_dir(&other_dir).unwrap();
        let other = registry
            .create_workspace("Other".into(), other_dir, Default::default())
            .await
            .unwrap();
        let other_agent = registry
            .replace_agent_pane(other.id, None, None, 80, 24)
            .await
            .unwrap();
        assert!(matches!(
            registry
                .execute_workspace_action(
                    ActionRequest::ForwardFailure {
                        runner_pane_id: runner.id,
                        agent_pane_id: other_agent.id
                    },
                    None,
                )
                .await,
            Err(ProtoError::InvalidRequest(_))
        ));
        registry.close_all().await;
    }
}
