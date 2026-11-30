use super::{PaneRole, PaneStatus, ProtoError, Registry, WorkspaceId};
use crate::agent_bus::PaneAvailability;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{ApprovalMode, Reply, Request};
use daedalus_proto::agent_plan::{self, Command};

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
        let panes = self.agent_pane_availability(id, false).await?;
        self.agent_bus
            .request(id, request, expected_mode, panes.online, lifecycle)
            .await
    }

    pub(crate) async fn agent_plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
    ) -> Result<(agent_plan::Reply, bool), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let panes = self.agent_pane_availability(id, true).await?;
        self.agent_bus.plan(id, command, panes, lifecycle).await
    }

    async fn agent_pane_availability(
        &self,
        id: WorkspaceId,
        verify_exits: bool,
    ) -> Result<PaneAvailability, ProtoError> {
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
        for handle in handles {
            panes.present.insert(handle.id());
            if let Ok(pane) = handle.summary().await {
                match pane.status {
                    PaneStatus::Exited { .. } => {
                        if verify_exits && handle.verify_stopped().await {
                            panes.stopped.insert(pane.id);
                        }
                    }
                    _ => {
                        panes.online.insert(pane.id);
                    }
                }
            }
        }
        Ok(panes)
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
