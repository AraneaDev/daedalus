use super::{Registry, WorkspaceChange, WorkspaceRecord, write_snapshot};
use crate::{
    pane_actor::PaneHandle, persistence::PersistedState, recovery::Recovery,
    registry::terminal::valid_label,
};
use daedalus_proto::{
    PaneId, PaneStatus, ProtoError, ServerEvent, WorkspaceId,
    actions_v2::TerminalTask,
    task_tree::{PaneDestination, TaskLayout, from_flat},
};
use std::collections::HashMap;
use tokio::sync::OwnedMutexGuard;

fn stale() -> ProtoError {
    ProtoError::InvalidRequest(
        "The workspace or terminal changed. Refresh both workspaces and try again.".into(),
    )
}

fn arrange(
    recovery: &mut Recovery,
    pane: PaneId,
    target: &PaneDestination,
) -> Result<(), ProtoError> {
    match target {
        PaneDestination::Split {
            neighbor,
            direction,
            ratio,
            ..
        } => {
            if recovery.tasks.parked.contains(neighbor) {
                return Err(stale());
            }
            let tab = recovery
                .tasks
                .tabs
                .iter_mut()
                .find(|t| t.panes.contains(neighbor))
                .ok_or_else(stale)?;
            let key = tab.id.to_string();
            let mut tree = recovery
                .trees
                .remove(&key)
                .or_else(|| from_flat(tab))
                .ok_or_else(stale)?;
            if !tree.split_at(*neighbor, pane, *direction, *ratio) {
                return Err(ProtoError::InvalidRequest(
                    "Choose a different neighbor and a ratio between 15 and 85.".into(),
                ));
            }
            tree.project(tab);
            if !tree.matches(tab) {
                return Err(ProtoError::InvalidRequest(
                    "Terminal split depth exceeded.".into(),
                ));
            }
            recovery.trees.insert(key, tree);
        }
        PaneDestination::NewTab { name, .. } | PaneDestination::NewWorkspace { name } => {
            if recovery.tasks.tabs.len() >= 128 || !valid_label(name) {
                return Err(ProtoError::InvalidRequest(
                    "Invalid name or tab limit reached.".into(),
                ));
            }
            recovery.tasks.tabs.push(TerminalTask {
                id: uuid::Uuid::new_v4(),
                name: name.clone(),
                panes: vec![pane],
                vertical: false,
                ratio: 50,
            });
        }
    }
    Ok(())
}

// The lifecycle and registration locks follow the write into the blocking
// task, even if the request is cancelled while saving.
pub(super) struct Transfer {
    source: WorkspaceId,
    revision: u64,
    handle: PaneHandle,
    cwd: Option<std::path::PathBuf>,
    _guards: Vec<OwnedMutexGuard<()>>,
}

impl Transfer {
    fn source<'a>(
        &self,
        workspaces: &'a HashMap<WorkspaceId, WorkspaceRecord>,
    ) -> Result<&'a WorkspaceRecord, ProtoError> {
        let from = workspaces.get(&self.source).ok_or_else(stale)?;
        if from.stopped
            || from.worktree_removed
            || !from.pane_ids.contains(&self.handle.id())
            || from.recovery.tasks.revision != self.revision
            || self.handle.exit_status().is_some()
            || self.handle.workspace_id() != self.source
        {
            return Err(stale());
        }
        Ok(from)
    }

    fn migrate(&self, outgoing: &mut Recovery, incoming: &mut Recovery) -> Result<(), ProtoError> {
        let pane = self.handle.id();
        let mut saved = outgoing
            .panes
            .iter()
            .find(|p| p.id == pane)
            .cloned()
            .ok_or_else(stale)?;
        if let Some(cwd) = &self.cwd {
            saved.cwd.clone_from(cwd);
        }
        // A live screen may still contain output from before the move.
        if !outgoing.history_enabled || !incoming.history_enabled {
            saved.excluded = true;
            saved.history.clear();
            saved.previous.clear();
            saved.captured = None;
        }
        incoming.panes.push(saved);
        if let Some(name) = outgoing.tasks.names.get(&pane.to_string()) {
            incoming.tasks.names.insert(pane.to_string(), name.clone());
        }
        if let Some(labels) = outgoing.records.labels.get(&pane.to_string()) {
            outgoing.records.revision.checked_add(1).ok_or_else(stale)?;
            incoming
                .records
                .labels
                .insert(pane.to_string(), labels.clone());
            incoming.records.revision =
                incoming.records.revision.checked_add(1).ok_or_else(stale)?;
        }
        outgoing.remove(pane);
        outgoing.tasks.revision = self.revision.checked_add(1).ok_or_else(stale)?;
        incoming.tasks.revision = incoming.tasks.revision.checked_add(1).ok_or_else(stale)?;
        Ok(())
    }

    pub(super) fn stage(
        &self,
        workspaces: &HashMap<WorkspaceId, WorkspaceRecord>,
        record: &mut WorkspaceRecord,
        state: &mut PersistedState,
    ) -> Result<Recovery, ProtoError> {
        let source = self.source(workspaces)?;
        if source.canonical_root_dir != record.canonical_root_dir {
            return Err(stale());
        }
        source.check_publisher_capacity(self.handle.id(), record)?;
        let mut outgoing = source.recovery.clone();
        self.migrate(&mut outgoing, &mut record.recovery)?;
        put(state, self.source, &outgoing)?;
        Ok(outgoing)
    }

    pub(super) fn publish(
        &self,
        workspaces: &mut HashMap<WorkspaceId, WorkspaceRecord>,
        outgoing: Recovery,
        destination: WorkspaceId,
        events: &crate::event_broadcast::EventPublisher,
    ) {
        let pane = self.handle.id();
        let from = workspaces.get_mut(&self.source).expect("locked source");
        from.recovery = outgoing;
        if destination != self.source {
            from.pane_ids.retain(|id| *id != pane);
            let publishers = from.take_pane_publishers(pane);
            from.remove_pane_statuses(pane, events);
            let to = workspaces
                .get_mut(&destination)
                .expect("locked destination");
            to.status_publishers.extend(publishers);
            to.pane_ids.push(pane);
            self.handle.transfer(destination, to.journal.clone());
        }
    }
}

fn put(state: &mut PersistedState, id: WorkspaceId, recovery: &Recovery) -> Result<(), ProtoError> {
    state
        .workspaces
        .iter_mut()
        .find(|ws| ws.id == id)
        .ok_or_else(stale)?
        .recovery = recovery.clone();
    Ok(())
}

impl Registry {
    pub(crate) async fn move_pane(
        &self,
        source: WorkspaceId,
        pane: PaneId,
        revision: u64,
        destination: WorkspaceId,
        destination_revision: u64,
    ) -> Result<TaskLayout, ProtoError> {
        if source == destination {
            return Err(ProtoError::InvalidRequest(
                "Choose another workspace on this machine.".into(),
            ));
        }
        self.transfer(source, pane, revision, Some(destination))
            .await?
            .commit(self, destination, destination_revision, None)
            .await
    }

    pub(crate) async fn place_pane(
        &self,
        source: WorkspaceId,
        pane: PaneId,
        revision: u64,
        target: PaneDestination,
    ) -> Result<WorkspaceId, ProtoError> {
        match &target {
            PaneDestination::NewWorkspace { name } => {
                if !valid_label(name) {
                    return Err(ProtoError::InvalidRequest("Invalid workspace name.".into()));
                }
                let transfer = self.transfer(source, pane, revision, None).await?;
                let root = {
                    let workspaces = self.workspaces.read().await;
                    transfer.source(&workspaces)?.root_dir.clone()
                };
                let mut record = self
                    .prepare_workspace_record(name.clone(), root, Default::default(), true, None)
                    .await?;
                let id = record.id;
                arrange(&mut record.recovery, pane, &target)?;
                self.commit_with_transfer(
                    WorkspaceChange::Register(Box::new(record)),
                    Some(transfer),
                )
                .await?;
                Ok(id)
            }
            PaneDestination::Split {
                workspace_id,
                revision: expected,
                ..
            }
            | PaneDestination::NewTab {
                workspace_id,
                revision: expected,
                ..
            } => {
                self.transfer(source, pane, revision, Some(*workspace_id))
                    .await?
                    .commit(self, *workspace_id, *expected, Some(&target))
                    .await?;
                Ok(*workspace_id)
            }
        }
    }

    async fn transfer(
        &self,
        source: WorkspaceId,
        pane: PaneId,
        revision: u64,
        destination: Option<WorkspaceId>,
    ) -> Result<Transfer, ProtoError> {
        let mut guards = vec![];
        // Registration precedes lifecycle locks, which are always in UUID order.
        if destination.is_none() {
            guards.push(self.create_lock.clone().lock_owned().await);
        }
        if let Some(id) = destination.filter(|id| id.0 < source.0) {
            guards.push(self.lock_workspace_lifecycle(id).await?);
        }
        let lock = self.lock_workspace_lifecycle(source).await?;
        if let Some(id) = destination.filter(|id| id.0 > source.0) {
            guards.push(self.lock_workspace_lifecycle(id).await?);
        }
        let handle = self.get_pane(pane).await?;
        if handle.workspace_id() != source {
            return Err(stale());
        }
        let (board, lock) = self.board_under_lock(source, lock).await?;
        guards.push(lock);
        let automation = self.automation_status(source).await?;
        if !handle.movable_shell
            || self.helper_linked(source, pane)
            || board.participants.iter().any(|entry| entry.pane == pane)
            || automation
                .rules
                .iter()
                .any(|rule| rule.enabled && (rule.source == pane || rule.target == Some(pane)))
        {
            return Err(ProtoError::InvalidRequest("Only independent shells can move. Check assignments, team membership and automation.".into()));
        }
        let (summary, local) = handle.summary_with_cwd_origin().await?;
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            return Err(stale());
        }
        let cwd = summary
            .cwd
            .filter(|path| local && path.is_absolute() && path.to_str().is_some());
        Ok(Transfer {
            source,
            revision,
            handle,
            cwd,
            _guards: guards,
        })
    }
}

impl Transfer {
    async fn commit(
        self,
        registry: &Registry,
        destination: WorkspaceId,
        destination_revision: u64,
        target: Option<&PaneDestination>,
    ) -> Result<TaskLayout, ProtoError> {
        let pane = self.handle.id();
        let neighbor = if let Some(PaneDestination::Split { neighbor, .. }) = target {
            Some(registry.get_pane(*neighbor).await?)
        } else {
            None
        };
        let mut mode = registry.persist_lock.clone().lock_owned().await;
        let mut state = registry.persistence_snapshot().await;
        let mut workspaces = registry.workspaces.clone().write_owned().await;
        let from = self.source(&workspaces)?;
        let to = workspaces.get(&destination).ok_or_else(stale)?;
        if to.stopped
            || to.worktree_removed
            || to.recovery.tasks.revision != destination_revision
            || neighbor.is_some_and(|handle| {
                handle.workspace_id() != destination
                    || handle.exit_status().is_some()
                    || !to.pane_ids.contains(&handle.id())
            })
        {
            return Err(stale());
        }
        let mut outgoing = from.recovery.clone();
        let incoming = if self.source == destination {
            let name = outgoing.tasks.names.get(&pane.to_string()).cloned();
            outgoing.remap_task_membership(pane, None);
            if let Some(name) = name {
                outgoing.tasks.names.insert(pane.to_string(), name);
            }
            arrange(&mut outgoing, pane, target.ok_or_else(stale)?)?;
            outgoing.tasks.revision = self.revision.checked_add(1).ok_or_else(stale)?;
            None
        } else {
            if to.pane_ids.contains(&pane) || to.recovery.panes.iter().any(|p| p.id == pane) {
                return Err(stale());
            }
            from.check_publisher_capacity(pane, to)?;
            let mut incoming = to.recovery.clone();
            self.migrate(&mut outgoing, &mut incoming)?;
            if let Some(target) = target {
                arrange(&mut incoming, pane, target)?;
            }
            put(&mut state, destination, &incoming)?;
            Some(incoming)
        };
        put(&mut state, self.source, &outgoing)?;
        let store = registry.state_store.clone();
        let rejected = registry.snapshot_rejected.clone();
        let events = registry.event_tx.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(store) = store {
                write_snapshot(&store, &mut mode, &rejected, &state).map_err(|error| {
                    ProtoError::IoError(format!("Failed to save terminal move: {error}"))
                })?;
            }
            let layout = TaskLayout {
                tasks: outgoing.tasks.clone(),
                trees: outgoing.trees.clone(),
            };
            if let Some(incoming) = incoming {
                workspaces
                    .get_mut(&destination)
                    .expect("locked destination")
                    .recovery = incoming;
            }
            self.publish(&mut workspaces, outgoing, destination, &events);
            let _ = events.send(ServerEvent::WorkspaceMembershipChanged);
            Ok(layout)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("Moving shell failed: {error}")))?
    }
}
