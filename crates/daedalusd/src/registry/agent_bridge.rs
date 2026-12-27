use super::{PaneHandle, PaneRole, PaneStatus, ProtoError, Registry, WorkspaceId};
use crate::agent_bus::{Feed, PaneAvailability, TeamOp, TeamOpReply};
use crate::agent_nudge::{BriefLaunch, Nudges, PaneView, is_idle};
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::agent_bus::{ApprovalMode, Reply, Request};
use daedalus_proto::agent_plan::{self, Command};
use daedalus_proto::canonical_agent_preset;

impl Registry {
    /// Keep close, board updates and competing receipt merges behind the same
    /// guard until the private snapshot has been atomically replaced.
    pub(crate) async fn inbox_snapshot(
        &self,
        id: WorkspaceId,
    ) -> Result<
        (
            tokio::sync::OwnedMutexGuard<()>,
            crate::agent_bus::Store,
            Vec<crate::pane_actor::PaneCompletions>,
        ),
        ProtoError,
    > {
        let guard = self.lock_workspace_lifecycle(id).await?;
        let handles = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?;
            let panes = self.panes.read().await;
            workspace
                .pane_ids
                .iter()
                .filter_map(|id| panes.get(id).cloned())
                .collect::<Vec<_>>()
        };
        let mut panes = Vec::with_capacity(handles.len());
        for handle in handles {
            // A partial snapshot could incorrectly erase another viewer's read marks.
            panes.push(handle.completions().await?);
        }
        Ok((guard, self.agent_bus.clone(), panes))
    }

    pub(crate) async fn agent_bus(
        &self,
        id: WorkspaceId,
        request: Request,
    ) -> Result<Reply, ProtoError> {
        self.agent_bus_tracked(id, request)
            .await
            .map(|(reply, _)| reply)
    }

    pub(crate) async fn agent_bus_tracked(
        &self,
        id: WorkspaceId,
        request: Request,
    ) -> Result<(Reply, bool), ProtoError> {
        self.agent_bus_with_expected_mode(id, request, None).await
    }

    pub(super) async fn agent_bus_with_expected_mode(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
    ) -> Result<(Reply, bool), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        self.agent_bus_locked(id, request, expected_mode, lifecycle)
            .await
    }

    pub(super) async fn agent_bus_locked(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        lifecycle: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(Reply, bool), ProtoError> {
        let panes = if matches!(request, Request::Inbox { .. } | Request::Timeline { .. }) {
            // A close may have removed the workspace while this request waited for the guard.
            if !self.workspaces.read().await.contains_key(&id) {
                return Err(ProtoError::WorkspaceNotFound(id));
            }
            PaneAvailability::default()
        } else {
            self.agent_pane_availability(id).await?.0
        };
        let brief_pane = match &request {
            Request::Join {
                pane,
                deliver_brief: true,
                ..
            } if panes.online.contains(pane) => Some((
                *pane,
                self.get_pane(*pane).await?.launch_generation().await?,
            )),
            _ => None,
        };
        let reader = match &request {
            Request::ReadInbox { name } => Some(name.clone()),
            _ => None,
        };
        // The guard stays held until the nudger has noted this write, so a later write on the
        // same workspace (a claim after a dispatch, a read after a message) is noted after it.
        let (reply, committed, feed, lifecycle) = self
            .agent_bus
            .request(id, request, expected_mode, panes, lifecycle)
            .await?;
        self.with_nudges(|nudges| {
            if let Some(feed) = &feed {
                note(nudges, id, feed);
            }
            if let (Some(name), Reply::Inbox { messages, .. }) = (&reader, &reply) {
                nudges.inbox_read(id, name, messages.cursor);
            }
            if let (
                Some((pane, generation)),
                Reply::Updated {
                    joined_as: Some(name),
                    brief: Some(brief),
                    ..
                },
            ) = (brief_pane, &reply)
            {
                nudges.queue_brief(
                    id,
                    name,
                    pane,
                    brief.clone(),
                    BriefLaunch {
                        generation,
                        input: Default::default(),
                    },
                );
            }
        });
        drop(lifecycle);
        Ok((reply, committed))
    }

    pub(crate) async fn agent_plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
    ) -> Result<(agent_plan::Reply, bool), ProtoError> {
        let mut lifecycle = self.lock_workspace_lifecycle(id).await?;
        let (mut panes, exited) = self.agent_pane_availability(id).await?;
        if !exited.is_empty() {
            let (writers, guard) = self.agent_bus.tracked_writer_panes(id, lifecycle).await?;
            lifecycle = guard;
            for handle in exited {
                if writers.contains(&handle.id()) && handle.verify_stopped().await {
                    panes.stopped.insert(handle.id());
                }
            }
        }
        let claimant = match &command {
            Some((Command::Claim { assignee, .. }, _)) => Some(assignee.clone()),
            _ => None,
        };
        let (reply, changed, feed, lifecycle) =
            self.agent_bus.plan(id, command, panes, lifecycle).await?;
        if let Some(feed) = &feed {
            self.with_nudges(|nudges| {
                note(nudges, id, feed);
                if let Some(name) = &claimant {
                    nudges.task_claimed(id, name);
                }
            });
        }
        drop(lifecycle);
        Ok((reply, changed))
    }

    /// Changes the team record of workspace `id` and lets the nudger see what it recorded.
    pub(crate) async fn agent_team_op(
        &self,
        id: WorkspaceId,
        op: TeamOp,
    ) -> Result<TeamOpReply, ProtoError> {
        #[cfg(test)]
        {
            let mut fault = self
                .team_op_fault
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fault.is_some_and(|matches| matches(&op)) {
                *fault = None;
                return Err(ProtoError::IoError("Injected team op failure".into()));
            }
        }
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let (panes, _) = self.agent_pane_availability(id).await?;
        let (reply, feed, lifecycle) = self.agent_bus.team(id, op, panes, lifecycle).await?;
        if let Some(feed) = &feed {
            self.with_nudges(|nudges| note(nudges, id, feed));
        }
        drop(lifecycle);
        Ok(reply)
    }

    pub(crate) fn with_nudges<T>(&self, apply: impl FnOnce(&mut Nudges) -> T) -> T {
        let mut nudges = self
            .agent_nudges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply(&mut nudges)
    }

    /// The online pane `name` holds in workspace `id` right now, and how it looks.
    pub(crate) async fn agent_nudge_target(
        &self,
        id: WorkspaceId,
        name: &str,
    ) -> Result<Option<(PaneHandle, PaneView)>, ProtoError> {
        Ok(self
            .lock_agent_nudge_target(id, name)
            .await?
            .map(|(handle, view, _)| (handle, view)))
    }

    /// Keep a leave, rejoin or pane move from racing the bounded PTY write.
    /// Drop this guard before waiting for a program's paste delay.
    pub(crate) async fn lock_agent_nudge_target(
        &self,
        id: WorkspaceId,
        name: &str,
    ) -> Result<Option<(PaneHandle, PaneView, tokio::sync::OwnedMutexGuard<()>)>, ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let (panes, _) = self.agent_pane_availability(id).await?;
        let (Reply::Board(board), _, _, lifecycle) = self
            .agent_bus
            .request(id, Request::Board, None, panes, lifecycle)
            .await?
        else {
            return Err(ProtoError::Internal("Expected an agent board".into()));
        };
        let Some(member) = board
            .participants
            .iter()
            .find(|member| member.name == name && member.online)
        else {
            return Ok(None);
        };
        let Some(handle) = self.panes.read().await.get(&member.pane).cloned() else {
            return Ok(None);
        };
        if handle.workspace_id() != id || handle.role() != PaneRole::Agent {
            return Ok(None);
        }
        let Ok(activity) = handle.activity().await else {
            return Ok(None);
        };
        let Ok(summary) = handle.summary().await else {
            return Ok(None);
        };
        let view = PaneView {
            generation: handle.launch_generation().await?,
            generic: summary.launch_preset.as_deref() == Some("generic"),
            program: summary.program_status.map(|s| s.state),
            last_output: activity.last_output,
            pane: member.pane,
            idle: is_idle(activity.agent_state)
                && summary
                    .program_status
                    .is_none_or(|p| p.state != daedalus_proto::ProgramState::Blocked),
            last_input: activity.last_input,
            nudges: member.nudges,
            client_known: agent_client(summary.launch_preset.as_deref()).is_some(),
        };
        Ok(Some((handle, view, lifecycle)))
    }

    /// Puts "Brief not delivered" on the timeline, so the board can offer the text to copy.
    pub(crate) async fn agent_brief_undelivered(
        &self,
        id: WorkspaceId,
        name: String,
        brief: String,
    ) -> Result<(), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        if !self.workspaces.read().await.contains_key(&id) {
            return Err(ProtoError::WorkspaceNotFound(id));
        }
        self.agent_bus
            .note_brief_undelivered(id, name, brief, lifecycle)
            .await
    }

    pub(super) async fn agent_pane_availability(
        &self,
        id: WorkspaceId,
    ) -> Result<(PaneAvailability, Vec<PaneHandle>), ProtoError> {
        let handles = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?;
            let panes = self.panes.read().await;
            workspace
                .pane_ids
                .iter()
                .filter_map(|pane| panes.get(pane))
                .filter(|pane| pane.role() == PaneRole::Agent)
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut panes = PaneAvailability::default();
        let mut exited = Vec::new();
        for handle in handles {
            panes.present.insert(handle.id());
            if let Ok(activity) = handle.activity().await {
                if let Some(wall_ms) = activity.last_output_wall_ms {
                    panes.last_output.insert(handle.id(), wall_ms);
                }
                if let Some(state) = activity.agent_state {
                    panes.states.insert(handle.id(), state);
                }
                if let Some(line) = activity.last_line {
                    panes.last_lines.insert(handle.id(), line);
                }
            }
            if let Ok(pane) = handle.summary().await {
                if let Some(client) = agent_client(pane.launch_preset.as_deref()) {
                    panes.presets.insert(pane.id, client.to_owned());
                }
                match pane.status {
                    PaneStatus::Exited { .. } => {
                        exited.push(handle);
                    }
                    _ => {
                        panes.online.insert(pane.id);
                    }
                }
            }
        }
        Ok((panes, exited))
    }

    pub(super) async fn stop_workspace_pane(&self, pane: &super::PaneHandle) -> bool {
        let id = pane.workspace_id();
        let stopped = pane.close_confirmed().await;
        if stopped
            && pane.role() == PaneRole::Agent
            && let Err(error) = self.agent_bus.note_pane_stopped(id, pane.id()).await
        {
            tracing::warn!(workspace = %id, pane = %pane.id(), %error, "Could not save stopped agent pane");
        }
        stopped
    }
}

/// The agent client (`claude`, `codex`, `agy`) a pane was launched as, never `shell`.
pub(super) fn agent_client(launch_preset: Option<&str>) -> Option<&'static str> {
    launch_preset
        .and_then(canonical_agent_preset)
        .filter(|preset| *preset != DefaultAgent::Shell.id())
}

fn note(nudges: &mut Nudges, id: WorkspaceId, feed: &Feed) {
    nudges.note(id, &feed.events, &feed.board, feed.lead.as_deref());
}
