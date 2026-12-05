use super::{Registry, WorkspaceRecord};
use crate::pane_actor::PaneHandle;
use crate::runtime_monitor::{ActiveMonitorTarget, ComposeObservation, WorkspaceMonitorTarget};
use daedalus_proto::{
    ContainerHealth, GitWorkspaceStatus, PortMapping, PortSource, ServerEvent, WorkspaceId,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

struct RuntimeObservation {
    bound_ports: Vec<PortMapping>,
    containers: Vec<ContainerHealth>,
    git_status: Option<GitWorkspaceStatus>,
    git_branch: Option<String>,
}

impl Registry {
    #[cfg(test)]
    pub async fn monitor_targets(&self) -> Vec<WorkspaceMonitorTarget> {
        self.monitor_targets_with_roots()
            .await
            .into_iter()
            .map(|target| target.snapshot)
            .collect()
    }

    pub(crate) async fn monitor_targets_with_roots(&self) -> Vec<ActiveMonitorTarget> {
        let ws_map = self.workspaces.read().await;
        let pane_map = self.panes.read().await;
        ws_map
            .values()
            .map(|ws| {
                let monitor_roots: Vec<_> = ws
                    .pane_ids
                    .iter()
                    .filter_map(|pid| pane_map.get(pid))
                    .filter_map(PaneHandle::monitor_root)
                    .collect();
                let root_pids = monitor_roots
                    .iter()
                    .filter_map(|root| root.live_pid())
                    .collect();
                ActiveMonitorTarget {
                    snapshot: WorkspaceMonitorTarget {
                        workspace_id: ws.id,
                        root_dir: ws.root_dir.clone(),
                        compose_project_name: ws.compose_project_name.clone(),
                        root_pids,
                    },
                    monitor_roots,
                }
            })
            .collect()
    }

    pub(crate) async fn git_monitor_targets(&self) -> HashMap<WorkspaceId, PathBuf> {
        self.workspaces
            .read()
            .await
            .values()
            .map(|workspace| (workspace.id, workspace.root_dir.clone()))
            .collect()
    }

    pub(crate) async fn update_local_ports(
        &self,
        workspace_id: WorkspaceId,
        local_ports: Vec<PortMapping>,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            let mut bound_ports: Vec<_> = ws
                .bound_ports
                .iter()
                .filter(|port| port.source == PortSource::Docker)
                .cloned()
                .collect();
            bound_ports.extend(local_ports);
            Some(RuntimeObservation {
                bound_ports,
                containers: ws.containers.clone(),
                git_status: ws.git_status,
                git_branch: ws.git_branch.clone(),
            })
        })
        .await
    }

    pub(crate) async fn update_git_observation(
        &self,
        workspace_id: WorkspaceId,
        root: &Path,
        (git_status, git_branch): crate::runtime_monitor::GitSample,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            (ws.root_dir == root).then(|| RuntimeObservation {
                bound_ports: ws.bound_ports.clone(),
                containers: ws.containers.clone(),
                git_status,
                git_branch,
            })
        })
        .await
    }

    pub(crate) async fn compose_monitor_targets(&self) -> HashMap<WorkspaceId, String> {
        self.workspaces
            .read()
            .await
            .values()
            .filter_map(|workspace| Some((workspace.id, workspace.compose_project_name.clone()?)))
            .collect()
    }

    #[cfg(test)]
    pub async fn update_workspace_runtime(
        &self,
        workspace_id: WorkspaceId,
        bound_ports: Vec<PortMapping>,
        containers: Vec<ContainerHealth>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) -> bool {
        self.update_runtime_observations(
            workspace_id,
            Some((containers, bound_ports)),
            Vec::new(),
            git_status,
            git_branch,
        )
        .await
    }

    /// An unavailable Docker sample retains the last Docker observations. The
    /// local sample is independent and replaces the last local ports.
    #[cfg(test)]
    pub(crate) async fn update_runtime_observations(
        &self,
        workspace_id: WorkspaceId,
        compose: Option<ComposeObservation>,
        local_ports: Vec<PortMapping>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            let (containers, mut bound_ports) = compose.unwrap_or_else(|| {
                let docker_ports = ws
                    .bound_ports
                    .iter()
                    .filter(|port| port.source == PortSource::Docker)
                    .cloned()
                    .collect();
                (ws.containers.clone(), docker_ports)
            });
            bound_ports.extend(local_ports);
            Some(RuntimeObservation {
                bound_ports,
                containers,
                git_status,
                git_branch,
            })
        })
        .await
    }

    /// Merge a completed Compose poll with the latest local sample if its
    /// workspace still owns the project that was queried.
    pub(crate) async fn update_compose_observation(
        &self,
        workspace_id: WorkspaceId,
        project: &str,
        (containers, mut bound_ports): ComposeObservation,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            if ws.compose_project_name.as_deref() != Some(project) {
                return None;
            }
            bound_ports.extend(
                ws.bound_ports
                    .iter()
                    .filter(|port| port.source != PortSource::Docker)
                    .cloned(),
            );
            Some(RuntimeObservation {
                bound_ports,
                containers,
                git_status: ws.git_status,
                git_branch: ws.git_branch.clone(),
            })
        })
        .await
    }

    async fn apply_runtime_observation(
        &self,
        workspace_id: WorkspaceId,
        observe: impl FnOnce(&WorkspaceRecord) -> Option<RuntimeObservation>,
    ) -> bool {
        let mut ws_map = self.workspaces.write().await;
        let Some(ws) = ws_map.get_mut(&workspace_id) else {
            return false;
        };
        let Some(RuntimeObservation {
            bound_ports,
            containers,
            git_status,
            git_branch,
        }) = observe(ws)
        else {
            return false;
        };
        if ws.bound_ports == bound_ports
            && ws.containers == containers
            && ws.git_status == git_status
            && ws.git_branch == git_branch
        {
            return false;
        }

        // Publish in merge order so a delayed local or Docker event cannot
        // overwrite a more recent snapshot in subscribed clients.
        let mut action_log = self.action_log.lock().await;
        use daedalus_proto::ActivityKind;
        if ws.bound_ports != bound_ports {
            ws.journal.record(ActivityKind::Ports {
                bound: bound_ports.len(),
            });
        }
        if ws.containers != containers {
            ws.journal.record(ActivityKind::Containers {
                total: containers.len(),
                unhealthy: containers
                    .iter()
                    .filter(|c| c.health.as_deref() == Some("unhealthy"))
                    .count(),
            });
        }
        if ws.git_status != git_status || ws.git_branch != git_branch {
            ws.journal.record(ActivityKind::Git);
        }
        ws.bound_ports = bound_ports.clone();
        ws.containers = containers.clone();
        ws.git_status = git_status;
        ws.git_branch = git_branch.clone();
        action_log.record_runtime_update(workspace_id);
        let _ = self.event_tx.send(ServerEvent::WorkspaceRuntimeUpdated {
            workspace_id,
            bound_ports,
            containers,
            git_status,
            git_branch,
        });
        true
    }
}
