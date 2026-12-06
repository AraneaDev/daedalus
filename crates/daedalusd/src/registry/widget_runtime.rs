use super::Registry;
use crate::pane_actor::PaneHandle;
use crate::workbench::documents::validate_definition;
use crate::workbench::runtime::{SourceFields, WidgetInputs, evaluate_widget};
use crate::workbench::widget_refresh::{Trigger, WidgetCommands, WidgetSchedule};
use crate::workbench::{command, sources};
use daedalus_proto::workbench::{WidgetDefinition, WidgetResult, WidgetSnapshot, WidgetSource};
use daedalus_proto::{PaneRole, ProtoError, WorkspaceId, WorkspaceInfo};
use std::sync::Arc;
use tokio::sync::OnceCell;

pub(super) struct WidgetWorkspace {
    pub(super) info: WorkspaceInfo,
    handles: Vec<PaneHandle>,
    commands: Arc<WidgetCommands>,
    git_fields: OnceCell<SourceFields>,
}

impl Registry {
    pub(crate) async fn preview_widget(
        &self,
        id: WorkspaceId,
        name: String,
        definition: WidgetDefinition,
    ) -> Result<WidgetResult, ProtoError> {
        validate_definition(&definition, "widget preview")
            .map_err(|error| ProtoError::InvalidRequest(error.to_string()))?;
        let workspace = self.widget_workspace(id).await?;
        Ok(self
            .widget_result(&workspace, &definition, &name, None)
            .await
            .0)
    }

    pub(crate) async fn widget_results(
        &self,
        id: WorkspaceId,
        refresh: Option<String>,
    ) -> Result<Vec<WidgetSnapshot>, ProtoError> {
        self.widget_results_tracked(id, refresh)
            .await
            .map(|(results, _)| results)
    }

    pub(crate) async fn widget_results_tracked(
        &self,
        id: WorkspaceId,
        refresh: Option<String>,
    ) -> Result<(Vec<WidgetSnapshot>, bool), ProtoError> {
        let state = self.workbench(id).await?;
        let workspace = self.widget_workspace(id).await?;
        workspace.commands.reconcile(&state);
        if let Some(id) = &refresh
            && !state.document.widgets.iter().any(|widget| &widget.id == id)
        {
            return Err(ProtoError::InvalidRequest(format!(
                "No widget with ID '{id}'"
            )));
        }
        let mut results = Vec::new();
        let mut changed = false;
        for widget in &state.document.widgets {
            let Some(definition) = state.document.widget_definition(widget) else {
                continue;
            };
            let (result, refreshed) = self
                .widget_result(
                    &workspace,
                    definition,
                    &widget.name,
                    Some((
                        state.revision,
                        &widget.id,
                        if refresh.as_ref() == Some(&widget.id) {
                            Trigger::Manual
                        } else {
                            Trigger::View
                        },
                    )),
                )
                .await;
            changed |= refreshed;
            results.push(WidgetSnapshot {
                id: widget.id.clone(),
                result,
                workbench_revision: Some(state.revision),
            });
        }
        if refresh.is_some() {
            // Commands can take time; only serialize the final snapshot check
            // with updates to the workbench.
            let _lifecycle = self.lock_workspace_lifecycle(id).await?;
            if self.workbench(id).await?.revision != state.revision {
                return Err(ProtoError::InvalidRequest(
                    "The workbench changed during the widget refresh. Review it and refresh again."
                        .into(),
                ));
            }
        }
        Ok((results, changed))
    }

    pub(crate) async fn scheduled_widget_workspaces(&self) -> Vec<WorkspaceId> {
        self.workspaces.read().await.keys().copied().collect()
    }

    pub(crate) async fn load_widget_schedule(
        &self,
        id: WorkspaceId,
    ) -> Result<Option<WidgetSchedule>, ProtoError> {
        let (workspace, commands) = {
            let workspaces = self.workspaces.read().await;
            let Some(workspace) = workspaces.get(&id) else {
                return Ok(None);
            };
            let reserved = self.retired_compose_projects.read().await;
            (
                workspace.to_info(Vec::new(), &reserved),
                workspace.widget_commands.clone(),
            )
        };
        let setup = self.project_setups.read().await.workspace(id).cloned();
        let registration = commands.clone();
        let state = match self
            .workbench_store
            .scheduled_workspace(id, setup, move || registration.is_open())
            .await
        {
            Err(ProtoError::WorkspaceNotFound(_)) => return Ok(None),
            result => result?,
        };
        Ok(state
            .filter(|state| state.revision > 0)
            .map(|state| WidgetSchedule::new(workspace, commands, state)))
    }

    pub(super) async fn widget_workspace(
        &self,
        id: WorkspaceId,
    ) -> Result<WidgetWorkspace, ProtoError> {
        let ((info, handles), commands) = {
            let workspaces = self.workspaces.read().await;
            let panes = self.panes.read().await;
            let workspace = workspaces
                .get(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?;
            let reserved = self.retired_compose_projects.read().await;
            (
                workspace.snapshot_handles(&panes, &reserved),
                workspace.widget_commands.clone(),
            )
        };
        let info = Self::with_pane_summaries(info, handles.clone()).await;
        Ok(WidgetWorkspace {
            info,
            handles,
            commands,
            git_fields: OnceCell::new(),
        })
    }

    async fn widget_result(
        &self,
        workspace: &WidgetWorkspace,
        definition: &WidgetDefinition,
        name: &str,
        saved: Option<(u64, &str, Trigger)>,
    ) -> (WidgetResult, bool) {
        let mut inputs = WidgetInputs::new();
        let mut changed = false;
        for named in &definition.sources {
            let fields = match &named.source {
                WidgetSource::Git => workspace.git_fields().await.clone(),
                WidgetSource::Port { port, service } => {
                    sources::port_fields(&workspace.info, *port, service.as_deref())
                }
                WidgetSource::Container { name } => {
                    sources::container_fields(&workspace.info, name.as_deref())
                }
                WidgetSource::Published { key } => sources::published_fields(&workspace.info, key),
                WidgetSource::Command {
                    command: spec,
                    output,
                    ..
                } => match saved {
                    Some((revision, widget, trigger)) => {
                        let (fields, refreshed) = workspace
                            .commands
                            .fields_tracked(revision, &workspace.info, widget, named, trigger)
                            .await;
                        changed |= refreshed;
                        fields
                    }
                    None => command::run(&workspace.info, spec, output).await,
                },
                WidgetSource::Runner { assignment } => {
                    workspace
                        .pane_fields(PaneRole::Runner, assignment.as_deref())
                        .await
                }
                WidgetSource::Pane { role, config: _ } => workspace.pane_fields(*role, None).await,
            };
            inputs.insert(named.id.clone(), fields);
        }
        let mut result = evaluate_widget(definition, &inputs, name);
        if saved.is_none() {
            result.observed_keys = inputs
                .into_iter()
                .map(|(source, values)| {
                    let keys = values
                        .into_keys()
                        .filter(|key| key.len() <= 256 && !key.chars().any(char::is_control))
                        .take(128)
                        .collect();
                    (source, keys)
                })
                .collect();
        }
        (result, changed)
    }
}

impl WidgetWorkspace {
    async fn git_fields(&self) -> &SourceFields {
        self.git_fields
            .get_or_init(|| async {
                let root = self.info.root_dir.clone();
                let observation =
                    tokio::task::spawn_blocking(move || crate::worktree::git_observation(&root))
                        .await
                        .ok()
                        .flatten();
                sources::git_fields(observation)
            })
            .await
    }

    async fn pane_fields(&self, role: PaneRole, assignment: Option<&str>) -> SourceFields {
        let (pane, handle) = self
            .info
            .panes
            .iter()
            .rev()
            .filter(|pane| pane.role == role)
            .find_map(|pane| {
                let handle = self.handles.iter().find(|handle| handle.id() == pane.id)?;
                assignment
                    .is_none_or(|assignment| handle.assignment_id() == Some(assignment))
                    .then_some((Some(pane), Some(handle)))
            })
            .unwrap_or_default();
        let insight = if role == PaneRole::Runner
            && let Some(handle) = handle
        {
            handle
                .snapshot()
                .await
                .ok()
                .and_then(|snapshot| snapshot.insight)
        } else {
            None
        };
        sources::pane_fields(pane, insight, assignment)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::registry::WorktreeRemoval;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::workbench::{
        CommandOutput, NamedAction, NamedSource, RefreshPolicy, WidgetAction, WidgetActionResult,
        WidgetDisplay, WidgetField, WidgetInstance, WorkspaceCommand, WorkspaceDocument,
    };
    use daedalus_proto::{Assignment, PaneStatus, StatusLevel};
    use std::path::Path;

    fn test_registry(path: &Path) -> Registry {
        let (events, _) = tokio::sync::broadcast::channel(32);
        Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(path).unwrap(),
            events,
        )
    }

    #[tokio::test]
    async fn widget_git_snapshot_is_shared_within_preview_and_saved_results() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q", "--initial-branch=before"]);
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace("Git snapshot".into(), repo.clone(), Default::default())
            .await
            .unwrap();
        let git_source = |id: &str| NamedSource {
            id: id.into(),
            source: WidgetSource::Git,
        };
        let branch = |id: &str| WidgetField {
            source: id.into(),
            field: "branch".into(),
            label: None,
        };
        let change_branch = NamedSource {
            id: "change".into(),
            source: WidgetSource::Command {
                command: WorkspaceCommand {
                    argv: ["git", "symbolic-ref", "HEAD", "refs/heads/after"]
                        .map(str::to_owned)
                        .into(),
                    env: Vec::new(),
                    timeout_seconds: Some(3),
                },
                refresh: RefreshPolicy::default(),
                output: CommandOutput::ExitStatus,
            },
        };
        let preview = WidgetDefinition {
            sources: vec![
                git_source("first"),
                change_branch.clone(),
                git_source("last"),
            ],
            display: WidgetDisplay {
                summary: vec![branch("first"), branch("last")],
                ..WidgetDisplay::default()
            },
            ..WidgetDefinition::default()
        };
        for expected in ["before · before", "after · after"] {
            let result = registry
                .preview_widget(workspace.id, "Git preview".into(), preview.clone())
                .await
                .unwrap();
            assert_eq!(result.label, expected);
        }

        git(&["symbolic-ref", "HEAD", "refs/heads/before"]);
        let mut command_first = preview;
        command_first.sources.swap(0, 1);
        let result = registry
            .preview_widget(workspace.id, "Git preview".into(), command_first)
            .await
            .unwrap();
        assert_eq!(result.label, "after · after");

        git(&["symbolic-ref", "HEAD", "refs/heads/before"]);
        let mut document = registry.workbench(workspace.id).await.unwrap().document;
        for source in [git_source("first"), change_branch, git_source("last")] {
            let id = source.id.clone();
            let display = WidgetDisplay {
                summary: vec![branch(&id)],
                ..WidgetDisplay::default()
            };
            document.widgets.push(WidgetInstance {
                name: id.clone(),
                id,
                pinned: true,
                template: None,
                definition: Some(WidgetDefinition {
                    sources: vec![source],
                    display,
                    ..WidgetDefinition::default()
                }),
            });
        }
        registry
            .update_workbench(workspace.id, Some(0), document)
            .await
            .unwrap();
        for expected in ["before", "after"] {
            let results = registry
                .widget_results(workspace.id, Some("change".into()))
                .await
                .unwrap();
            assert_eq!(results[0].result.label, expected);
            assert_eq!(results[2].result.label, expected);
        }
    }

    #[tokio::test]
    async fn widget_schedule_reuses_a_missing_workbench_until_first_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = test_registry(dir.path());
        registry.workbench_store =
            crate::workbench::store::WorkbenchStore::new(Some(dir.path().join("workbench")));
        let workspace = registry
            .create_workspace("Unsaved".into(), dir.path().into(), Default::default())
            .await
            .unwrap();

        let before = registry.workbench_store.cold_workspace_reads();
        for _ in 0..3 {
            assert!(
                registry
                    .load_widget_schedule(workspace.id)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(registry.workbench_store.cold_workspace_reads() - before, 1);

        let result = registry
            .update_workbench(
                workspace.id,
                Some(0),
                WorkspaceDocument::new("First save".into()),
            )
            .await
            .unwrap();
        assert!(matches!(
            result,
            crate::workbench::store::Change::Applied(state) if state.revision == 1
        ));
        assert!(
            registry
                .load_widget_schedule(workspace.id)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_held_workspace_read_keeps_sibling_widget_timers_running() {
        use crate::workbench::scheduler;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let cold_root = dir.path().join("cold");
        let sibling_root = dir.path().join("sibling");
        std::fs::create_dir(&cold_root).unwrap();
        std::fs::create_dir(&sibling_root).unwrap();
        let registry = Arc::new(test_registry(dir.path()));
        let make_workspace = |name: &str, root: std::path::PathBuf| {
            registry.create_workspace(name.to_owned(), root, Default::default())
        };
        let cold = make_workspace("cold", cold_root).await.unwrap();
        let sibling = make_workspace("sibling", sibling_root.clone())
            .await
            .unwrap();
        let mut document = registry.workbench(sibling.id).await.unwrap().document;
        document.widgets.push(WidgetInstance {
            id: "fixture".into(),
            name: "Fixture".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                sources: vec![NamedSource {
                    id: "timer".into(),
                    source: WidgetSource::Command {
                        command: WorkspaceCommand {
                            argv: vec!["/bin/sh".into(), "-c".into(), "printf x >> runs".into()],
                            env: Vec::new(),
                            timeout_seconds: Some(2),
                        },
                        refresh: RefreshPolicy {
                            interval_seconds: Some(1),
                            on_runner_completion: false,
                        },
                        output: CommandOutput::ExitStatus,
                    },
                }],
                ..WidgetDefinition::default()
            }),
        });
        registry
            .update_workbench(sibling.id, Some(0), document)
            .await
            .unwrap();

        let held = registry.workbench_store.hold_workspace_gate(cold.id).await;
        let (request_shutdown, shutdown) = tokio::sync::watch::channel(false);
        let worker = scheduler::spawn(registry.clone(), shutdown);
        let started = held.wait_for_io().await;
        let runs = sibling_root.join("runs");
        let refreshed = tokio::time::timeout(Duration::from_secs(5), async {
            while !std::fs::metadata(&runs).is_ok_and(|metadata| metadata.len() >= 2) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        request_shutdown.send(true).unwrap();
        let stopped = tokio::time::timeout(Duration::from_secs(1), worker).await;
        drop(held);

        started.expect("cold workspace read should start");
        refreshed.expect("sibling widget timers should keep scheduling");
        stopped
            .expect("shutdown should stop the scheduling loop")
            .unwrap();
    }

    #[tokio::test]
    async fn runner_refresh_survives_terminal_event_rollover() {
        use crate::workbench::scheduler;
        use daedalus_proto::ServerEvent;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let registry = Arc::new(test_registry(dir.path()));
        let workspace = registry
            .create_workspace(
                "Runner refresh".into(),
                dir.path().into(),
                Default::default(),
            )
            .await
            .unwrap();
        let mut document = registry.workbench(workspace.id).await.unwrap().document;
        document.widgets.push(WidgetInstance {
            id: "fixture".into(),
            name: "Fixture".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                sources: vec![NamedSource {
                    id: "runner".into(),
                    source: WidgetSource::Command {
                        command: WorkspaceCommand {
                            argv: vec!["/bin/sh".into(), "-c".into(), "printf x >> runs".into()],
                            env: Vec::new(),
                            timeout_seconds: Some(2),
                        },
                        refresh: RefreshPolicy {
                            interval_seconds: None,
                            on_runner_completion: true,
                        },
                        output: CommandOutput::ExitStatus,
                    },
                }],
                ..WidgetDefinition::default()
            }),
        });
        registry
            .update_workbench(workspace.id, Some(0), document)
            .await
            .unwrap();

        let mut events = registry.subscribe_events();
        let runner = registry
            .spawn_pane(
                workspace.id,
                PaneRole::Runner,
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "while [ ! -f finish-runner ]; do sleep 0.01; done; exit 7".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap();
        let held = registry.workspaces.write().await;
        let (request_shutdown, shutdown) = tokio::sync::watch::channel(false);
        let worker = scheduler::spawn(registry.clone(), shutdown);
        // The first timer tick waits for the registry lock while the pane emits
        // its completion independently.
        tokio::time::sleep(Duration::from_millis(20)).await;
        std::fs::write(dir.path().join("finish-runner"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await.unwrap(), ServerEvent::PaneExited { pane_id, exit_code: Some(7) } if pane_id == runner.id) {
                    break;
                }
            }
        })
        .await
        .expect("runner should exit");
        for _ in 0..64 {
            assert!(
                registry
                    .event_tx
                    .send(ServerEvent::WorkspaceMembershipChanged)
            );
        }
        assert!(matches!(
            events.recv().await,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
        ));
        drop(held);

        let runs = dir.path().join("runs");
        let refreshed = tokio::time::timeout(Duration::from_secs(3), async {
            while !runs.is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        request_shutdown.send(true).unwrap();
        worker.await.unwrap();
        registry.close_all().await;
        refreshed.expect("runner completion should survive unrelated terminal events");
        assert_eq!(std::fs::read_to_string(runs).unwrap(), "x");
    }

    async fn schedule_runner(
        registry: &Registry,
        id: WorkspaceId,
        jobs: &mut tokio::task::JoinSet<()>,
    ) {
        registry
            .load_widget_schedule(id)
            .await
            .unwrap()
            .unwrap()
            .schedule(
                crate::workbench::widget_refresh::ScheduledRefresh::Runner,
                jobs,
            );
    }

    async fn hold_queued_refresh(
        path: &Path,
    ) -> (
        Registry,
        WorkspaceId,
        WorkspaceDocument,
        tokio::task::JoinSet<()>,
    ) {
        let registry = test_registry(path);
        let workspace = registry
            .create_workspace("Queued refresh".into(), path.into(), Default::default())
            .await
            .unwrap();
        let mut document = registry.workbench(workspace.id).await.unwrap().document;
        document.widgets.push(WidgetInstance {
            id: "queued".into(),
            name: "Queued".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                sources: vec![NamedSource {
                    id: "command".into(),
                    source: WidgetSource::Command {
                        command: WorkspaceCommand {
                            argv: vec![
                                "/bin/sh".into(),
                                "-c".into(),
                                "echo run >> runs; while [ ! -f release ]; do sleep 0.01; done"
                                    .into(),
                            ],
                            env: Vec::new(),
                            timeout_seconds: Some(10),
                        },
                        refresh: RefreshPolicy {
                            interval_seconds: None,
                            on_runner_completion: true,
                        },
                        output: CommandOutput::ExitStatus,
                    },
                }],
                ..WidgetDefinition::default()
            }),
        });
        registry
            .update_workbench(workspace.id, Some(0), document.clone())
            .await
            .unwrap();

        let mut jobs = tokio::task::JoinSet::new();
        schedule_runner(&registry, workspace.id, &mut jobs).await;
        let runs = path.join("runs");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !runs.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        schedule_runner(&registry, workspace.id, &mut jobs).await;
        assert_eq!(jobs.len(), 1, "the runner refresh should be coalesced");
        (registry, workspace.id, document, jobs)
    }

    async fn finish_held_refresh(path: &Path, mut jobs: tokio::task::JoinSet<()>) -> String {
        std::fs::write(path.join("release"), "").unwrap();
        jobs.join_next().await.unwrap().unwrap();
        assert!(jobs.is_empty());
        std::fs::read_to_string(path.join("runs")).unwrap()
    }

    #[tokio::test]
    async fn deleting_a_widget_retires_its_queued_runner_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, workspace, mut document, jobs) = hold_queued_refresh(dir.path()).await;
        document.widgets.clear();
        registry
            .update_workbench(workspace, Some(1), document)
            .await
            .unwrap();
        assert_eq!(finish_held_refresh(dir.path(), jobs).await, "run\n");
    }

    #[tokio::test]
    async fn closing_the_workspace_retires_its_queued_runner_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, workspace, _, jobs) = hold_queued_refresh(dir.path()).await;
        registry
            .close_workspace(workspace, false, WorktreeRemoval::Keep)
            .await
            .unwrap();
        assert_eq!(finish_held_refresh(dir.path(), jobs).await, "run\n");
    }

    #[tokio::test]
    async fn a_replacement_uses_only_its_own_queued_runner_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, workspace, mut document, mut jobs) = hold_queued_refresh(dir.path()).await;
        let source = &mut document.widgets[0].definition.as_mut().unwrap().sources[0];
        let WidgetSource::Command { command, .. } = &mut source.source else {
            unreachable!("the fixture installs a command source");
        };
        // The replacement records if it overlaps the original process.
        command.argv[2] =
            "if [ -f release ]; then echo replacement; else echo overlapped; fi >> runs".into();
        registry
            .update_workbench(workspace, Some(1), document)
            .await
            .unwrap();
        schedule_runner(&registry, workspace, &mut jobs).await;
        assert_eq!(jobs.len(), 1, "the original process still owns the slot");
        assert_eq!(
            finish_held_refresh(dir.path(), jobs).await,
            "run\nreplacement\n"
        );
    }

    #[tokio::test]
    async fn manual_refresh_rejects_output_from_an_edited_workbench() {
        let dir = tempfile::tempdir().unwrap();
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace(
                "Manual refresh".into(),
                dir.path().into(),
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        let mut document = registry.workbench(workspace).await.unwrap().document;
        document.widgets.push(WidgetInstance {
            id: "manual".into(),
            name: "Manual".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                sources: vec![NamedSource {
                    id: "command".into(),
                    source: WidgetSource::Command {
                        command: WorkspaceCommand {
                            argv: vec![
                                "/bin/sh".into(),
                                "-c".into(),
                                "touch started; while [ ! -f release ]; do sleep 0.01; done; printf old-output"
                                    .into(),
                            ],
                            env: Vec::new(),
                            timeout_seconds: Some(10),
                        },
                        refresh: RefreshPolicy::default(),
                        output: CommandOutput::Text { contains: None },
                    },
                }],
                display: WidgetDisplay {
                    summary: vec![WidgetField {
                        source: "command".into(),
                        field: "text".into(),
                        label: None,
                    }],
                    ..WidgetDisplay::default()
                },
                ..WidgetDefinition::default()
            }),
        });
        registry
            .update_workbench(workspace, Some(0), document.clone())
            .await
            .unwrap();

        let (reply, ()) = tokio::join!(
            registry.widget_results(workspace, Some("manual".into())),
            async {
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    while !dir.path().join("started").exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();

                let source = &mut document.widgets[0].definition.as_mut().unwrap().sources[0];
                let WidgetSource::Command { command, .. } = &mut source.source else {
                    unreachable!("the fixture installs a command source");
                };
                command.argv[2] = "printf new-output".into();
                registry
                    .update_workbench(workspace, Some(1), document)
                    .await
                    .unwrap();
                assert_eq!(registry.workbench(workspace).await.unwrap().revision, 2);
                std::fs::write(dir.path().join("release"), "").unwrap();
            }
        );

        assert!(
            matches!(&reply, Err(ProtoError::InvalidRequest(message)) if message.contains("refresh again")),
            "the in-flight refresh must ask for a retry, got {reply:?}"
        );
        let view = registry.widget_results(workspace, None).await.unwrap();
        assert_eq!(view[0].result.label, "Manual");
        let fresh = registry
            .widget_results(workspace, Some("manual".into()))
            .await
            .unwrap();
        assert_eq!(fresh[0].result.label, "new-output");
    }

    #[tokio::test]
    async fn unrelated_revision_keeps_the_queued_runner_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, workspace, mut document, jobs) = hold_queued_refresh(dir.path()).await;
        document.name = "Renamed".into();
        registry
            .update_workbench(workspace, Some(1), document)
            .await
            .unwrap();
        assert_eq!(finish_held_refresh(dir.path(), jobs).await, "run\nrun\n");
    }

    fn action(id: &str, action: WidgetAction) -> NamedAction {
        NamedAction {
            id: id.into(),
            label: id.into(),
            action,
        }
    }

    async fn install_actions(
        registry: &Registry,
        root: &Path,
        actions: Vec<NamedAction>,
    ) -> WorkspaceId {
        let workspace = registry
            .create_workspace("Action fixture".into(), root.into(), Default::default())
            .await
            .unwrap();
        let mut document = registry.workbench(workspace.id).await.unwrap().document;
        document.widgets.push(WidgetInstance {
            id: "report".into(),
            name: "Report".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                actions,
                ..WidgetDefinition::default()
            }),
        });
        registry
            .update_workbench(workspace.id, Some(0), document)
            .await
            .unwrap();
        workspace.id
    }

    fn command_action(argv: &[&str]) -> WidgetAction {
        WidgetAction::Command {
            command: WorkspaceCommand {
                argv: argv.iter().map(|arg| (*arg).into()).collect(),
                env: Vec::new(),
                timeout_seconds: Some(3),
            },
            run_in_runner: false,
        }
    }

    #[tokio::test]
    async fn widget_button_launches_only_a_declared_action_at_the_current_revision() {
        let dir = tempfile::tempdir().unwrap();
        let registry = test_registry(dir.path());
        let workspace = install_actions(
            &registry,
            dir.path(),
            vec![action(
                "run",
                WidgetAction::Command {
                    command: WorkspaceCommand {
                        argv: vec!["/bin/sh".into(), "-c".into(), "exit 7".into()],
                        env: Vec::new(),
                        timeout_seconds: None,
                    },
                    run_in_runner: true,
                },
            )],
        )
        .await;
        let state = registry.workbench(workspace).await.unwrap();
        let mut document = state.document;
        let definition = document.widgets[0].definition.as_mut().unwrap();
        definition
            .actions
            .push(action("secondary", command_action(&["/bin/true"])));
        definition
            .display
            .elements
            .push(daedalus_proto::workbench::WidgetElement::Button {
                action: "run".into(),
            });
        registry
            .update_workbench(workspace, Some(state.revision), document)
            .await
            .unwrap();

        assert!(
            registry
                .activate_widget(workspace, "report", state.revision, Some("run"), (100, 30))
                .await
                .is_err()
        );
        assert!(
            registry
                .activate_widget(
                    workspace,
                    "report",
                    state.revision + 1,
                    Some("secondary"),
                    (100, 30)
                )
                .await
                .is_err()
        );
        assert!(
            registry
                .widget_workspace(workspace)
                .await
                .unwrap()
                .info
                .panes
                .is_empty()
        );
        let WidgetActionResult::RunnerStarted(pane) = registry
            .activate_widget(
                workspace,
                "report",
                state.revision + 1,
                Some("run"),
                (100, 30),
            )
            .await
            .unwrap()
        else {
            panic!("expected a runner to start");
        };
        assert_eq!((pane.cols, pane.rows), (100, 30));
        let workspace = registry.widget_workspace(workspace).await.unwrap();
        let [handle] = workspace.handles.as_slice() else {
            panic!("expected one pane")
        };
        assert_eq!(handle.id(), pane.id);
        assert_eq!(handle.role(), PaneRole::Runner);
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            while handle.summary().await.unwrap().status != (PaneStatus::Exited { code: Some(7) }) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn widget_command_and_diff_run_in_the_workspace_and_return_displayable_details() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(&repo)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "git error: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(
            repo.join("tracked.txt"),
            "before
",
        )
        .unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-qm", "Initial fixture"]);
        std::fs::write(
            repo.join("tracked.txt"),
            "after
",
        )
        .unwrap();

        let registry = test_registry(dir.path());
        let workspace = install_actions(&registry, &repo, vec![
            action("command", command_action(&[
                "/bin/sh", "-c", "printf 'Local result: '; cat tracked.txt; printf 'check failed\n' >&2; exit 7",
            ])),
            action("diff", WidgetAction::Diff),
            action("missing-program", command_action(&["./missing-executable"])),
        ]).await;

        let WidgetActionResult::Output(result) = registry
            .invoke_widget_action(workspace, "report", "command")
            .await
            .unwrap()
        else {
            panic!("expected command output");
        };
        assert_eq!(result.label, "Local result: after");
        assert_eq!(result.level, StatusLevel::Error);
        assert_eq!(
            result.details,
            [
                ("Output".into(), "Local result: after".into()),
                (
                    "stderr".into(),
                    "check failed
"
                    .into()
                ),
            ]
        );

        std::fs::create_dir(repo.join("new directory")).unwrap();
        std::fs::write(repo.join("new directory/note.txt"), "untracked").unwrap();
        let WidgetActionResult::Output(result) = registry
            .invoke_widget_action(workspace, "report", "diff")
            .await
            .unwrap()
        else {
            panic!("expected Git diff");
        };
        assert_eq!(result.label, "diff --git a/tracked.txt b/tracked.txt");
        assert_eq!(result.level, StatusLevel::Ok);
        let diff = &result.details[0];
        assert_eq!(diff.0, "Output");
        assert!(
            diff.1.contains(
                "-before
+after"
            ),
            "{diff:?}"
        );
        let untracked = ("Untracked files".into(), "\"new directory/\"".into());
        assert_eq!(result.details[1], untracked);

        git(&["checkout", "--", "tracked.txt"]);
        let WidgetActionResult::Output(result) = registry
            .invoke_widget_action(workspace, "report", "diff")
            .await
            .unwrap()
        else {
            panic!("expected untracked files");
        };
        assert_eq!(result.label, "Untracked files");
        assert_eq!(result.level, StatusLevel::Ok);
        assert_eq!(result.details, [untracked]);

        std::fs::remove_file(repo.join("new directory/note.txt")).unwrap();
        let WidgetActionResult::Output(result) = registry
            .invoke_widget_action(workspace, "report", "diff")
            .await
            .unwrap()
        else {
            panic!("expected clean worktree output");
        };
        assert_eq!(result.label, "Working tree is clean");
        assert_eq!(result.level, StatusLevel::Ok);
        assert_eq!(
            result.details,
            [("Git status".into(), "Working tree is clean".into())]
        );

        let WidgetActionResult::Output(result) = registry
            .invoke_widget_action(workspace, "report", "missing-program")
            .await
            .unwrap()
        else {
            panic!("expected launch error");
        };
        assert_eq!(result.label, "missing-program");
        assert_eq!(result.level, StatusLevel::Error);
        assert!(
            matches!(result.details.as_slice(), [(key, value)] if key == "command" && value.contains("missing-executable"))
        );
    }

    #[tokio::test]
    async fn widget_diff_includes_staged_and_unstaged_edits_before_first_commit() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("file.txt"), "staged line\n").unwrap();
        // The full porcelain v2 status can exceed the command output limit even
        // when the staged diff fits. Branch detection must skip path records.
        for index in 0..650 {
            std::fs::File::create(repo.join(format!("f{index:03}"))).unwrap();
        }
        git(&["add", "."]);

        let registry = test_registry(dir.path());
        let workspace =
            install_actions(&registry, &repo, vec![action("diff", WidgetAction::Diff)]).await;
        let diff = || async {
            let WidgetActionResult::Output(result) = registry
                .invoke_widget_action(workspace, "report", "diff")
                .await
                .unwrap()
            else {
                panic!("expected Git diff");
            };
            assert_eq!(result.level, StatusLevel::Ok, "{result:?}");
            result.details
        };
        let staged = diff().await;
        assert!(staged.iter().any(|(_, text)| text.contains("+staged line")));

        std::fs::write(repo.join("file.txt"), "working line\n").unwrap();
        let both = diff().await;
        assert!(both.iter().any(|(_, text)| text.contains("+staged line")));
        assert!(
            both.iter()
                .any(|(_, text)| text.contains("-staged line\n+working line"))
        );
    }

    #[tokio::test]
    async fn widget_action_checks_owned_widget_action_and_terminal_ids() {
        let dir = tempfile::tempdir().unwrap();
        let registry = test_registry(dir.path());
        let workspace = install_actions(
            &registry,
            dir.path(),
            vec![
                action(
                    "logs",
                    WidgetAction::Logs {
                        role: PaneRole::Service,
                    },
                ),
                action(
                    "terminal",
                    WidgetAction::Terminal {
                        role: PaneRole::Agent,
                    },
                ),
                action(
                    "url",
                    WidgetAction::OpenUrl {
                        url: "https://example.invalid/report".into(),
                    },
                ),
            ],
        )
        .await;

        for (widget, action, expected) in [
            ("missing", "url", "No widget with ID 'missing'"),
            ("report", "missing", "No action with ID 'missing'"),
            ("report", "logs", "No service terminal"),
            ("report", "terminal", "No agent terminal"),
        ] {
            assert!(matches!(
                registry.invoke_widget_action(workspace, widget, action).await,
                Err(ProtoError::InvalidRequest(message)) if message == expected
            ));
        }
        assert!(matches!(
            registry.widget_results(workspace, Some("missing".into())).await,
            Err(ProtoError::InvalidRequest(message)) if message == "No widget with ID 'missing'"
        ));
        assert_eq!(
            registry
                .invoke_widget_action(workspace, "report", "url")
                .await
                .unwrap(),
            WidgetActionResult::OpenUrl("https://example.invalid/report".into())
        );
        assert!(
            registry
                .invoke_widget_action_reviewed(workspace, "report", 0, "url")
                .await
                .is_err()
        );
        let (action, changed) = registry
            .invoke_widget_action_reviewed(workspace, "report", 1, "url")
            .await
            .unwrap();
        assert_eq!(
            action,
            WidgetActionResult::OpenUrl("https://example.invalid/report".into())
        );
        assert!(!changed, "opening a URL is a client-side operation");

        let service = registry
            .spawn_pane(
                workspace,
                PaneRole::Service,
                Some(vec!["/bin/sh".into(), "-c".into(), "exec sleep 5".into()]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            registry
                .invoke_widget_action(workspace, "report", "logs")
                .await
                .unwrap(),
            WidgetActionResult::Pane(service.id)
        );
        registry
            .close_workspace(workspace, false, WorktreeRemoval::Keep)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn preview_runs_the_draft_command_and_rejects_unknown_template_source() {
        let dir = tempfile::tempdir().unwrap();
        let registry = test_registry(dir.path());
        let workspace = install_actions(&registry, dir.path(), Vec::new()).await;
        let mut definition = WidgetDefinition {
            sources: vec![NamedSource {
                id: "check".into(),
                source: WidgetSource::Command {
                    command: WorkspaceCommand {
                        argv: vec!["/bin/sh".into(), "-c".into(), "echo Preview-only".into()],
                        env: Vec::new(),
                        timeout_seconds: Some(3),
                    },
                    refresh: RefreshPolicy::default(),
                    output: CommandOutput::Text { contains: None },
                },
            }],
            ..WidgetDefinition::default()
        };
        let result = registry
            .preview_widget(workspace, "Draft".into(), definition.clone())
            .await
            .unwrap();
        assert_eq!(result.label, "Preview-only");
        assert_eq!(result.level, StatusLevel::Ok);
        assert!(
            result.observed_keys["check"]
                .iter()
                .any(|key| key == "exit_code")
        );
        assert!(
            !result.observed_keys["check"]
                .iter()
                .any(|key| key.contains("Preview-only"))
        );
        definition.display.summary.push(WidgetField {
            source: "not-configured".into(),
            field: "label".into(),
            label: None,
        });
        assert!(matches!(
            registry.preview_widget(workspace, "Draft".into(), definition).await,
            Err(ProtoError::InvalidRequest(message)) if message.contains("unknown source 'not-configured'")
        ));
        assert_eq!(
            registry
                .workbench(workspace)
                .await
                .unwrap()
                .document
                .widgets
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn runner_widget_tracks_only_its_saved_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace(
                "Runner inputs".into(),
                dir.path().into(),
                Default::default(),
            )
            .await
            .unwrap();
        let mut document = registry.workbench(workspace.id).await.unwrap().document;
        document.assignments = [("unit", 0), ("integration", 7)]
            .into_iter()
            .map(|(id, code)| Assignment {
                id: id.into(),
                name: id.into(),
                role: PaneRole::Runner,
                argv: vec!["/bin/sh".into(), "-c".into(), format!("exit {code}")],
            })
            .collect();
        for (id, assignment) in [
            ("unit", Some("unit")),
            ("integration", Some("integration")),
            ("missing", Some("missing")),
            ("latest", None),
        ] {
            document.widgets.push(WidgetInstance {
                id: id.into(),
                name: id.into(),
                pinned: true,
                template: None,
                definition: Some(WidgetDefinition {
                    sources: vec![NamedSource {
                        id: "run".into(),
                        source: WidgetSource::Runner {
                            assignment: assignment.map(str::to_owned),
                        },
                    }],
                    display: WidgetDisplay {
                        summary: vec![WidgetField {
                            source: "run".into(),
                            field: "exit_code".into(),
                            label: None,
                        }],
                        ..WidgetDisplay::default()
                    },
                    ..WidgetDefinition::default()
                }),
            });
        }
        registry
            .update_workbench(workspace.id, Some(0), document)
            .await
            .unwrap();
        for (id, code) in [("unit", 0), ("integration", 7)] {
            let runner = registry
                .launch_runner_assignment(workspace.id, id, None, 80, 24)
                .await
                .unwrap();
            let handle = registry.get_pane(runner.id).await.unwrap();
            assert_eq!(handle.assignment_id(), Some(id));
            tokio::time::timeout(std::time::Duration::from_secs(4), async {
                loop {
                    if handle.summary().await.unwrap().status
                        == (PaneStatus::Exited { code: Some(code) })
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }

        let widgets = registry.widget_results(workspace.id, None).await.unwrap();
        let summaries = widgets
            .iter()
            .map(|widget| (widget.id.as_str(), widget.result.label.as_str()))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(summaries["unit"], "0");
        assert_eq!(summaries["integration"], "7");
        assert_eq!(summaries["missing"], "Runner 'missing' unavailable");
        assert_eq!(summaries["latest"], "7");
        registry
            .close_workspace(workspace.id, false, WorktreeRemoval::Keep)
            .await
            .unwrap();
    }
}
