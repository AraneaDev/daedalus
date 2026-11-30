mod docker;
mod local_ports;

pub use crate::process::inventory::{
    descendant_pids_including_roots as collect_descendant_pids, parse_ps_pid_comm_table,
};
pub use docker::{connect_docker_client, discover_docker_socket_candidates, poll_workspace_docker};
pub use local_ports::{
    discover_local_ports_for_roots, parse_lsof_listen_output, parse_proc_net_tcp,
    parse_windows_netstat_output,
};

use crate::process::monitor_root::MonitorRoot;
use crate::registry::Registry;
use crate::worktree;
use bollard::Docker;
use daedalus_proto::{ContainerHealth, GitWorkspaceStatus, PortMapping, WorkspaceId};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::debug;

const RUNTIME_POLL_INTERVAL: Duration = Duration::from_secs(3);
const DOCKER_POLL_TIMEOUT: Duration = Duration::from_secs(2);

/// Snapshot of a workspace's runtime monitoring inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMonitorTarget {
    pub workspace_id: WorkspaceId,
    pub root_dir: PathBuf,
    pub compose_project_name: Option<String>,
    pub root_pids: Vec<u32>,
}

pub(crate) struct ActiveMonitorTarget {
    pub(crate) snapshot: WorkspaceMonitorTarget,
    pub(crate) monitor_roots: Vec<MonitorRoot>,
}

async fn wait_for_shutdown(shutdown: &mut watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        if shutdown.changed().await.is_err() {
            break;
        }
    }
}

/// Spawns the 3-second background runtime monitor that discovers local bound ports
/// (via `spawn_blocking`) and Docker Compose container health, broadcasting changes
/// through the registry.
pub fn spawn_runtime_monitor(
    registry: Arc<Registry>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(RUNTIME_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut docker_client: Option<Docker> = None;
        let mut docker_unavailable_logged = false;

        loop {
            tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown) => break,
                _ = interval.tick() => {}
            }

            if *shutdown.borrow() {
                break;
            }

            let targets = registry.monitor_targets_with_roots().await;
            if targets.is_empty() {
                continue;
            }

            let local_probe_fut = probe_local_targets(&targets);

            let mut local_by_ws = tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown) => break,
                res = local_probe_fut => match res {
                    Ok(map) => map,
                    Err(e) => {
                        debug!(error = %e, "local port and git discovery task failed");
                        HashMap::new()
                    }
                }
            };

            if targets
                .iter()
                .any(|t| t.snapshot.compose_project_name.is_some())
                && docker_client.is_none()
            {
                match connect_docker_client() {
                    Some(client) => docker_client = Some(client),
                    None => {
                        if !docker_unavailable_logged {
                            debug!(
                                "docker unavailable; retaining last successful container observations"
                            );
                            docker_unavailable_logged = true;
                        }
                    }
                }
            }

            for ActiveMonitorTarget {
                snapshot: target, ..
            } in targets
            {
                if *shutdown.borrow() {
                    break;
                }

                let observations = match (
                    docker_client.as_ref(),
                    target.compose_project_name.as_deref(),
                ) {
                    (Some(docker), Some(project)) => tokio::select! {
                        biased;
                        _ = wait_for_shutdown(&mut shutdown) => break,
                        result = poll_compose_observations(docker, project, &mut docker_unavailable_logged) => result,
                    },
                    (_, None) => Some(ComposeObservation::default()),
                    (None, Some(_)) => None,
                };
                let mut local = None;
                if let Some(((mut ports, status, branch), mut sampled)) =
                    local_by_ws.remove(&target.workspace_id)
                {
                    if sampled.iter().any(|root| root.live_pid().is_none()) {
                        // Docker polling can outlast a pane. Resample the surviving
                        // processes so their ports stay visible when this one exits.
                        (ports, sampled) = tokio::select! {
                            biased;
                            _ = wait_for_shutdown(&mut shutdown) => break,
                            result = tokio::task::spawn_blocking(move || sample_ports(sampled)) =>
                                result.unwrap_or_default(),
                        };
                    }
                    if sampled.iter().any(|root| root.live_pid().is_none()) {
                        ports.clear();
                    }
                    local = Some((ports, status, branch));
                }
                let (local_ports, git_status, git_branch) = local.unwrap_or_default();

                registry
                    .update_runtime_observations(
                        target.workspace_id,
                        observations,
                        local_ports,
                        git_status,
                        git_branch,
                    )
                    .await;
            }
        }
    })
}

type LocalObservation = (Vec<PortMapping>, Option<GitWorkspaceStatus>, Option<String>);
type LocalSample = (LocalObservation, Vec<MonitorRoot>);
pub(crate) type ComposeObservation = (Vec<ContainerHealth>, Vec<PortMapping>);

fn probe_local_targets(
    targets: &[ActiveMonitorTarget],
) -> JoinHandle<HashMap<WorkspaceId, LocalSample>> {
    let targets: Vec<_> = targets
        .iter()
        .map(|t| {
            (
                t.snapshot.workspace_id,
                t.monitor_roots.clone(),
                t.snapshot.root_dir.clone(),
            )
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        targets
            .into_iter()
            .map(|(id, roots, dir)| {
                let (status, branch) = match worktree::git_workspace_status_and_branch(&dir) {
                    Some((status, branch)) => (Some(status), branch),
                    None => (None, None),
                };
                let (ports, sampled) = sample_ports(roots);
                (id, ((ports, status, branch), sampled))
            })
            .collect()
    })
}

fn sample_ports(mut roots: Vec<MonitorRoot>) -> (Vec<PortMapping>, Vec<MonitorRoot>) {
    for _ in 0..2 {
        roots.retain(MonitorRoot::is_current);
        let pids: Vec<_> = roots.iter().filter_map(MonitorRoot::live_pid).collect();
        let ports = discover_local_ports_for_roots(&pids);
        if roots.iter().all(MonitorRoot::is_current) {
            return (ports, roots);
        }
    }
    // Process churn exceeded the bounded retry budget for this poll.
    (Vec::new(), Vec::new())
}

async fn poll_compose_observations(
    docker: &Docker,
    project: &str,
    unavailable_logged: &mut bool,
) -> Option<ComposeObservation> {
    match tokio::time::timeout(DOCKER_POLL_TIMEOUT, poll_workspace_docker(docker, project)).await {
        Ok(Ok(result)) => {
            *unavailable_logged = false;
            return Some(result);
        }
        Ok(Err(error)) if !*unavailable_logged => {
            debug!(%error, %project, "docker unavailable; retaining last successful container observations")
        }
        Err(_) if !*unavailable_logged => {
            debug!(%project, "docker poll timed out; retaining last successful container observations")
        }
        _ => {}
    }
    *unavailable_logged = true;
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::{ActivityKind, PortSource, ServerEvent};

    #[tokio::test]
    async fn docker_poll_retains_observations_until_a_successful_empty_sample() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let populated = r#"[{"Id":"a","Ports":[{"PrivatePort":80,"PublicPort":8080,"Type":"tcp"}]},{"Id":"b","Labels":{"com.docker.compose.service":"web"},"Ports":[{"PrivatePort":80,"PublicPort":8080,"Type":"tcp"}],"Status":"Up (unhealthy)"}]"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let docker = Docker::connect_with_http(
            &format!("http://{}", listener.local_addr().unwrap()),
            5,
            bollard::API_DEFAULT_VERSION,
        )
        .unwrap();
        let responder = tokio::spawn(async move {
            for (status, body) in [
                ("500 Internal Server Error", r#"{"message":"offline"}"#),
                ("200 OK", populated),
                ("500 Internal Server Error", r#"{"message":"offline"}"#),
                ("200 OK", populated),
                ("200 OK", "[]"),
            ] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut request = String::new();
                stream.read_line(&mut request).await.unwrap();
                assert!(
                    request.contains("/containers/json?")
                        && request.contains("com.docker.compose.project")
                        && request.contains("demo"),
                    "{request}"
                );
                loop {
                    let mut line = String::new();
                    stream.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(8).0,
        );
        let workspace = registry
            .create_workspace("demo".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let cursor = registry
            .read_activity(workspace, None)
            .await
            .unwrap()
            .cursor;
        let mut events = registry.subscribe_events();
        let publish = |sample, local_ports| {
            registry.update_runtime_observations(
                workspace,
                sample,
                local_ports,
                None,
                Some("dev".into()),
            )
        };
        let mut unavailable = false;
        assert_eq!(
            poll_compose_observations(&docker, "demo", &mut unavailable).await,
            None
        );
        assert!(unavailable);
        let populated = poll_compose_observations(&docker, "demo", &mut unavailable)
            .await
            .unwrap();
        assert!(!unavailable);
        let (containers, ports) = &populated;
        assert_eq!(containers.len(), 2);
        assert_eq!(containers[1].name, "b");
        assert_eq!(containers[1].health.as_deref(), Some("unhealthy"));
        assert_eq!(ports.len(), 1);
        assert_eq!(ports[0].service.as_deref(), Some("web"));
        assert_eq!(ports[0].host_port, 8080);
        assert!(publish(Some(populated.clone()), vec![]).await);
        events.try_recv().unwrap();

        let failed = poll_compose_observations(&docker, "demo", &mut unavailable).await;
        assert!(unavailable);
        let local = PortMapping {
            host_port: 3000,
            source: PortSource::LocalProcess,
            container_port: None,
            service: None,
        };
        assert!(failed.is_none());
        assert!(publish(failed, vec![local.clone()]).await);
        let retained = registry.list_workspaces().await.pop().unwrap();
        assert_eq!(retained.containers, *containers);
        assert_eq!(retained.bound_ports, [ports[0].clone(), local.clone()]);
        assert!(matches!(
            events.try_recv().unwrap(),
            ServerEvent::WorkspaceRuntimeUpdated {
                workspace_id, bound_ports, containers, git_branch, ..
            } if workspace_id == workspace && bound_ports == retained.bound_ports
                && containers == retained.containers && git_branch.as_deref() == Some("dev")
        ));

        let recovered = poll_compose_observations(&docker, "demo", &mut unavailable).await;
        assert_eq!(recovered, Some(populated));
        assert!(!unavailable);
        assert!(!publish(recovered, vec![local.clone()]).await);
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        let empty = poll_compose_observations(&docker, "demo", &mut unavailable).await;
        assert_eq!(empty, Some(ComposeObservation::default()));
        assert!(!unavailable);
        assert!(publish(empty, vec![local.clone()]).await);
        assert!(matches!(
            events.try_recv().unwrap(),
            ServerEvent::WorkspaceRuntimeUpdated { workspace_id, bound_ports, containers, .. }
                if workspace_id == workspace && bound_ports == [local] && containers.is_empty()
        ));
        responder.await.unwrap();
        let history = registry
            .read_activity(workspace, Some(cursor))
            .await
            .unwrap();
        assert_eq!(
            history
                .entries
                .into_iter()
                .map(|entry| entry.kind)
                .collect::<Vec<_>>(),
            [
                ActivityKind::Ports { bound: 1 },
                ActivityKind::Containers {
                    total: 2,
                    unhealthy: 1
                },
                ActivityKind::Git,
                ActivityKind::Ports { bound: 2 },
                ActivityKind::Ports { bound: 1 },
                ActivityKind::Containers {
                    total: 0,
                    unhealthy: 0
                },
            ]
        );
    }
}
