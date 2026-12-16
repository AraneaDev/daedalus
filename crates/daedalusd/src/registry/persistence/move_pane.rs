use super::{Registry, write_snapshot};
use daedalus_proto::{
    PaneId, PaneStatus, ProtoError, ServerEvent, WorkspaceId, task_tree::TaskLayout,
};

fn stale() -> ProtoError {
    ProtoError::InvalidRequest(
        "The workspace or terminal changed. Refresh both workspaces and try again.".into(),
    )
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
        // Opposite moves take the same two lifecycle locks in UUID order.
        let (first, second) = if source.0 < destination.0 {
            (source, destination)
        } else {
            (destination, source)
        };
        let first_lock = self.lock_workspace_lifecycle(first).await?;
        let second_lock = self.lock_workspace_lifecycle(second).await?;
        let (source_lock, destination_lock) = if source == first {
            (first_lock, second_lock)
        } else {
            (second_lock, first_lock)
        };
        let handle = self.get_pane(pane).await?;
        if handle.workspace_id() != source {
            return Err(stale());
        }
        let (board, source_lock) = self.board_under_lock(source, source_lock).await?;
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

        let mut mode = self.persist_lock.clone().lock_owned().await;
        let mut state = self.persistence_snapshot().await;
        let mut workspaces = self.workspaces.clone().write_owned().await;
        let from = workspaces.get(&source).ok_or_else(stale)?;
        let to = workspaces.get(&destination).ok_or_else(stale)?;
        if from.stopped
            || to.stopped
            || from.worktree_removed
            || to.worktree_removed
            || !from.pane_ids.contains(&pane)
            || to.pane_ids.contains(&pane)
            || to.recovery.panes.iter().any(|p| p.id == pane)
            || from.recovery.tasks.revision != revision
            || to.recovery.tasks.revision != destination_revision
        {
            return Err(stale());
        }
        let (summary, local) = handle.summary_with_cwd_origin().await?;
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            return Err(stale());
        }
        let mut outgoing = from.recovery.clone();
        let mut incoming = to.recovery.clone();
        let mut saved = outgoing
            .panes
            .iter()
            .find(|p| p.id == pane)
            .cloned()
            .ok_or_else(stale)?;
        if let Some(cwd) = summary
            .cwd
            .filter(|path| local && path.is_absolute() && path.to_str().is_some())
        {
            saved.cwd = cwd;
        }
        // Recovery samples the whole live screen, including pre-move output.
        // Keep this PTY excluded until relaunch if either side opted out.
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
            incoming
                .records
                .labels
                .insert(pane.to_string(), labels.clone());
            incoming.records.revision =
                incoming.records.revision.checked_add(1).ok_or_else(stale)?;
        }
        // A moved terminal arrives visible in the unassigned workspace view.
        outgoing.remove(pane);
        outgoing.tasks.revision = revision.checked_add(1).ok_or_else(stale)?;
        incoming.tasks.revision = destination_revision.checked_add(1).ok_or_else(stale)?;
        for (id, recovery) in [(source, &outgoing), (destination, &incoming)] {
            state
                .workspaces
                .iter_mut()
                .find(|ws| ws.id == id)
                .ok_or_else(stale)?
                .recovery = recovery.clone();
        }
        let store = self.state_store.clone();
        let rejected = self.snapshot_rejected.clone();
        let events = self.event_tx.clone();
        tokio::task::spawn_blocking(move || {
            // Complete the commit even when the requesting connection disappears.
            let _guards = (source_lock, destination_lock);
            if let Some(store) = store {
                write_snapshot(&store, &mut mode, &rejected, &state).map_err(|error| {
                    ProtoError::IoError(format!("Failed to save terminal move: {error}"))
                })?;
            }
            let layout = TaskLayout {
                tasks: outgoing.tasks.clone(),
                trees: outgoing.trees.clone(),
            };
            let from = workspaces.get_mut(&source).expect("locked source");
            from.pane_ids.retain(|id| *id != pane);
            from.recovery = outgoing;
            let to = workspaces
                .get_mut(&destination)
                .expect("locked destination");
            to.pane_ids.push(pane);
            to.recovery = incoming;
            handle.transfer(destination, to.journal.clone());
            let _ = events.send(ServerEvent::WorkspaceMembershipChanged);
            Ok(layout)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("Moving shell failed: {error}")))?
    }
}
