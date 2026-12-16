use super::{Registry, WorkspaceRecord};
use crate::event_broadcast::EventPublisher;
use daedalus_proto::StatusPublisher;
use daedalus_proto::{
    AgentState, ExternalStatus, PaneId, PaneRole, ProtoError, ServerEvent, StatusLevel, WorkspaceId,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::time::{Duration, Instant};

const MAX_EXTERNAL_STATUSES: usize = 16;

impl Registry {
    #[cfg(test)]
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
            let pane = self.get_pane(pid).await?;
            if pane.workspace_id() != workspace_id {
                return Err(ProtoError::InvalidRequest(
                    "Terminal moved to another workspace.".into(),
                ));
            }
            let changed = pane.set_agent_state_tracked(state).await?;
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

    #[cfg(test)]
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
            pane_id: None,
            sequence: None,
            source,
            level,
            label,
            detail,
            updated_at_ms: timestamp_ms(),
        };
        let (content_changed, changed) =
            if let Some(pos) = workspace.external_statuses.iter().position(|existing| {
                existing.sequence.is_none() && existing.source == status.source
            }) {
                let previous = workspace.external_statuses.remove(pos);
                (
                    previous.level != status.level
                        || previous.label != status.label
                        || previous.detail != status.detail,
                    previous != status || pos != workspace.external_statuses.len(),
                )
            } else {
                let mut legacy = workspace
                    .external_statuses
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.sequence.is_none());
                if let Some((oldest, _)) = legacy.next()
                    && legacy.count() >= MAX_EXTERNAL_STATUSES - 1
                {
                    workspace.external_statuses.remove(oldest);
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
            if existing.sequence.is_none()
                && source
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
                    pane_id: None,
                    sequence: None,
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

// Retain cleared sequences until the pane or workspace goes away. Refuse new
// sources at capacity so eviction can never make a replay valid.
const MAX_PUBLISHERS: usize = 128;

pub(super) type PublisherKey = (Option<PaneId>, String);

pub(super) struct PublisherState {
    token: String,
    sequence: u64,
    expiry: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for PublisherState {
    fn drop(&mut self) {
        if let Some(task) = &self.expiry {
            task.abort();
        }
    }
}

impl WorkspaceRecord {
    fn clear_scoped(
        &mut self,
        pane_id: Option<PaneId>,
        source: &str,
        sequence: u64,
        events: &EventPublisher,
    ) {
        self.external_statuses
            .retain(|s| !(s.sequence.is_some() && s.pane_id == pane_id && s.source == source));
        self.journal
            .record(daedalus_proto::ActivityKind::ExternalCleared);
        events.send(ServerEvent::ExternalStatusUpdated {
            workspace_id: self.id,
            status: ExternalStatus {
                source: source.into(),
                pane_id,
                sequence: Some(sequence),
                level: StatusLevel::Info,
                label: String::new(),
                detail: None,
                updated_at_ms: timestamp_ms(),
            },
        });
    }

    pub(super) fn check_publisher_capacity(
        &self,
        pane: PaneId,
        destination: &Self,
    ) -> Result<(), ProtoError> {
        let moving = self
            .status_publishers
            .keys()
            .filter(|(id, _)| *id == Some(pane))
            .count();
        if destination.status_publishers.len() + moving > MAX_PUBLISHERS {
            return Err(ProtoError::InvalidRequest(
                "Moving this terminal would exceed the destination's status publisher limit."
                    .into(),
            ));
        }
        Ok(())
    }

    // Reports belong to the old workspace, but a live pane keeps its publisher
    // credentials and sequence history even for cleared and expired reports.
    pub(super) fn take_pane_publishers(
        &mut self,
        pane: PaneId,
    ) -> Vec<(PublisherKey, PublisherState)> {
        self.status_publishers
            .extract_if(|(id, _), _| *id == Some(pane))
            .map(|(key, mut state)| {
                if let Some(task) = state.expiry.take() {
                    task.abort();
                }
                (key, state)
            })
            .collect()
    }

    pub(super) fn remove_pane_statuses(&mut self, pane: PaneId, events: &EventPublisher) {
        self.status_publishers
            .retain(|(id, _), _| *id != Some(pane));
        while let Some(s) = self
            .external_statuses
            .iter()
            .find(|s| s.pane_id == Some(pane))
        {
            let source = s.source.clone();
            self.clear_scoped(
                Some(pane),
                &source,
                s.sequence.expect("pane status has sequence"),
                events,
            );
        }
    }
}

impl Registry {
    pub(crate) async fn update_scoped_status(
        &self,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        publisher: StatusPublisher,
        content: Option<(StatusLevel, String, Option<String>)>,
    ) -> Result<WorkspaceId, ProtoError> {
        let StatusPublisher {
            pane_id,
            source_token,
            sequence,
            ttl_ms,
        } = publisher;
        if source.trim().is_empty()
            || source.len() > 256
            || source_token.trim().is_empty()
            || source_token.len() > 256
            || sequence == 0
            || ttl_ms.is_some_and(|ms| !(1..=86_400_000).contains(&ms) || content.is_none())
            || content
                .as_ref()
                .is_some_and(|(_, label, _)| label.trim().is_empty())
        {
            return Err(ProtoError::InvalidRequest(
                "Invalid status source, token, sequence, label or lifetime.".into(),
            ));
        }
        let workspace_id = if let Some(pane) = pane_id {
            if workspace_id.is_some() || root_dir.is_some() {
                return Err(ProtoError::InvalidRequest(
                    "Choose either a terminal or a workspace.".into(),
                ));
            }
            Some(self.get_pane(pane).await?.workspace_id())
        } else {
            workspace_id
        };
        let canonical = Self::canonicalize_target(workspace_id, root_dir.as_deref()).await;
        let mut workspaces = self.workspaces.write().await;
        let id = Self::resolve_workspace_in_map(
            &workspaces,
            workspace_id,
            root_dir.as_deref(),
            canonical.as_deref(),
        )?;
        let ws = workspaces
            .get_mut(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        if let Some(pane) = pane_id
            && !ws.pane_ids.contains(&pane)
        {
            return Err(ProtoError::PaneNotFound(pane));
        }

        let key = (pane_id, source.clone());
        if let Some(previous) = ws.status_publishers.get(&key) {
            if previous.token != source_token || sequence <= previous.sequence {
                return Err(ProtoError::InvalidRequest(
                    "Status token mismatch or stale sequence.".into(),
                ));
            }
        } else if content.is_none() || ws.status_publishers.len() >= MAX_PUBLISHERS {
            return Err(ProtoError::InvalidRequest(
                "Unknown status source or publisher limit reached.".into(),
            ));
        }

        if let Some((level, label, detail)) = content {
            let status = ExternalStatus {
                source,
                pane_id,
                sequence: Some(sequence),
                level,
                label,
                detail,
                updated_at_ms: timestamp_ms(),
            };
            let changed = if let Some(index) = ws.external_statuses.iter().position(|s| {
                s.sequence.is_some() && s.pane_id == pane_id && s.source == status.source
            }) {
                let old = ws.external_statuses.remove(index);
                old.level != level || old.label != status.label || old.detail != status.detail
            } else {
                if ws
                    .external_statuses
                    .iter()
                    .filter(|s| s.sequence.is_some())
                    .count()
                    >= MAX_EXTERNAL_STATUSES
                {
                    return Err(ProtoError::InvalidRequest(
                        "Too many active scoped statuses.".into(),
                    ));
                }
                true
            };
            if changed {
                ws.journal
                    .record(daedalus_proto::ActivityKind::External { level });
            }
            ws.external_statuses.push(status.clone());
            self.event_tx.send(ServerEvent::ExternalStatusUpdated {
                workspace_id: id,
                status,
            });
        } else {
            ws.clear_scoped(pane_id, &source, sequence, &self.event_tx);
        }

        let expiry = ttl_ms.map(|ms| {
            let deadline = Instant::now() + Duration::from_millis(ms);
            let workspaces = Arc::downgrade(&self.workspaces);
            let events = self.event_tx.clone();
            let key = key.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(deadline).await;
                let Some(workspaces) = workspaces.upgrade() else {
                    return;
                };
                let mut workspaces = workspaces.write().await;
                if let Some(ws) = workspaces.get_mut(&id)
                    && ws
                        .status_publishers
                        .get(&key)
                        .is_some_and(|state| state.sequence == sequence)
                {
                    ws.clear_scoped(pane_id, &key.1, sequence, &events);
                }
            })
        });
        ws.status_publishers.insert(
            key,
            PublisherState {
                token: source_token,
                sequence,
                expiry,
            },
        );
        Ok(id)
    }
}
