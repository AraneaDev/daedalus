use bollard::Docker;
use bollard::models::ContainerSummary;
use bollard::query_parameters::ListContainersOptions;
use daedalus_proto::{ContainerHealth, PortMapping, PortSource};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Returns ordered candidate Docker Unix socket paths when `DOCKER_HOST` is unset.
pub fn discover_docker_socket_candidates(
    docker_host: Option<&str>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    if docker_host.is_some_and(|h| !h.is_empty()) {
        return Vec::new();
    }

    let mut candidates = Vec::with_capacity(5);
    if let Some(home_dir) = home.filter(|p| !p.as_os_str().is_empty()) {
        candidates.push(home_dir.join(".orbstack/run/docker.sock"));
        candidates.push(home_dir.join(".docker/run/docker.sock"));
        candidates.push(home_dir.join(".colima/default/docker.sock"));
        candidates.push(home_dir.join(".config/colima/default/docker.sock"));
    }
    candidates.push(PathBuf::from("/var/run/docker.sock"));
    candidates
}

/// Uses the explicit Docker endpoint, or discovers a local socket when unset.
pub fn connect_docker_client() -> Option<Docker> {
    let docker_host = std::env::var_os("DOCKER_HOST");
    let host = match docker_host.as_deref() {
        Some(host) => match host.to_str() {
            Some(host) => Some(host),
            None => {
                report_configured_endpoint_error("DOCKER_HOST is not valid Unicode");
                return None;
            }
        },
        None => None,
    };
    let tls_requested = ["DOCKER_TLS", "DOCKER_TLS_VERIFY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    connect_docker_endpoint(host, tls_requested, connect_local_docker)
}

fn connect_docker_endpoint(
    host: Option<&str>,
    tls_requested: bool,
    connect_local: impl FnOnce() -> Option<Docker>,
) -> Option<Docker> {
    let Some(host) = host.filter(|host| !host.is_empty()) else {
        return connect_local();
    };
    if tls_requested && (host.starts_with("tcp://") || host.starts_with("http://")) {
        report_configured_endpoint_error("the Docker monitor was built without TLS support");
        return None;
    }
    match Docker::connect_with_host(host) {
        Ok(client) => Some(client),
        Err(bollard::errors::Error::UnsupportedURISchemeError { .. }) => {
            report_configured_endpoint_error("unsupported Docker transport");
            None
        }
        Err(_) => {
            report_configured_endpoint_error("could not configure the Docker connection");
            None
        }
    }
}

fn report_configured_endpoint_error(reason: &'static str) {
    // Connection discovery retries. Report the configured transport problem
    // once, without exposing the endpoint's contents.
    static REPORTED: std::sync::Once = std::sync::Once::new();
    REPORTED.call_once(|| tracing::warn!(reason, "Docker monitoring unavailable for DOCKER_HOST"));
}

fn connect_local_docker() -> Option<Docker> {
    #[cfg(unix)]
    if let Some(client) =
        connect_discovered_docker(std::env::var_os("HOME").as_deref().map(Path::new))
    {
        return Some(client);
    }

    // Keep discovery independent of Docker CLI contexts when DOCKER_HOST is unset.
    #[cfg(unix)]
    let default_host = "unix:///var/run/docker.sock";
    #[cfg(windows)]
    let default_host = "npipe:////./pipe/docker_engine";
    Docker::connect_with_host(default_host).ok()
}

#[cfg(unix)]
fn connect_discovered_docker(home: Option<&Path>) -> Option<Docker> {
    for path in discover_docker_socket_candidates(None, home) {
        if path.exists()
            && std::os::unix::net::UnixStream::connect(&path).is_ok()
            && let Some(path_str) = path.to_str()
            && let Ok(client) = Docker::connect_with_host(&format!("unix://{path_str}"))
        {
            return Some(client);
        }
    }
    None
}

fn extract_container_health(status: Option<&str>) -> Option<String> {
    let status = status?;
    if status.contains("(healthy)") {
        Some("healthy".to_string())
    } else if status.contains("(unhealthy)") {
        Some("unhealthy".to_string())
    } else if status.contains("(health: starting)") {
        Some("starting".to_string())
    } else {
        None
    }
}

fn map_container_summaries(
    summaries: Vec<ContainerSummary>,
) -> (Vec<ContainerHealth>, Vec<PortMapping>) {
    let mut containers = Vec::with_capacity(summaries.len());
    let mut port_map: BTreeMap<(u16, u16), Option<String>> = BTreeMap::new();

    for summary in summaries {
        let name = summary
            .names
            .as_deref()
            .and_then(|names| names.first())
            .map(|n| n.strip_prefix('/').unwrap_or(n).to_string())
            .or_else(|| summary.id.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let service = summary
            .labels
            .as_ref()
            .and_then(|labels| labels.get("com.docker.compose.service"))
            .cloned();

        let state = summary
            .state
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        let health = extract_container_health(summary.status.as_deref());

        let mut container_ports = BTreeSet::new();
        if let Some(ports) = summary.ports {
            for port in ports {
                if let Some(host_port) = port.public_port {
                    container_ports.insert(host_port);
                    let key = (host_port, port.private_port);
                    match port_map.get_mut(&key) {
                        Some(existing) if existing.is_none() && service.is_some() => {
                            *existing = service.clone();
                        }
                        Some(_) => {}
                        None => {
                            port_map.insert(key, service.clone());
                        }
                    }
                }
            }
        }

        containers.push(ContainerHealth {
            name,
            service,
            state,
            health,
            ports: container_ports.into_iter().collect(),
        });
    }

    containers.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.service.cmp(&b.service)));

    let port_mappings = port_map
        .into_iter()
        .map(|((host_port, private_port), service)| PortMapping {
            host_port,
            container_port: Some(private_port),
            service,
            source: PortSource::Docker,
        })
        .collect();

    (containers, port_mappings)
}

/// Polls Docker for all containers belonging to `compose_project` and returns their health
/// summaries and published host port mappings.
pub async fn poll_workspace_docker(
    docker: &Docker,
    compose_project: &str,
) -> Result<(Vec<ContainerHealth>, Vec<PortMapping>), bollard::errors::Error> {
    let mut filters = HashMap::new();
    filters.insert(
        "label".to_string(),
        vec![format!("com.docker.compose.project={compose_project}")],
    );
    let options = ListContainersOptions {
        all: true,
        filters: Some(filters),
        ..Default::default()
    };
    let summaries = docker.list_containers(Some(options)).await?;
    Ok(map_container_summaries(summaries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::{ContainerSummaryStateEnum, PortSummary, PortSummaryTypeEnum};

    #[tokio::test]
    async fn explicit_tcp_endpoint_reaches_the_configured_docker_mock() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("tcp://{}", listener.local_addr().unwrap());
        let docker = connect_docker_endpoint(Some(&host), false, || {
            panic!("configured endpoint must skip local discovery")
        })
        .expect("TCP Docker endpoint should be supported");
        let responder = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert!(
                line.contains("/containers/json?") && line.contains("fixture"),
                "{line}"
            );
            loop {
                line.clear();
                if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            stream.get_mut().write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
            ).await.unwrap();
        });
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            poll_workspace_docker(&docker, "fixture"),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(result.0.is_empty() && result.1.is_empty());
        responder.await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discovered_unix_socket_does_not_pin_docker_api_version() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let home = tempfile::tempdir().unwrap();
        let socket = home.path().join(".orbstack/run/docker.sock");
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let docker = connect_discovered_docker(Some(home.path())).expect("local Docker socket");
        let responder = tokio::spawn(async move {
            // Discovery probes the socket before creating the HTTP client.
            drop(listener.accept().await.unwrap());
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET /containers/json?"), "{line}");
            loop {
                line.clear();
                if stream.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            stream.get_mut().write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
            ).await.unwrap();
        });
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            poll_workspace_docker(&docker, "fixture"),
        )
        .await
        .unwrap();
        responder.await.unwrap();
        let (containers, ports) = response.unwrap();
        assert!(containers.is_empty() && ports.is_empty());
    }

    #[test]
    fn explicit_tls_or_unsupported_transport_never_falls_back() {
        let unexpected_local = || panic!("explicit Docker transport must not fall back");
        for (host, tls_requested) in [
            ("tcp://127.0.0.1:2376", true),
            ("https://127.0.0.1:2376", false),
            ("ssh://fixture.invalid", false),
        ] {
            assert!(connect_docker_endpoint(Some(host), tls_requested, unexpected_local).is_none());
        }
    }

    #[test]
    fn map_container_summaries_extracts_health_and_dedups_ports() {
        let summaries = vec![
            ContainerSummary {
                id: Some("id-web".to_string()),
                names: Some(vec!["/proj-wt1-web-1".to_string()]),
                labels: Some(HashMap::from([(
                    "com.docker.compose.service".to_string(),
                    "web".to_string(),
                )])),
                state: Some(ContainerSummaryStateEnum::RUNNING),
                status: Some("Up 2 minutes (healthy)".to_string()),
                ports: Some(vec![
                    PortSummary {
                        ip: Some("0.0.0.0".to_string()),
                        private_port: 3000,
                        public_port: Some(3100),
                        typ: Some(PortSummaryTypeEnum::TCP),
                    },
                    PortSummary {
                        ip: Some("::".to_string()),
                        private_port: 3000,
                        public_port: Some(3100),
                        typ: Some(PortSummaryTypeEnum::TCP),
                    },
                    PortSummary {
                        ip: None,
                        private_port: 9229,
                        public_port: None,
                        typ: Some(PortSummaryTypeEnum::TCP),
                    },
                ]),
                ..Default::default()
            },
            ContainerSummary {
                id: Some("id-db".to_string()),
                names: Some(vec!["/proj-wt1-db-1".to_string()]),
                labels: Some(HashMap::from([(
                    "com.docker.compose.service".to_string(),
                    "db".to_string(),
                )])),
                state: Some(ContainerSummaryStateEnum::EXITED),
                status: Some("Exited (0) 5 seconds ago".to_string()),
                ports: Some(vec![]),
                ..Default::default()
            },
            ContainerSummary {
                id: Some("id-worker".to_string()),
                names: Some(vec!["/proj-wt1-worker-1".to_string()]),
                labels: Some(HashMap::from([(
                    "com.docker.compose.service".to_string(),
                    "worker".to_string(),
                )])),
                state: Some(ContainerSummaryStateEnum::RUNNING),
                status: Some("Up 3 seconds (health: starting)".to_string()),
                ports: None,
                ..Default::default()
            },
        ];

        let (containers, ports) = map_container_summaries(summaries);
        assert_eq!(containers.len(), 3);
        assert_eq!(containers[0].name, "proj-wt1-db-1");
        assert_eq!(containers[0].service.as_deref(), Some("db"));
        assert_eq!(containers[0].state, "exited");
        assert_eq!(containers[0].health, None);
        assert!(containers[0].ports.is_empty());

        assert_eq!(containers[1].name, "proj-wt1-web-1");
        assert_eq!(containers[1].health.as_deref(), Some("healthy"));
        assert_eq!(containers[1].ports, vec![3100]);

        assert_eq!(containers[2].name, "proj-wt1-worker-1");
        assert_eq!(containers[2].health.as_deref(), Some("starting"));

        assert_eq!(
            ports,
            vec![PortMapping {
                host_port: 3100,
                container_port: Some(3000),
                service: Some("web".to_string()),
                source: PortSource::Docker,
            }]
        );
    }

    #[test]
    fn discover_docker_socket_candidates_respects_docker_host_and_socket_order() {
        let home = Path::new("/Users/alice");
        assert!(
            discover_docker_socket_candidates(Some("unix:///custom.sock"), Some(home)).is_empty()
        );

        assert_eq!(
            discover_docker_socket_candidates(None, Some(home)),
            vec![
                PathBuf::from("/Users/alice/.orbstack/run/docker.sock"),
                PathBuf::from("/Users/alice/.docker/run/docker.sock"),
                PathBuf::from("/Users/alice/.colima/default/docker.sock"),
                PathBuf::from("/Users/alice/.config/colima/default/docker.sock"),
                PathBuf::from("/var/run/docker.sock"),
            ]
        );

        assert_eq!(
            discover_docker_socket_candidates(Some(""), Some(home)),
            vec![
                PathBuf::from("/Users/alice/.orbstack/run/docker.sock"),
                PathBuf::from("/Users/alice/.docker/run/docker.sock"),
                PathBuf::from("/Users/alice/.colima/default/docker.sock"),
                PathBuf::from("/Users/alice/.config/colima/default/docker.sock"),
                PathBuf::from("/var/run/docker.sock"),
            ]
        );

        assert_eq!(
            discover_docker_socket_candidates(None, None),
            vec![PathBuf::from("/var/run/docker.sock")]
        );
    }
}
