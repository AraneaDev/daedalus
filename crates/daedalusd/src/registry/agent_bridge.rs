use super::{PaneRole, PaneStatus, ProtoError, Registry, WorkspaceId};
use daedalus_proto::agent_bus::{Reply, Request};
use std::collections::HashSet;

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
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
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
        let mut online = HashSet::new();
        for handle in handles {
            if let Ok(pane) = handle.summary().await
                && !matches!(pane.status, PaneStatus::Exited { .. })
            {
                online.insert(pane.id);
            }
        }
        self.agent_bus.request(id, request, online, lifecycle).await
    }
}
