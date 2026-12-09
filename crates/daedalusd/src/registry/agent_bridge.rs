use super::{PaneHandle, PaneRole, PaneStatus, ProtoError, Registry, WorkspaceId};
use crate::agent_bus::PaneAvailability;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::agent_bus::{ApprovalMode, Reply, Request};
use daedalus_proto::agent_plan::{self, Command};
use daedalus_proto::canonical_agent_preset;

impl Registry {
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
        let panes = if matches!(request, Request::Inbox { .. } | Request::Timeline { .. }) {
            // A close may have removed the workspace while this request waited for the guard.
            if !self.workspaces.read().await.contains_key(&id) {
                return Err(ProtoError::WorkspaceNotFound(id));
            }
            PaneAvailability::default()
        } else {
            self.agent_pane_availability(id).await?.0
        };
        self.agent_bus
            .request(id, request, expected_mode, panes, lifecycle)
            .await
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
        self.agent_bus.plan(id, command, panes, lifecycle).await
    }

    async fn agent_pane_availability(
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
            if let Ok(activity) = handle.activity().await
                && let Some(wall_ms) = activity.last_output_wall_ms
            {
                panes.last_output.insert(handle.id(), wall_ms);
            }
            if let Ok(pane) = handle.summary().await {
                if let Some(client) = pane
                    .launch_preset
                    .as_deref()
                    .and_then(canonical_agent_preset)
                    .filter(|preset| *preset != DefaultAgent::Shell.id())
                {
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

    pub(super) async fn stop_workspace_pane(&self, pane: &super::PaneHandle) {
        let id = pane.workspace_id();
        if pane.close_confirmed().await
            && pane.role() == PaneRole::Agent
            && let Err(error) = self.agent_bus.note_pane_stopped(id, pane.id()).await
        {
            tracing::warn!(workspace = %id, pane = %pane.id(), %error, "Could not save stopped agent pane");
        }
    }
}
