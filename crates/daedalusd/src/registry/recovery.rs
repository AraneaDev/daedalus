use super::Registry;
use super::panes::{PaneInstallKind, PaneLaunch};
use crate::recovery::{HISTORY_TOTAL, SavedPane, limit_history};
use daedalus_proto::actions_v2::{RecoveryEntry, RecoveryOutcome, RecoveryState};
use daedalus_proto::{PaneId, PaneStatus, PaneSummary, ProtoError, WorkspaceId};

impl Registry {
    pub(crate) async fn report_session(
        &self,
        id: WorkspaceId,
        pane: PaneId,
        token: uuid::Uuid,
        session: crate::recovery::Session,
    ) -> Result<(), ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let handle = self.get_pane(pane).await?;
        if handle.workspace_id() != id
            || matches!(handle.summary().await?.status, PaneStatus::Exited { .. })
        {
            return Ok(());
        }
        self.edit_recovery(id, |recovery, live| {
            if live.contains(&pane)
                && let Some(saved) = recovery.panes.iter_mut().find(|saved| saved.id == pane)
                && let Some((source, expected, scope)) = saved.reporter
                && source == session.provider()
                && expected == token
                && let Some(binding) = scope.bind(session)
                && saved.resume.is_none()
            {
                saved.resume = Some(session);
                saved.binding = Some(binding);
                saved.reporter = None;
            }
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// A native client may report an expired session after spawn has succeeded.
    /// Keep its terminal visible for inspection and offer only a fresh shell on failure.
    async fn recovery_offers(
        &self,
        id: WorkspaceId,
        only: Option<PaneId>,
    ) -> Result<(bool, Vec<SavedPane>), ProtoError> {
        let (enabled, mut candidates, root, env) = {
            let map = self.workspaces.read().await;
            let ws = map.get(&id).ok_or(ProtoError::WorkspaceNotFound(id))?;
            let candidates = ws
                .recovery
                .panes
                .iter()
                .filter(|pane| only.is_none_or(|target| target == pane.id))
                .filter(|pane| pane.resumed || !ws.pane_ids.contains(&pane.id))
                .cloned()
                .collect::<Vec<_>>();
            (
                ws.recovery.history_enabled,
                candidates,
                ws.root_dir.clone(),
                ws.injected_env.clone(),
            )
        };
        // Provider checks touch the filesystem. Release the workspace map
        // before resolving executables and checking account file metadata.
        let candidates = tokio::task::spawn_blocking(move || {
            for pane in &mut candidates {
                pane.resume = pane.verified_session(id, &root, &env);
            }
            candidates
        })
        .await
        .map_err(|err| ProtoError::Internal(err.to_string()))?;
        let mut offers = Vec::new();
        for mut pane in candidates {
            if pane.resumed {
                let Ok(handle) = self.get_pane(pane.id).await else {
                    continue;
                };
                if !handle
                    .summary()
                    .await
                    .is_ok_and(|s| matches!(s.status, PaneStatus::Exited {code} if code != Some(0)))
                {
                    continue;
                }
                pane.resume = None;
            }
            offers.push(pane);
        }
        Ok((enabled, offers))
    }

    async fn recovery_offer(&self, id: WorkspaceId, pane: PaneId) -> Result<SavedPane, ProtoError> {
        self.recovery_offers(id, Some(pane))
            .await?
            .1
            .pop()
            .ok_or(ProtoError::PaneNotFound(pane))
    }

    pub(crate) async fn recovery_list(&self, id: WorkspaceId) -> Result<RecoveryState, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let tasks = self.terminal_tasks(id).await?;
        let reopened = self
            .workspaces
            .read()
            .await
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .recovery
            .panes
            .iter()
            .filter(|pane| !pane.previous.is_empty())
            .map(|pane| (pane.id.to_string(), pane.previous.clone()))
            .collect();
        let (history_enabled, saved) = self.recovery_offers(id, None).await?;
        tokio::task::spawn_blocking(move || {
            let entries = saved
                .into_iter()
                .map(|pane| RecoveryEntry {
                    pane_id: pane.id,
                    role: pane.role,
                    name: pane.name,
                    cwd: pane.cwd.to_string_lossy().into_owned(),
                    available: pane.cwd.is_absolute() && pane.cwd.is_dir(),
                    history: pane.history,
                    resume: pane.resume.map(|session| session.label()),
                })
                .collect();
            RecoveryState {
                reopened: Some(reopened),
                tasks: Some(Box::new(tasks)),
                history_enabled,
                entries,
            }
        })
        .await
        .map_err(|err| ProtoError::Internal(err.to_string()))
    }

    pub(crate) async fn restore_shells(&self) -> Vec<RecoveryOutcome> {
        let candidates: Vec<_> = self
            .workspaces
            .read()
            .await
            .values()
            .filter(|ws| !ws.stopped)
            .flat_map(|ws| {
                ws.recovery
                    .panes
                    .iter()
                    .filter(|pane| pane.auto_shell && !ws.pane_ids.contains(&pane.id))
                    .map(|pane| (ws.id, pane.id))
            })
            .collect();
        let mut results = Vec::new();
        for (id, pane_id) in candidates {
            let (pane, error) = match self.restore_shell(id, pane_id).await {
                Ok(None) => continue,
                Ok(Some(pane)) => (Some(pane), None),
                Err(error) => (None, Some(error.to_string())),
            };
            results.push(RecoveryOutcome {
                pane_id,
                pane,
                error,
            });
        }
        results
    }

    async fn restore_shell(
        &self,
        id: WorkspaceId,
        pane_id: PaneId,
    ) -> Result<Option<PaneSummary>, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        // A live attachment or another restore attempt can consume the saved slot.
        let saved = {
            let map = self.workspaces.read().await;
            let ws = map.get(&id).ok_or(ProtoError::WorkspaceNotFound(id))?;
            if ws.stopped
                || ws.pane_ids.contains(&pane_id)
                || self.panes.read().await.contains_key(&pane_id)
                || ws
                    .recovery
                    .records
                    .finished
                    .iter()
                    .any(|entry| entry.pane_id == pane_id)
            {
                return Ok(None);
            }
            let Some(saved) = ws.recovery.panes.iter().find(|saved| {
                saved.id == pane_id
                    && saved.auto_shell
                    && saved.assignment_id.is_none()
                    && saved.resume.is_none()
                    && saved.binding.is_none()
            }) else {
                return Ok(None);
            };
            saved.clone()
        };
        self.open_saved_pane(id, saved, false, 80, 24, true)
            .await
            .map(Some)
    }

    pub(crate) async fn recovery_group(
        &self,
        id: WorkspaceId,
        selected: Vec<PaneId>,
        cols: u16,
        rows: u16,
    ) -> Result<Vec<RecoveryOutcome>, ProtoError> {
        let unique: std::collections::HashSet<_> = selected.iter().collect();
        if selected.is_empty() || unique.len() != selected.len() {
            return Err(ProtoError::InvalidRequest(
                "Select distinct saved terminals.".into(),
            ));
        }
        let mut results = Vec::new();
        // Recheck each ID under the same lifecycle lock used by individual opens.
        // Another viewer can consume one offer without invalidating the rest.
        for pane_id in selected {
            let (pane, error) = match self.recovery_open(id, pane_id, false, cols, rows).await {
                Ok(pane) => (Some(pane), None),
                Err(error) => (None, Some(error.to_string())),
            };
            results.push(RecoveryOutcome {
                pane_id,
                pane,
                error,
            });
        }
        Ok(results)
    }

    pub(crate) async fn recovery_open(
        &self,
        id: WorkspaceId,
        pane_id: PaneId,
        resume: bool,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let saved = self.recovery_offer(id, pane_id).await?;
        self.open_saved_pane(id, saved, resume, cols, rows, false)
            .await
    }

    async fn open_saved_pane(
        &self,
        id: WorkspaceId,
        saved: SavedPane,
        resume: bool,
        cols: u16,
        rows: u16,
        automatic: bool,
    ) -> Result<PaneSummary, ProtoError> {
        let pane_id = saved.id;
        if !saved.cwd.is_absolute()
            || !tokio::fs::metadata(&saved.cwd)
                .await
                .is_ok_and(|m| m.is_dir())
        {
            return Err(ProtoError::InvalidRequest(
                "The saved directory is unavailable.".into(),
            ));
        }
        let command = if resume {
            Some(
                saved
                    .resume
                    .ok_or_else(|| {
                        ProtoError::InvalidRequest(
                            "No recognized session. Open a fresh shell instead.".into(),
                        )
                    })?
                    .argv(),
            )
        } else {
            None
        };
        let mut launch =
            PaneLaunch::new(id, saved.role, command, cols, rows, PaneInstallKind::Extra);
        launch.automatic = automatic;
        launch.cwd = Some(saved.cwd.clone());
        launch.replaces = saved.resumed.then_some(pane_id);
        launch.recovery = Some(saved);
        self.commit_recovery_launch(launch, pane_id).await
    }

    pub(crate) async fn recovery_discard(
        &self,
        id: WorkspaceId,
        pane: PaneId,
    ) -> Result<(), ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        self.recovery_offer(id, pane).await?;
        self.edit_recovery(id, |recovery, _| {
            recovery.remove(pane);
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// None means clear without changing the workspace preference.
    pub(crate) async fn recovery_history(
        &self,
        id: WorkspaceId,
        enabled: Option<bool>,
    ) -> Result<bool, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        self.edit_recovery(id, |recovery, live| {
            if let Some(value) = enabled {
                recovery.history_enabled = value;
            }
            if enabled != Some(true) {
                for pane in &mut recovery.panes {
                    pane.history.clear();
                    pane.previous.clear();
                    pane.excluded = live.contains(&pane.id);
                }
            }
            Ok(())
        })
        .await
    }

    /// Query each actor without holding registry locks. Check consent, membership and
    /// exclusion again at publication so an in-flight read cannot undo a clear.
    pub(crate) async fn refresh_recovery(&self) {
        if self.state_store.is_none() {
            return;
        }
        let (work, mut budget) = {
            let map = self.workspaces.read().await;
            let deferred = self.deferred_workspaces.read().await;
            let panes = self.panes.read().await;
            let mut work = Vec::new();
            let mut budget = HISTORY_TOTAL;
            for snapshot in map
                .values()
                .map(|w| &w.recovery)
                .chain(deferred.iter().map(|w| &w.recovery))
            {
                for saved in &snapshot.panes {
                    budget = budget.saturating_sub(saved.retained_bytes());
                    if let Some(handle) = panes.get(&saved.id) {
                        work.push((
                            handle.clone(),
                            snapshot.history_enabled && !saved.excluded,
                            saved.captured,
                            saved.auto_shell,
                        ));
                    }
                }
            }
            (work, budget)
        };
        let mut changed = false;
        for (pane, record, captured, auto_shell) in work {
            let Some(update) = pane.recovery(record, captured).await else {
                continue;
            };
            // Prefer the shell's own directory on Linux. Foreground programs
            // can emit OSC 7 for a different directory or host.
            // If the process path cannot be verified, keep the last reliable
            // directory instead of accepting an unverified terminal report.
            let cwd = if cfg!(target_os = "linux") && auto_shell {
                super::terminal::terminal_cwd(pane.clone(), None)
                    .await
                    .ok()
                    .flatten()
            } else {
                update.cwd
            };
            let mut map = self.workspaces.write().await;
            let Some(ws) = map.get_mut(&pane.workspace_id()) else {
                continue;
            };
            if let Some(PaneStatus::Exited { code }) = update.status {
                changed |= ws.recovery.finish_terminal(pane.id(), code);
            }
            let Some(saved) = ws
                .recovery
                .panes
                .iter_mut()
                .find(|saved| saved.id == pane.id())
            else {
                continue;
            };
            if matches!(update.status, Some(PaneStatus::Exited { .. })) && saved.auto_shell {
                saved.auto_shell = false;
                changed = true;
            }
            if let Some(cwd) = cwd
                .filter(|path| path.is_absolute() && path.to_str().is_some() && path != &saved.cwd)
            {
                saved.cwd = cwd;
                changed = true;
            }
            if update.failed {
                changed |= saved.resume.take().is_some();
                saved.binding = None;
            }
            if ws.recovery.history_enabled
                && !saved.excluded
                && let Some((at, mut text)) = update.history
            {
                budget += saved.retained_bytes();
                limit_history(&mut text, &mut budget);
                crate::recovery::trim_previous(&mut saved.previous, &text, &mut budget);
                changed |= saved.history != text;
                saved.history = text;
                saved.captured = Some(at);
            }
        }
        if changed {
            self.persist_state().await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::persistence::StateStore;
    use crate::registry::workspace_close::{
        WorkspaceCleanupCommands, WorkspaceCloseOptions, WorktreeRemoval,
    };
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::PaneRole;
    use std::time::Duration;

    impl Registry {
        // Simulate a change between verification and reservation, without
        // relying on filesystem timing or racing a background task.
        pub(crate) async fn resume_during_change(
            &self,
            id: WorkspaceId,
            pane: PaneId,
            change: impl FnOnce(),
        ) -> Result<PaneSummary, ProtoError> {
            let _lifecycle = self.lock_workspace_lifecycle(id).await?;
            let saved = self.recovery_offer(id, pane).await?;
            let command = saved.resume.unwrap().argv();
            let mut launch = PaneLaunch::new(
                id,
                saved.role,
                Some(command),
                80,
                24,
                PaneInstallKind::Extra,
            );
            launch.cwd = Some(saved.cwd.clone());
            launch.recovery = Some(saved);
            change();
            self.commit_recovery_launch(launch, pane).await
        }
    }

    #[tokio::test]
    async fn recovery_cold_start_retries_a_partial_restore_once() {
        const CHILD_ROOT: &str = "DAEDALUS_TEST_PARTIAL_RESTORE";
        let registry = |root: &std::path::Path| {
            Registry::new_with_state_store(
                Supervisor::with_mode(IsolationMode::PgidFallback),
                ShellIntegration::prepare(root).unwrap(),
                tokio::sync::broadcast::channel(64).0,
                Some(StateStore::new(root.join("private/state.json"))),
            )
        };
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let partial = registry(std::path::Path::new(&root));
            partial.restore_persisted_workspaces().await.unwrap();
            let (id, pane) = {
                let map = partial.workspaces.read().await;
                let ws = map.values().next().unwrap();
                (ws.id, ws.recovery.panes[0].id)
            };
            partial.restore_shell(id, pane).await.unwrap().unwrap();
            // Exit immediately, bypassing shutdown, final refresh and destructors.
            std::process::exit(42);
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = registry(root);
        let id = first
            .create_workspace("fixture".into(), root.into(), Default::default())
            .await
            .unwrap()
            .id;
        let mut ids = Vec::new();
        for role in [PaneRole::Service, PaneRole::Agent] {
            ids.push(
                first
                    .spawn_pane(id, role, None, None, 80, 24, Default::default())
                    .await
                    .unwrap()
                    .id,
            );
        }
        use daedalus_proto::actions_v2::{AutomationRule, SavedScope};
        first
            .set_automation_rule(
                id,
                AutomationRule {
                    id: uuid::Uuid::new_v4(),
                    source: ids[0],
                    target: None,
                    action: "record".into(),
                    trigger: "done".into(),
                    enabled: true,
                    saved: Some(SavedScope {
                        provider: None,
                        condition: "always".into(),
                    }),
                },
            )
            .await
            .unwrap();
        first.close_all().await;
        let status = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "registry::recovery::tests::recovery_cold_start_retries_a_partial_restore_once",
            ])
            .env(CHILD_ROOT, root)
            .kill_on_drop(true)
            .status()
            .await
            .unwrap();
        assert_eq!(status.code(), Some(42));
        let second = registry(root);
        second.restore_persisted_workspaces().await.unwrap();
        let after_crash = second.recovery_list(id).await.unwrap().entries;
        assert_eq!(after_crash.len(), 2);
        assert_ne!(after_crash[0].pane_id, ids[0]);
        assert_eq!(after_crash[1].pane_id, ids[1]);
        let survivor = second
            .restore_shell(id, after_crash[0].pane_id)
            .await
            .unwrap()
            .unwrap();
        let (left, right) = tokio::join!(second.restore_shells(), second.restore_shells());
        let results = left.into_iter().chain(right).collect::<Vec<_>>();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].pane_id, ids[1]);
        assert!(results[0].pane.is_some());
        assert_eq!(second.workspaces.read().await[&id].pane_ids[0], survivor.id);
        assert_eq!(second.panes.read().await.len(), 2);
        assert!(second.restore_shells().await.is_empty());
        let rules = second.saved_automation_status(id).await.unwrap().rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].source, survivor.id);
        assert!(!rules[0].enabled);
        second.close_all().await;
    }

    #[tokio::test]
    async fn recovery_after_stop_keeps_new_panes_and_failed_close_preserves_dormant_history() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("compose.yml"), "services: {}\n").unwrap();
        let registry = || {
            Registry::new_with_state_store(
                Supervisor::with_mode(IsolationMode::PgidFallback),
                ShellIntegration::prepare(root).unwrap(),
                tokio::sync::broadcast::channel(64).0,
                Some(StateStore::new(root.join("private/state.json"))),
            )
        };
        let first = registry();
        let id = first
            .create_workspace("fixture".into(), root.into(), Default::default())
            .await
            .unwrap()
            .id;
        first.recovery_history(id, Some(true)).await.unwrap();
        first
            .stop_workspace_with(id, |_, _, _| Ok(()))
            .await
            .unwrap();
        let pane = first
            .spawn_pane(
                id,
                PaneRole::Service,
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "echo history; exec /bin/cat".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap();
        let handle = first.get_pane(pane.id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while handle.activity().await.unwrap().last_output.is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        first.close_all().await;
        let second = registry();
        second.restore_persisted_workspaces().await.unwrap();
        let before = second.recovery_list(id).await.unwrap();
        assert_eq!(before.entries.len(), 1);
        assert_eq!(before.entries[0].pane_id, pane.id);
        assert_eq!(before.entries[0].history, "history");
        second
            .spawn_pane(id, PaneRole::Runner, None, None, 80, 24, Default::default())
            .await
            .unwrap();
        let result = second
            .close_workspace_internal(
                id,
                WorkspaceCloseOptions {
                    compose_down: true,
                    worktree: WorktreeRemoval::Keep,
                    persist: true,
                },
                WorkspaceCleanupCommands {
                    compose_down: |_, _, _| Err("injected failure".into()),
                    ..Default::default()
                },
                &mut false,
            )
            .await;
        assert!(result.unwrap_err().to_string().contains("injected failure"));
        assert_eq!(second.recovery_list(id).await.unwrap(), before);
        second.close_all().await;
        let third = registry();
        third.restore_persisted_workspaces().await.unwrap();
        assert_eq!(third.recovery_list(id).await.unwrap(), before);
        third
            .stop_workspace_with(id, |_, _, _| Ok(()))
            .await
            .unwrap();
        assert!(third.recovery_list(id).await.unwrap().entries.is_empty());
    }
}
