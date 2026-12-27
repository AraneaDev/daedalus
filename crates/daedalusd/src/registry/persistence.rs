mod move_pane;
mod restore;

use super::projects::ProjectSetupState;
use super::{Registry, WorkspaceRecord};
use crate::persistence::{
    PersistedProjectSetup, PersistedRecentProject, PersistedState, PersistedWorkspace,
    PersistedWorkspaceSetup, STATE_VERSION, StateStore,
};
use crate::workbench::store::WorkbenchStore;
use daedalus_proto::workbench::WorkbenchState;
use daedalus_proto::{Assignment, ProtoError, ServerEvent, WorkspaceId};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{OwnedMutexGuard, OwnedRwLockWriteGuard, RwLock};
use tracing::warn;

pub(super) enum PersistenceWriteState {
    Unchecked,
    Missing,
    Loaded,
    Rejected,
}

impl PersistenceWriteState {
    fn reject(&mut self, published: &AtomicBool) {
        *self = Self::Rejected;
        // Rejection is terminal until daemon restart.
        published.store(true, Ordering::Release);
    }
}

pub(super) enum WorkspaceChange {
    Register(Box<WorkspaceRecord>),
    Close(WorkspaceId),
    CloseGroup {
        primary: WorkspaceId,
        ids: Vec<WorkspaceId>,
        jobs: Vec<super::PaneHandle>,
    },
}

fn write_snapshot(
    store: &StateStore,
    mode: &mut PersistenceWriteState,
    rejected: &AtomicBool,
    state: &PersistedState,
) -> io::Result<()> {
    if matches!(mode, PersistenceWriteState::Unchecked) {
        *mode = match store.load_snapshot() {
            Ok(Some(_)) => PersistenceWriteState::Loaded,
            Ok(None) => PersistenceWriteState::Missing,
            Err(err) => {
                mode.reject(rejected);
                return Err(err);
            }
        };
    }
    if matches!(mode, PersistenceWriteState::Rejected) {
        return Err(rejected_snapshot(store.path()));
    }
    store.save(state)?;
    *mode = PersistenceWriteState::Loaded;
    Ok(())
}

fn rejected_snapshot(path: &std::path::Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "Cannot save to {} because the snapshot could not be loaded. Repair the snapshot or select a layout in {} and restart the daemon.",
            path.display(),
            crate::snapshots::directory(path).display()
        ),
    )
}

fn apply_workspace_change_to_snapshot(
    state: &mut PersistedState,
    change: &WorkspaceChange,
    id: WorkspaceId,
    recent: &[PersistedRecentProject],
) {
    state.workspaces.retain(|workspace| workspace.id != id);
    match change {
        WorkspaceChange::Register(record) => {
            state.workspaces.push(record.to_persisted());
            if let Some(label) = &record.external_compose_project
                && !label.is_empty()
            {
                state.retired_compose_projects.insert(label.clone());
            }
            state
                .workspaces
                .sort_by_key(|workspace| workspace.slot_index);
        }
        WorkspaceChange::CloseGroup { ids, .. } => {
            state.workspaces.retain(|entry| !ids.contains(&entry.id));
            state
                .workspace_setups
                .retain(|setup| !ids.contains(&setup.workspace_id));
        }
        WorkspaceChange::Close(_) => state
            .workspace_setups
            .retain(|setup| setup.workspace_id != id),
    }
    recent.clone_into(&mut state.recent_projects);
}

/// The membership state a saved workspace change is published into, with
/// its write guards already held.
struct CommitPublication {
    transfer: Option<(move_pane::Transfer, crate::recovery::Recovery)>,
    id: WorkspaceId,
    previous: Option<PersistedState>,
    recent: Vec<PersistedRecentProject>,
    workspaces: OwnedRwLockWriteGuard<HashMap<WorkspaceId, WorkspaceRecord>>,
    deferred: OwnedRwLockWriteGuard<Vec<PersistedWorkspace>>,
    panes: Arc<RwLock<HashMap<daedalus_proto::PaneId, super::PaneHandle>>>,
    workbench_store: WorkbenchStore,
    agent_bus: crate::agent_bus::Store,
    agent_nudges: Arc<std::sync::Mutex<crate::agent_nudge::Nudges>>,
    project_setups: Arc<RwLock<ProjectSetupState>>,
    recent_projects: Arc<RwLock<Vec<PersistedRecentProject>>>,
    retired_compose_projects: Arc<RwLock<BTreeSet<String>>>,
    event_tx: crate::event_broadcast::EventPublisher,
}

impl CommitPublication {
    /// Applies a saved change in memory, announces it, then evicts a closed
    /// workspace after the membership and persistence locks are released.
    fn apply_committed_change(
        self,
        change: WorkspaceChange,
        store: Option<&StateStore>,
        mode: OwnedMutexGuard<PersistenceWriteState>,
    ) -> Result<Vec<daedalus_proto::PaneId>, ProtoError> {
        let Self {
            mut transfer,
            id,
            previous,
            recent,
            mut workspaces,
            mut deferred,
            panes,
            workbench_store,
            agent_bus,
            agent_nudges,
            project_setups,
            recent_projects,
            retired_compose_projects,
            event_tx,
        } = self;
        let mut closed = Vec::new();
        let mut stopped = Vec::new();
        let discard_bus_snapshot = matches!(*mode, PersistenceWriteState::Loaded);
        match change {
            WorkspaceChange::Register(mut record) => {
                if let Err(error) = record.install_compose_override() {
                    let message =
                        format!("Failed to write the workspace Compose override: {error}");
                    if let (Some(store), Some(previous)) = (store, &previous)
                        && let Err(restore) = store.save(previous)
                    {
                        return Err(ProtoError::IoError(format!(
                            "{message}. Failed to restore the previous workspace snapshot at {}: {restore}",
                            store.path().display()
                        )));
                    }
                    return Err(ProtoError::IoError(message));
                }
                if let Some(label) = &record.external_compose_project
                    && !label.is_empty()
                {
                    retired_compose_projects
                        .blocking_write()
                        .insert(label.clone());
                }
                workspaces.insert(id, *record);
                if let Some((transfer, outgoing)) = &mut transfer {
                    transfer.publish(&mut workspaces, std::mem::take(outgoing), id, &event_tx);
                }
                deferred.retain(|entry| entry.id != id);
            }
            WorkspaceChange::Close(id) => closed.push(id),
            WorkspaceChange::CloseGroup { ids, jobs, .. } => {
                stopped.extend(jobs);
                deferred.retain(|entry| !ids.contains(&entry.id));
                let mut panes = panes.blocking_write();
                for id in &ids {
                    if let Some(record) = workspaces.get(id) {
                        stopped
                            .extend(record.pane_ids.iter().filter_map(|pane| panes.remove(pane)));
                    }
                }
                closed = ids;
            }
        }
        for &id in &closed {
            if let Some(record) = workspaces.remove(&id) {
                record.widget_commands.close();
            }
            agent_nudges
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .forget(id);
            project_setups.blocking_write().forget_workspace(id);
        }
        *recent_projects.blocking_write() = recent;
        drop(deferred);
        drop(workspaces);
        let _ = event_tx.send(ServerEvent::WorkspaceMembershipChanged);
        drop(mode);
        // Group publication removes the entire board, including its running team.
        // Never re-enter close_pane while holding the member lifecycle guards.
        let mut unverified = Vec::new();
        for handle in stopped {
            if !tokio::runtime::Handle::current().block_on(handle.close_confirmed()) {
                warn!(workspace = %handle.workspace_id(), pane = %handle.id(), "could not confirm terminal shutdown after group close");
                unverified.push(handle.id());
            }
        }
        for id in closed {
            // Readers have been retired. Eviction can wait for store I/O
            // without holding membership or persistence locks.
            workbench_store.evict_workspace(id);
            if let Err(error) = agent_bus.retire(id, discard_bus_snapshot) {
                warn!(workspace = %id, %error, "could not retire closed workspace agent bus state");
            }
        }
        Ok(unverified)
    }
}

impl Registry {
    pub(crate) fn persistence_health(&self) -> Option<daedalus_proto::PersistenceHealth> {
        use daedalus_proto::PersistenceHealth;
        let Some(store) = &self.state_store else {
            return Some(PersistenceHealth::NotConfigured);
        };
        if self.snapshot_rejected.load(Ordering::Acquire) {
            Some(PersistenceHealth::TemporarySnapshotRejected)
        } else {
            store
                .durability_confirmed()
                .then_some(PersistenceHealth::Durable)
        }
    }

    /// Persists the proposed lifecycle change before publishing it to any client.
    pub(super) async fn commit_workspace_change(
        &self,
        change: WorkspaceChange,
    ) -> Result<Vec<daedalus_proto::PaneId>, ProtoError> {
        self.commit_with_transfer(change, None).await
    }

    async fn commit_with_transfer(
        &self,
        mut change: WorkspaceChange,
        transfer: Option<move_pane::Transfer>,
    ) -> Result<Vec<daedalus_proto::PaneId>, ProtoError> {
        let mut mode = self.persist_lock.clone().lock_owned().await;
        let (id, name, root, canonical_root) = {
            let workspaces = self.workspaces.read().await;
            let record = match &change {
                WorkspaceChange::Register(record) => record.as_ref(),
                WorkspaceChange::Close(id) | WorkspaceChange::CloseGroup { primary: id, .. } => {
                    workspaces
                        .get(id)
                        .ok_or(ProtoError::WorkspaceNotFound(*id))?
                }
            };
            (
                record.id,
                record.name.clone(),
                record.root_dir.clone(),
                record.canonical_root_dir.clone(),
            )
        };
        let recent = self
            .recent_projects_after_contact(&name, &root, &canonical_root)
            .await;
        let mut state = self.persistence_snapshot().await;
        let previous = match &change {
            WorkspaceChange::Register(record)
                if record.pending_compose_override.is_some()
                    && self.state_store.is_some()
                    && !matches!(*mode, PersistenceWriteState::Rejected) =>
            {
                Some(state.clone())
            }
            _ => None,
        };
        let workspaces = self.workspaces.clone().write_owned().await;
        let transfer = if let Some(transfer) = transfer {
            let WorkspaceChange::Register(record) = &mut change else {
                return Err(ProtoError::Internal(
                    "Transfer requires registration".into(),
                ));
            };
            let outgoing = transfer.stage(&workspaces, record, &mut state)?;
            Some((transfer, outgoing))
        } else {
            None
        };
        apply_workspace_change_to_snapshot(&mut state, &change, id, &recent);

        let store = self.state_store.clone();
        let snapshot_rejected = self.snapshot_rejected.clone();
        let publication = CommitPublication {
            id,
            previous,
            recent,
            workspaces,
            transfer,
            deferred: self.deferred_workspaces.clone().write_owned().await,
            panes: self.panes.clone(),
            workbench_store: self.workbench_store.clone(),
            agent_bus: self.agent_bus.clone(),
            agent_nudges: Arc::clone(&self.agent_nudges),
            project_setups: Arc::clone(&self.project_setups),
            recent_projects: Arc::clone(&self.recent_projects),
            retired_compose_projects: Arc::clone(&self.retired_compose_projects),
            event_tx: self.event_tx.clone(),
        };
        // Hold publication and write guards through the blocking save so the
        // in-memory result follows a committed write even if the caller leaves.
        tokio::task::spawn_blocking(move || {
            if let Some(store) = &store {
                if publication.transfer.is_none() && !matches!(&change, WorkspaceChange::CloseGroup { .. }) && matches!(*mode, PersistenceWriteState::Rejected) {
                    warn!(workspace = %id, "workspace change is temporary because the startup snapshot was rejected");
                } else {
                    write_snapshot(store, &mut mode, &snapshot_rejected, &state)
                        .map_err(|err| ProtoError::IoError(format!("Failed to save workspace state: {err}")))?;
                }
            }
            publication.apply_committed_change(change, store.as_ref(), mode)
        })
        .await
        .map_err(|err| ProtoError::Internal(format!("Workspace state save task failed: {err}")))?
    }

    async fn persistence_snapshot(&self) -> PersistedState {
        let mut workspaces: Vec<PersistedWorkspace> = {
            let ws_map = self.workspaces.read().await;
            // Read both collections together so a retry cannot move a registration
            // between them halfway through the snapshot.
            let deferred = self.deferred_workspaces.read().await;
            ws_map
                .values()
                .map(WorkspaceRecord::to_persisted)
                .chain(deferred.iter().cloned())
                .collect()
        };
        workspaces.sort_by_key(|ws| ws.slot_index);
        let mut snapshot = PersistedState {
            version: STATE_VERSION,
            workspaces,
            recent_projects: self.recent_projects.read().await.clone(),
            retired_compose_projects: self.retired_compose_projects.read().await.clone(),
            project_order: self.project_order.read().await.clone(),
            ..PersistedState::default()
        };
        self.project_setups.read().await.save_into(&mut snapshot);
        snapshot
    }

    pub(super) async fn persist_state(&self) {
        let Some(store) = self.state_store.clone() else {
            return;
        };
        let mut mode = self.persist_lock.clone().lock_owned().await;
        let state = self.persistence_snapshot().await;
        let snapshot_rejected = self.snapshot_rejected.clone();
        match tokio::task::spawn_blocking(move || {
            write_snapshot(&store, &mut mode, &snapshot_rejected, &state)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                warn!(error = %err, "failed to persist daemon workspace state");
            }
            Err(err) => {
                warn!(error = %err, "state persistence task panicked");
            }
        }
    }

    /// Reserve the replacement identity on disk before a recovery can start a
    /// process. Hold the writer gate through installation, so rollback cannot
    /// overwrite another snapshot. The old offer stays in memory until success.
    pub(super) async fn commit_recovery_launch(
        &self,
        launch: super::panes::PaneLaunch,
        old_id: daedalus_proto::PaneId,
    ) -> Result<daedalus_proto::PaneSummary, ProtoError> {
        crate::pane_actor::native_terminal_grid_dimensions(launch.cols, launch.rows)?;
        let store = self
            .state_store
            .clone()
            .ok_or_else(|| ProtoError::IoError("Recovery requires a private state file.".into()))?;
        let mut mode = self.persist_lock.clone().lock_owned().await;
        let mut state = self.persistence_snapshot().await;
        let previous = state.clone();
        let target = state
            .workspaces
            .iter_mut()
            .find(|ws| ws.id == launch.workspace_id)
            .ok_or(ProtoError::WorkspaceNotFound(launch.workspace_id))?;
        let pane = target
            .recovery
            .panes
            .iter_mut()
            .find(|pane| pane.id == old_id)
            .ok_or(ProtoError::PaneNotFound(old_id))?;
        pane.id = launch.pane_id;
        // A crash before an explicitly requested launch completes cannot
        // turn an unverified replacement into an automatic shell.
        pane.auto_shell = launch.automatic;
        pane.history.clear();
        // The replacement gets its own binding only after successful installation.
        pane.resume = None;
        pane.binding = None;
        target
            .recovery
            .recover_rules(old_id, launch.pane_id, launch.automatic);
        target
            .recovery
            .update_task_pane(old_id, Some(launch.pane_id));
        let rejected = self.snapshot_rejected.clone();
        let (mode, store) = tokio::task::spawn_blocking(move || {
            write_snapshot(&store, &mut mode, &rejected, &state).map_err(|error| {
                ProtoError::IoError(format!("Failed to save terminal recovery: {error}"))
            })?;
            Ok::<_, ProtoError>((mode, store))
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("Recovery save failed: {error}")))??;

        let manual = !launch.automatic;
        let result = if store.durability_confirmed() {
            self.install_without_save(launch).await
        } else {
            Err(ProtoError::IoError(
                "Could not confirm terminal recovery was saved.".into(),
            ))
        };
        if let Err(error) = result {
            return tokio::task::spawn_blocking(move || {
                let _guard = mode;
                Err(match store.save(&previous) {
                    Ok(()) => error,
                    Err(rollback) => ProtoError::IoError(format!(
                        "{error}. Could not restore the previous recovery snapshot: {rollback}"
                    )),
                })
            })
            .await
            .map_err(|error| ProtoError::Internal(format!("Recovery rollback failed: {error}")))?;
        }
        if manual {
            // The new process is live. Never roll back to the consumed offer, even
            // if saving its replacement fails. The layout already has the new ID.
            let installed = self.persistence_snapshot().await;
            tokio::task::spawn_blocking(move || {
                let _guard = mode;
                match store.save_primary(&installed) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(ProtoError::IoError(
                        "Terminal launched, but saving its recovery session could not be confirmed."
                            .into(),
                    )),
                    Err(error) => Err(ProtoError::IoError(format!(
                        "Terminal launched, but saving its recovery session failed: {error}"
                    ))),
                }
            })
            .await
            .map_err(|error| {
                ProtoError::Internal(format!(
                    "Terminal launched, but the recovery save task failed: {error}"
                ))
            })??;
        }
        result
    }

    /// Publish the edit only after the private snapshot is replaced. The caller
    /// holds the lifecycle lock, and the write guard excludes a concurrent capture.
    pub(super) async fn edit_recovery(
        &self,
        id: WorkspaceId,
        edit: impl FnOnce(
            &mut crate::recovery::Recovery,
            &[daedalus_proto::PaneId],
        ) -> Result<(), ProtoError>,
    ) -> Result<bool, ProtoError> {
        let mut mode = self.persist_lock.clone().lock_owned().await;
        let mut state = self.persistence_snapshot().await;
        let mut workspaces = self.workspaces.clone().write_owned().await;
        let ws = workspaces
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        let mut recovery = ws.recovery.clone();
        edit(&mut recovery, &ws.pane_ids)?;
        if recovery == ws.recovery {
            return Ok(false);
        }
        let target = state
            .workspaces
            .iter_mut()
            .find(|ws| ws.id == id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        let tasks_changed = recovery.tasks != ws.recovery.tasks;
        let event_tx = self.event_tx.clone();
        target.recovery = recovery.clone();
        let store = self.state_store.clone();
        let rejected = self.snapshot_rejected.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(store) = store {
                write_snapshot(&store, &mut mode, &rejected, &state).map_err(|error| {
                    ProtoError::IoError(format!("Failed to save terminal recovery: {error}"))
                })?;
            }
            workspaces
                .get_mut(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?
                .recovery = recovery;
            if tasks_changed {
                let _ = event_tx.send(daedalus_proto::ServerEvent::WorkspaceMembershipChanged);
            }
            Ok(true)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("Recovery save failed: {error}")))?
    }

    pub(super) async fn persist_project_setup(
        &self,
        root_dir: PathBuf,
        canonical_root: PathBuf,
        assignments: Vec<Assignment>,
        versioned: Option<(WorkspaceId, WorkbenchState)>,
        lifecycle: tokio::sync::OwnedMutexGuard<()>,
        mut mode: tokio::sync::OwnedMutexGuard<PersistenceWriteState>,
    ) -> Result<
        (
            tokio::sync::OwnedMutexGuard<()>,
            tokio::sync::OwnedMutexGuard<PersistenceWriteState>,
        ),
        ProtoError,
    > {
        let workspace_setup = versioned
            .as_ref()
            .map(|(id, state)| PersistedWorkspaceSetup {
                workspace_id: *id,
                revision: state.revision,
                assignments: assignments.clone(),
            });
        let runtime = if let Some((id, state)) = versioned {
            Some((id, state, self.workbench_widget_commands(id).await?))
        } else {
            None
        };
        let snapshot = if let Some(store) = self.state_store.clone() {
            let mut state = self.persistence_snapshot().await;
            let setup = PersistedProjectSetup {
                root_dir: canonical_root.clone(),
                assignments: assignments.clone(),
            };
            match state
                .project_setups
                .binary_search_by(|entry| entry.root_dir.cmp(&canonical_root))
            {
                Ok(index) => state.project_setups[index] = setup,
                Err(index) => state.project_setups.insert(index, setup),
            }
            if let Some(setup) = &workspace_setup {
                match state
                    .workspace_setups
                    .binary_search_by_key(&setup.workspace_id.0, |entry| entry.workspace_id.0)
                {
                    Ok(index) => state.workspace_setups[index] = setup.clone(),
                    Err(index) => state.workspace_setups.insert(index, setup.clone()),
                }
            }
            Some((store, state))
        } else {
            None
        };
        let project_setups = self.project_setups.clone();
        let event_tx = self.event_tx.clone();
        let snapshot_rejected = self.snapshot_rejected.clone();
        // Keep the write locks, state update, and announcement together even if the
        // connection drops while the blocking file operation is in progress.
        tokio::task::spawn_blocking(move || {
            if let Some((store, state)) = snapshot {
                write_snapshot(&store, &mut mode, &snapshot_rejected, &state).map_err(|err| {
                    ProtoError::IoError(format!("Failed to save project setup: {err}"))
                })?;
            }
            project_setups.blocking_write().confirm(
                canonical_root,
                assignments.clone(),
                workspace_setup,
            );
            if let Some((id, state, widget_commands)) = runtime {
                Self::publish_workbench_change(&event_tx, id, &widget_commands, &state);
            }
            let _ = event_tx.send(ServerEvent::ProjectSetupChanged {
                root_dir,
                assignments,
            });
            Ok((lifecycle, mode))
        })
        .await
        .map_err(|err| ProtoError::Internal(format!("Project setup save task failed: {err}")))?
    }
}
