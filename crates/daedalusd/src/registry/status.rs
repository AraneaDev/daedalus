use super::Registry;
use daedalus_proto::{
    AgentState, ExternalStatus, PaneId, PaneRole, ProtoError, ServerEvent, StatusLevel, WorkspaceId,
};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_EXTERNAL_STATUSES: usize = 16;

impl Registry {
    pub async fn set_agent_state(
        &self,
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        state: AgentState,
    ) -> Result<(), ProtoError> {
        self.set_agent_state_tracked(pane_id, workspace_id, root_dir, state)
            .await
            .map(|_| ())
    }

    pub(crate) async fn set_agent_state_tracked(
        &self,
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        state: AgentState,
    ) -> Result<(WorkspaceId, bool), ProtoError> {
        if let Some(pid) = pane_id {
            let workspace_id = self.get_pane(pid).await?.workspace_id();
            let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
            let changed = self
                .get_pane(pid)
                .await?
                .set_agent_state_tracked(state)
                .await?;
            return Ok((workspace_id, changed));
        }
        if workspace_id.is_none() && root_dir.is_none() {
            return Err(ProtoError::InvalidRequest(
                "one of pane_id, workspace_id, or root_dir must be provided".to_string(),
            ));
        }
        let canonical_target = Self::canonicalize_target(workspace_id, root_dir.as_deref()).await;
        let workspace_id = {
            let workspaces = self.workspaces.read().await;
            Self::resolve_workspace_in_map(
                &workspaces,
                workspace_id,
                root_dir.as_deref(),
                canonical_target.as_deref(),
            )?
        };
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let agents: Vec<_> = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            workspace
                .pane_ids
                .iter()
                .filter_map(|id| panes.get(id))
                .filter(|handle| handle.role() == PaneRole::Agent)
                .cloned()
                .collect()
        };
        for handle in agents {
            match handle.set_live_agent_state(state).await {
                Ok(Some(changed)) => return Ok((workspace_id, changed)),
                Ok(None) | Err(ProtoError::PaneNotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Err(ProtoError::InvalidRequest(format!(
            "workspace {workspace_id} has no live agent pane"
        )))
    }

    pub async fn publish_external_status(
        &self,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        level: StatusLevel,
        label: String,
        detail: Option<String>,
    ) -> Result<ExternalStatus, ProtoError> {
        self.publish_external_status_tracked(workspace_id, root_dir, source, level, label, detail)
            .await
            .map(|(status, _, _)| status)
    }

    pub(crate) async fn publish_external_status_tracked(
        &self,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        level: StatusLevel,
        label: String,
        detail: Option<String>,
    ) -> Result<(ExternalStatus, WorkspaceId, bool), ProtoError> {
        if source.trim().is_empty() {
            return Err(ProtoError::InvalidRequest(
                "external status source cannot be empty".to_string(),
            ));
        }
        if label.trim().is_empty() {
            return Err(ProtoError::InvalidRequest(
                "external status label cannot be empty".to_string(),
            ));
        }
        if workspace_id.is_none() && root_dir.is_none() {
            return Err(ProtoError::InvalidRequest(
                "either workspace_id or root_dir must be provided".to_string(),
            ));
        }

        let canonical_target = Self::canonicalize_target(workspace_id, root_dir.as_deref()).await;

        let mut workspaces = self.workspaces.write().await;
        let resolved_id = Self::resolve_workspace_in_map(
            &workspaces,
            workspace_id,
            root_dir.as_deref(),
            canonical_target.as_deref(),
        )?;
        let workspace = workspaces
            .get_mut(&resolved_id)
            .ok_or(ProtoError::WorkspaceNotFound(resolved_id))?;
        let status = ExternalStatus {
            source,
            level,
            label,
            detail,
            updated_at_ms: timestamp_ms(),
        };
        let (content_changed, changed) = if let Some(pos) = workspace
            .external_statuses
            .iter()
            .position(|existing| existing.source == status.source)
        {
            let previous = workspace.external_statuses.remove(pos);
            (
                previous.level != status.level
                    || previous.label != status.label
                    || previous.detail != status.detail,
                previous != status || pos != workspace.external_statuses.len(),
            )
        } else {
            if workspace.external_statuses.len() >= MAX_EXTERNAL_STATUSES {
                workspace.external_statuses.remove(0);
            }
            (true, true)
        };
        if content_changed {
            workspace
                .journal
                .record(daedalus_proto::ActivityKind::External {
                    level: status.level,
                });
        }
        workspace.external_statuses.push(status.clone());
        if changed {
            let _ = self.event_tx.send(ServerEvent::ExternalStatusUpdated {
                workspace_id: resolved_id,
                status: status.clone(),
            });
        }
        Ok((status, resolved_id, changed))
    }

    pub async fn clear_external_status(
        &self,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
    ) -> Result<(), ProtoError> {
        self.clear_external_status_tracked(workspace_id, root_dir, Some(source))
            .await
            .map(|_| ())
    }

    pub(crate) async fn clear_external_status_tracked(
        &self,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: Option<String>,
    ) -> Result<(WorkspaceId, bool), ProtoError> {
        if source
            .as_ref()
            .is_some_and(|source| source.trim().is_empty())
        {
            return Err(ProtoError::InvalidRequest(
                "external status source cannot be empty".to_string(),
            ));
        }
        if workspace_id.is_none() && root_dir.is_none() {
            return Err(ProtoError::InvalidRequest(
                "either workspace_id or root_dir must be provided".to_string(),
            ));
        }

        let canonical_target = Self::canonicalize_target(workspace_id, root_dir.as_deref()).await;
        let mut workspaces = self.workspaces.write().await;
        let target_id = Self::resolve_workspace_in_map(
            &workspaces,
            workspace_id,
            root_dir.as_deref(),
            canonical_target.as_deref(),
        )?;
        let workspace = workspaces
            .get_mut(&target_id)
            .ok_or(ProtoError::WorkspaceNotFound(target_id))?;
        let mut cleared = Vec::new();
        workspace.external_statuses.retain(|existing| {
            if source
                .as_ref()
                .is_none_or(|source| source == &existing.source)
            {
                cleared.push(existing.source.clone());
                false
            } else {
                true
            }
        });
        if cleared.is_empty() {
            return Ok((target_id, false));
        }
        workspace
            .journal
            .record(daedalus_proto::ActivityKind::ExternalCleared);
        let updated_at_ms = timestamp_ms();
        for source in cleared {
            let _ = self.event_tx.send(ServerEvent::ExternalStatusUpdated {
                workspace_id: target_id,
                status: ExternalStatus {
                    source,
                    level: StatusLevel::Info,
                    label: String::new(),
                    detail: None,
                    updated_at_ms,
                },
            });
        }
        Ok((target_id, true))
    }
}

fn timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
