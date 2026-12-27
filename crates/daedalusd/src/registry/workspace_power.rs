//! Stopping and starting a workspace: its terminals and its Compose containers.

use super::Registry;
use super::actions::validate_dimensions;
use super::panes::DefaultPanes;
use crate::isolation;
use daedalus_proto::actions::{PaneProvisionOptions, PaneProvisionOutcome, ProvisionState};
use daedalus_proto::{Assignment, PaneStatus, ProtoError, WorkspaceId};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type ComposeCommand = fn(&Path, &str, &HashMap<String, String>) -> Result<(), String>;

/// The directory, project name and environment a Compose stop or start runs with.
type ComposeTarget = (PathBuf, String, HashMap<String, String>);

impl Registry {
    /// Stops every terminal and the Compose containers of a workspace, keeping it listed.
    pub async fn stop_workspace(&self, workspace_id: WorkspaceId) -> Result<(), ProtoError> {
        self.stop_workspace_with(workspace_id, isolation::run_compose_stop_with_env)
            .await
    }

    /// Starts a stopped workspace's Compose containers, then its terminals.
    pub async fn start_workspace(
        &self,
        workspace_id: WorkspaceId,
        options: PaneProvisionOptions,
    ) -> Result<Vec<PaneProvisionOutcome>, ProtoError> {
        self.start_workspace_with(workspace_id, options, isolation::run_compose_start_with_env)
            .await
    }

    pub(super) async fn stop_workspace_with(
        &self,
        workspace_id: WorkspaceId,
        compose_stop: ComposeCommand,
    ) -> Result<(), ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let compose = self.compose_target(workspace_id).await?;
        let handles: Vec<_> = {
            let mut workspaces = self.workspaces.write().await;
            let ws = workspaces
                .get_mut(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let mut panes = self.panes.write().await;
            let handles: Vec<_> = ws
                .pane_ids
                .drain(..)
                .filter_map(|id| panes.remove(&id))
                .collect();
            // Default roles reopen so Start provisions them again. A reviewed setup
            // instead remembers which saved assignments it had open.
            ws.default_panes.record_drained(&handles);
            if matches!(ws.default_panes, DefaultPanes::Manual) && !handles.is_empty() {
                let mut open = Vec::new();
                for assignment in handles.iter().filter_map(|pane| pane.assignment()) {
                    if !open.contains(&assignment.id) {
                        open.push(assignment.id.clone());
                    }
                }
                ws.relaunch_assignments = open;
            }
            for handle in &handles {
                ws.recovery.capture_exit(handle);
            }
            ws.recovery.panes.clear();
            ws.recovery.normalize_tasks();
            ws.stopped = true;
            handles
        };
        self.jobs.stop_workspace(workspace_id).await;
        self.notify_membership();
        self.persist_state().await;
        for handle in handles {
            self.stop_workspace_pane(&handle).await;
        }
        if let Some(target) = compose {
            run_compose(compose_stop, target).await.map_err(|error| {
                ProtoError::IoError(format!(
                    "panes stopped; workspace kept stopped after Compose stop failed: {error}"
                ))
            })?;
        }
        Ok(())
    }

    pub(super) async fn start_workspace_with(
        &self,
        workspace_id: WorkspaceId,
        options: PaneProvisionOptions,
        compose_start: ComposeCommand,
    ) -> Result<Vec<PaneProvisionOutcome>, ProtoError> {
        validate_dimensions(options.cols, options.rows)?;
        let (manual, relaunch) = {
            let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
            // `compose start` leaves running containers alone, so a workspace whose terminals
            // were closed or exited without Stop can start the same way.
            if let Some(target) = self.compose_target(workspace_id).await? {
                run_compose(compose_start, target).await.map_err(|error| {
                    ProtoError::IoError(format!(
                        "Compose start failed, so no terminals were started: {error}"
                    ))
                })?;
            }
            self.reopen_exited_default_roles(workspace_id).await?;
            let mut workspaces = self.workspaces.write().await;
            let ws = workspaces
                .get_mut(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            ws.stopped = false;
            // Recovery suppresses automatic provisioning. An explicit Start on
            // an empty default workspace can still provision its terminals.
            if ws.pane_ids.is_empty() && matches!(ws.default_panes, DefaultPanes::Complete) {
                ws.default_panes = DefaultPanes::Pending(Default::default());
            }
            let relaunch = std::mem::take(&mut ws.relaunch_assignments);
            let manual = matches!(ws.default_panes, DefaultPanes::Manual);
            drop(workspaces);
            self.notify_membership();
            self.persist_state().await;
            (manual, relaunch)
        };
        if manual {
            self.relaunch_saved_assignments(workspace_id, relaunch, options.cols, options.rows)
                .await
        } else {
            // The same path a restored workspace uses: saved assignments per default role.
            self.provision_panes(workspace_id, options).await
        }
    }

    /// Reopens default roles whose terminals all exited, so provisioning starts them again.
    /// The caller holds the workspace lifecycle lock.
    async fn reopen_exited_default_roles(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<(), ProtoError> {
        let handles: Vec<_> = {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            ws.pane_ids
                .iter()
                .filter_map(|id| panes.get(id).cloned())
                .collect()
        };
        let mut running = Vec::new();
        let mut exited = Vec::new();
        for handle in handles {
            match handle.summary().await {
                Ok(pane) if !matches!(pane.status, PaneStatus::Exited { .. }) => {
                    running.push(handle.role());
                }
                _ => exited.push(handle),
            }
        }
        exited.retain(|handle| !running.contains(&handle.role()));
        if let Some(ws) = self.workspaces.write().await.get_mut(&workspace_id) {
            ws.default_panes.record_drained(&exited);
        }
        Ok(())
    }

    /// The managed Compose project this workspace may stop and start. Projects managed
    /// outside Daedalus, reserved, or already removed are left alone.
    async fn compose_target(
        &self,
        workspace_id: WorkspaceId,
    ) -> Result<Option<ComposeTarget>, ProtoError> {
        let workspaces = self.workspaces.read().await;
        let ws = workspaces
            .get(&workspace_id)
            .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
        let reserved = self.retired_compose_projects.read().await;
        Ok(ws
            .compose_teardown_project(&reserved)
            .ok()
            .flatten()
            .map(|project| (ws.root_dir.clone(), project, ws.injected_env.clone())))
    }

    /// Relaunches a reviewed setup's saved assignments: the ones open when it stopped, or
    /// every saved assignment when none of its terminals came from one.
    async fn relaunch_saved_assignments(
        &self,
        workspace_id: WorkspaceId,
        wanted: Vec<String>,
        cols: u16,
        rows: u16,
    ) -> Result<Vec<PaneProvisionOutcome>, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        // Before the first workbench save the document carries the folder's saved setup.
        let workbench = self.workbench(workspace_id).await?;
        let launch: Vec<Assignment> = workbench
            .document
            .assignments
            .into_iter()
            .filter(|entry| wanted.is_empty() || wanted.contains(&entry.id))
            .collect();
        let mut outcomes = Vec::with_capacity(launch.len());
        for assignment in launch {
            let role = assignment.role;
            let (pane_id, state) = match self
                .previously_launched_assignment(workspace_id, &assignment)
                .await?
            {
                Some(pane) => (Some(pane.id), ProvisionState::Existing),
                None => match self
                    .install_assignment(workspace_id, assignment, cols, rows)
                    .await
                {
                    Ok(pane) => (Some(pane.id), ProvisionState::Started),
                    Err(error) => {
                        tracing::warn!(workspace = %workspace_id, %error, "Could not relaunch a saved assignment");
                        (None, ProvisionState::Failed)
                    }
                },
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

async fn run_compose(command: ComposeCommand, target: ComposeTarget) -> Result<(), String> {
    let (directory, project, environment) = target;
    tokio::task::spawn_blocking(move || command(&directory, &project, &environment))
        .await
        .map_err(|error| format!("Compose task failed: {error}"))?
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::Registry;
    use crate::persistence::StateStore;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions, ProvisionState};
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::{Assignment, PaneRole, ProjectSetupBaseline, ResponsePayload};
    use std::collections::HashMap;
    use std::path::Path;
    use tempfile::TempDir;

    fn registry(dir: &Path) -> Registry {
        Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir).unwrap(),
            tokio::sync::broadcast::channel(64).0,
            Some(StateStore::new(dir.join("state.json"))),
        )
    }

    fn options() -> PaneProvisionOptions {
        PaneProvisionOptions {
            agent: DefaultAgent::Shell,
            cols: 80,
            rows: 24,
            launch_project_commands: true,
        }
    }

    /// A checkout with a Compose file, so the workspace owns a Compose project.
    fn compose_checkout(dir: &Path) -> std::path::PathBuf {
        let checkout = dir.join("hotel");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::write(checkout.join("compose.yml"), "services: {}\n").unwrap();
        checkout
    }

    /// Records each Compose call next to the checkout instead of running Docker.
    fn record(checkout: &Path, line: String) {
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(checkout.parent().unwrap().join("compose-calls"))
            .unwrap();
        writeln!(log, "{line}").unwrap();
    }

    fn fake_stop(
        checkout: &Path,
        project: &str,
        _: &HashMap<String, String>,
    ) -> Result<(), String> {
        record(checkout, format!("stop {project}"));
        Ok(())
    }

    fn fake_start(
        checkout: &Path,
        project: &str,
        _: &HashMap<String, String>,
    ) -> Result<(), String> {
        record(checkout, format!("start {project}"));
        Ok(())
    }

    fn failing_compose(
        checkout: &Path,
        project: &str,
        _: &HashMap<String, String>,
    ) -> Result<(), String> {
        record(checkout, format!("fail {project}"));
        Err("engine offline".into())
    }

    fn compose_calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("compose-calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[tokio::test]
    async fn stopping_keeps_the_workspace_and_its_containers_until_start_restores_them() {
        let dir = TempDir::new().unwrap();
        let checkout = compose_checkout(dir.path());
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace("hotel".into(), checkout, HashMap::new())
            .await
            .unwrap();
        let project = workspace.compose_project_name.clone().unwrap();
        registry
            .provision_panes(workspace.id, options())
            .await
            .unwrap();
        assert_eq!(registry.list_workspaces().await[0].panes.len(), 3);

        registry
            .stop_workspace_with(workspace.id, fake_stop)
            .await
            .unwrap();
        let stopped = registry.list_workspaces().await.pop().unwrap();
        assert!(stopped.stopped);
        assert!(stopped.panes.is_empty());
        assert_eq!(stopped.default_panes_pending, Some(false));
        assert!(!stopped.needs_default_panes());
        assert_eq!(compose_calls(dir.path()), [format!("stop {project}")]);

        // A client that still provisions dormant workspaces cannot restart it implicitly.
        let ensured = registry
            .ensure_default_pane(workspace.id, PaneRole::Agent, None, 80, 24)
            .await
            .unwrap();
        assert!(matches!(
            ensured,
            ResponsePayload::DefaultPaneExisting(None)
        ));

        let outcomes = registry
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 3);
        assert!(
            outcomes
                .iter()
                .all(|outcome| outcome.state == ProvisionState::Started),
            "{outcomes:?}"
        );
        let started = registry.list_workspaces().await.pop().unwrap();
        assert!(!started.stopped);
        assert_eq!(started.panes.len(), 3);
        assert_eq!(
            compose_calls(dir.path()),
            [format!("stop {project}"), format!("start {project}")]
        );
        registry.close_all().await;
    }

    #[tokio::test]
    async fn a_failed_compose_stop_still_stops_the_terminals_and_reports_the_error() {
        let dir = TempDir::new().unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace("hotel".into(), compose_checkout(dir.path()), HashMap::new())
            .await
            .unwrap();
        registry
            .provision_panes(workspace.id, options())
            .await
            .unwrap();

        let error = registry
            .stop_workspace_with(workspace.id, failing_compose)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("panes stopped") && error.contains("engine offline"),
            "{error}"
        );
        let stopped = registry.list_workspaces().await.pop().unwrap();
        assert!(stopped.stopped && stopped.panes.is_empty());

        // A failed start leaves the workspace stopped and starts no terminal.
        let error = registry
            .start_workspace_with(workspace.id, options(), failing_compose)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("engine offline"), "{error}");
        let still = registry.list_workspaces().await.pop().unwrap();
        assert!(still.stopped && still.panes.is_empty());
        registry.close_all().await;
    }

    #[tokio::test]
    async fn a_workspace_without_compose_stops_and_starts_without_docker() {
        let dir = TempDir::new().unwrap();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace("plain".into(), plain, HashMap::new())
            .await
            .unwrap();
        registry
            .provision_panes(workspace.id, options())
            .await
            .unwrap();
        registry
            .stop_workspace_with(workspace.id, failing_compose)
            .await
            .unwrap();
        registry
            .start_workspace_with(workspace.id, options(), failing_compose)
            .await
            .unwrap();
        assert!(compose_calls(dir.path()).is_empty());
        assert_eq!(registry.list_workspaces().await[0].panes.len(), 3);
        registry.close_all().await;
    }

    #[tokio::test]
    async fn a_stopped_workspace_stays_stopped_after_a_daemon_restart() {
        let dir = TempDir::new().unwrap();
        let checkout = compose_checkout(dir.path());
        let first = registry(dir.path());
        let workspace = first
            .create_workspace("hotel".into(), checkout, HashMap::new())
            .await
            .unwrap();
        first
            .provision_panes(workspace.id, options())
            .await
            .unwrap();
        first
            .stop_workspace_with(workspace.id, fake_stop)
            .await
            .unwrap();
        first.close_all().await;
        drop(first);

        let restarted = registry(dir.path());
        assert_eq!(restarted.restore_persisted_workspaces().await.unwrap(), 1);
        let restored = restarted.list_workspaces().await.pop().unwrap();
        assert!(restored.stopped);
        assert_eq!(restored.default_panes_pending, Some(false));
        let outcomes = restarted
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 3);
        assert!(!restarted.list_workspaces().await[0].stopped);
        restarted.close_all().await;
    }

    fn saved_setup() -> Vec<Assignment> {
        let assignment = |id: &str, name: &str, role, seconds: &str| Assignment {
            id: id.into(),
            name: name.into(),
            role,
            argv: vec!["sleep".into(), seconds.into()],
        };
        vec![
            assignment("coding-agent", "Coding agent", PaneRole::Agent, "61"),
            assignment("dev-server", "Development server", PaneRole::Service, "62"),
            assignment("tests", "Tests", PaneRole::Runner, "63"),
        ]
    }

    /// Names and commands of the saved assignments behind the workspace's live panes.
    async fn launched_assignments(
        registry: &Registry,
        workspace: daedalus_proto::WorkspaceId,
    ) -> Vec<(String, Vec<String>)> {
        let ids = registry.workspaces.read().await[&workspace]
            .pane_ids
            .clone();
        let panes = registry.panes.read().await;
        let mut launched: Vec<_> = ids
            .iter()
            .map(|id| {
                let assignment = panes[id].assignment().cloned().expect("a generic terminal");
                (assignment.name, assignment.argv)
            })
            .collect();
        launched.sort();
        launched
    }

    #[tokio::test]
    async fn a_reviewed_setup_workspace_restarts_its_saved_assignments() {
        let dir = TempDir::new().unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace_with_mode(
                "application hotel".into(),
                compose_checkout(dir.path()),
                HashMap::new(),
                true,
            )
            .await
            .unwrap();
        let assignments = saved_setup();
        registry
            .execute_workspace_action(
                ActionRequest::SaveAndLaunch {
                    workspace_id: workspace.id,
                    expected: ProjectSetupBaseline::default(),
                    launch: assignments.iter().map(|entry| entry.id.clone()).collect(),
                    assignments: assignments.clone(),
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap();
        let expected: Vec<_> = {
            let mut expected: Vec<_> = assignments
                .iter()
                .map(|entry| (entry.name.clone(), entry.argv.clone()))
                .collect();
            expected.sort();
            expected
        };
        assert_eq!(
            launched_assignments(&registry, workspace.id).await,
            expected
        );

        registry
            .stop_workspace_with(workspace.id, fake_stop)
            .await
            .unwrap();
        assert!(registry.list_workspaces().await[0].panes.is_empty());
        let outcomes = registry
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 3, "{outcomes:?}");
        assert_eq!(
            launched_assignments(&registry, workspace.id).await,
            expected
        );

        // The workspace keeps its reviewed arrangement instead of waiting for generic defaults.
        let info = registry.list_workspaces().await.pop().unwrap();
        assert!(!info.stopped);
        assert_eq!(info.default_panes_pending, Some(false));
        registry.close_all().await;
    }

    #[tokio::test]
    async fn a_reviewed_setup_left_with_generic_terminals_starts_its_saved_assignments() {
        let dir = TempDir::new().unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace_with_mode(
                "application hotel".into(),
                compose_checkout(dir.path()),
                HashMap::new(),
                true,
            )
            .await
            .unwrap();
        let assignments = saved_setup();
        registry
            .execute_workspace_action(
                ActionRequest::SaveAndLaunch {
                    workspace_id: workspace.id,
                    expected: ProjectSetupBaseline::default(),
                    assignments: assignments.clone(),
                    launch: Vec::new(),
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap();
        registry
            .spawn_pane(
                workspace.id,
                PaneRole::Agent,
                None,
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();

        registry
            .stop_workspace_with(workspace.id, fake_stop)
            .await
            .unwrap();
        registry
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        let mut expected: Vec<_> = assignments
            .into_iter()
            .map(|entry| (entry.name, entry.argv))
            .collect();
        expected.sort();
        assert_eq!(
            launched_assignments(&registry, workspace.id).await,
            expected
        );
        registry.close_all().await;
    }

    #[tokio::test]
    async fn typed_stop_and_start_actions_reply_ok_and_provisioned() {
        use daedalus_proto::actions_v2::ActionValue;
        let dir = TempDir::new().unwrap();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace("plain".into(), plain, HashMap::new())
            .await
            .unwrap();
        registry
            .provision_panes(workspace.id, options())
            .await
            .unwrap();

        let (value, scope, changed) = registry
            .execute_workspace_action(
                ActionRequest::StopWorkspace {
                    workspace_id: workspace.id,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(value, ResponsePayload::Ok.into());
        assert_eq!((scope, changed), (Some(workspace.id), true));
        assert!(registry.list_workspaces().await[0].stopped);

        let (value, _, changed) = registry
            .execute_workspace_action(
                ActionRequest::StartWorkspace {
                    workspace_id: workspace.id,
                    options: options(),
                },
                None,
            )
            .await
            .unwrap();
        let ActionValue::Provisioned(provisioned) = value else {
            panic!("expected a provisioned reply, got {value:?}");
        };
        assert!(changed);
        assert_eq!(provisioned.workspace_id, workspace.id);
        assert_eq!(provisioned.outcomes.len(), 3);
        assert!(!registry.list_workspaces().await[0].stopped);
        registry.close_all().await;
    }

    #[tokio::test]
    async fn start_relaunches_a_reviewed_setup_whose_terminals_were_all_closed() {
        let dir = TempDir::new().unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace_with_mode(
                "application hotel".into(),
                compose_checkout(dir.path()),
                HashMap::new(),
                true,
            )
            .await
            .unwrap();
        let assignments = saved_setup();
        registry
            .execute_workspace_action(
                ActionRequest::SaveAndLaunch {
                    workspace_id: workspace.id,
                    expected: ProjectSetupBaseline::default(),
                    launch: assignments.iter().map(|entry| entry.id.clone()).collect(),
                    assignments: assignments.clone(),
                    cols: 80,
                    rows: 24,
                },
                None,
            )
            .await
            .unwrap();
        for pane in registry.list_workspaces().await[0].panes.clone() {
            registry.close_pane(pane.id).await.unwrap();
        }
        assert!(registry.list_workspaces().await[0].panes.is_empty());

        let outcomes = registry
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 3, "{outcomes:?}");
        let mut expected: Vec<_> = assignments
            .into_iter()
            .map(|entry| (entry.name, entry.argv))
            .collect();
        expected.sort();
        assert_eq!(
            launched_assignments(&registry, workspace.id).await,
            expected
        );
        registry.close_all().await;
    }

    #[tokio::test]
    async fn recovery_holds_default_panes_until_explicit_start() {
        let dir = TempDir::new().unwrap();
        let first = registry(dir.path());
        let workspace = first
            .create_workspace("plain".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        first
            .provision_panes(workspace.id, options())
            .await
            .unwrap();
        first.close_all().await;
        let second = registry(dir.path());
        second.restore_persisted_workspaces().await.unwrap();
        let ws = second.list_workspaces().await.remove(0);
        assert!(ws.panes.is_empty() && !ws.needs_default_panes());
        assert_eq!(second.recovery_list(ws.id).await.unwrap().entries.len(), 3);
        second.start_workspace(ws.id, options()).await.unwrap();
        assert_eq!(second.list_workspaces().await[0].panes.len(), 3);
        second.stop_workspace(ws.id).await.unwrap();
        assert!(
            second
                .recovery_list(ws.id)
                .await
                .unwrap()
                .entries
                .is_empty()
        );
        second.close_all().await;
    }

    #[tokio::test]
    async fn start_restarts_default_terminals_that_exited() {
        use daedalus_proto::PaneStatus;
        let dir = TempDir::new().unwrap();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let registry = registry(dir.path());
        let workspace = registry
            .create_workspace("plain".into(), plain, HashMap::new())
            .await
            .unwrap();
        registry
            .provision_panes(workspace.id, options())
            .await
            .unwrap();
        let exited = registry.list_workspaces().await[0].panes.clone();
        for pane in &exited {
            registry
                .get_pane(pane.id)
                .await
                .unwrap()
                .send_input(b"exit\r".to_vec())
                .await
                .unwrap();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !registry.list_workspaces().await[0]
            .panes
            .iter()
            .all(|pane| matches!(pane.status, PaneStatus::Exited { .. }))
        {
            assert!(std::time::Instant::now() < deadline, "shells did not exit");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let outcomes = registry
            .start_workspace_with(workspace.id, options(), fake_start)
            .await
            .unwrap();
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| outcome.state == ProvisionState::Started)
                .count(),
            3,
            "{outcomes:?}"
        );
        let running = registry.list_workspaces().await[0]
            .panes
            .iter()
            .filter(|pane| !matches!(pane.status, PaneStatus::Exited { .. }))
            .count();
        assert_eq!(running, 3);
        registry.close_all().await;
    }
}
