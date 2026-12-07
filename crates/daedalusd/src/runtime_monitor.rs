mod docker;
mod local_ports;

pub use crate::process::inventory::{
    descendant_pids_including_roots as collect_descendant_pids, parse_ps_pid_comm_table,
};
pub use docker::{connect_docker_client, discover_docker_socket_candidates, poll_workspace_docker};
pub use local_ports::{
    discover_local_ports_for_roots, parse_lsof_listen_output, parse_proc_net_tcp,
};

use crate::process::monitor_root::MonitorRoot;
use crate::registry::Registry;
use crate::worktree;
use bollard::Docker;
use daedalus_proto::{ContainerHealth, GitWorkspaceStatus, PortMapping, WorkspaceId};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, warn};

const RUNTIME_POLL_INTERVAL: Duration = Duration::from_secs(3);
const DOCKER_POLL_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONCURRENT_DOCKER_POLLS: usize = 4;
const MAX_CONCURRENT_GIT_POLLS: usize = 4;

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

/// Polls local ports, Git status, and Docker Compose health independently and
/// broadcasts changes through the registry.
pub fn spawn_runtime_monitor(
    registry: Arc<Registry>,
    shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    spawn_runtime_monitor_with(
        registry,
        shutdown,
        RUNTIME_POLL_INTERVAL,
        connect_docker_client,
        probe_local_targets,
        worktree::probe_git_status_and_branch,
    )
}

fn spawn_runtime_monitor_with(
    registry: Arc<Registry>,
    shutdown: watch::Receiver<bool>,
    poll_interval: Duration,
    connect_docker: impl Fn() -> Option<Docker> + Clone + Send + 'static,
    probe_local: impl Fn(&[ActiveMonitorTarget]) -> JoinHandle<HashMap<WorkspaceId, LocalSample>>
    + Send
    + 'static,
    probe_git: impl Fn(&Path) -> Result<GitSample, String> + Clone + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tokio::join!(
            monitor_local(&registry, shutdown.clone(), poll_interval, probe_local),
            monitor_docker(&registry, shutdown.clone(), poll_interval, connect_docker),
            monitor_git(&registry, shutdown, poll_interval, probe_git),
        );
    })
}

fn poll_interval(period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

/// Waits for the next poll tick. Returns false when shutdown wins instead.
async fn tick_or_shutdown(
    interval: &mut tokio::time::Interval,
    shutdown: &mut watch::Receiver<bool>,
) -> bool {
    tokio::select! {
        biased;
        _ = wait_for_shutdown(shutdown) => false,
        _ = interval.tick() => true,
    }
}

/// Resamples a workspace whose roots lost a process. Returns None when shutdown wins.
async fn resolve_local_sample(
    shutdown: &mut watch::Receiver<bool>,
    sample: LocalSample,
) -> Option<LocalSample> {
    match sample {
        Ok((_, roots)) if roots.iter().any(|root| root.live_pid().is_none()) => {
            // A pane can exit before its sample is published. Resample the
            // surviving processes so their ports stay visible.
            tokio::select! {
                biased;
                _ = wait_for_shutdown(shutdown) => None,
                result = tokio::task::spawn_blocking(move || sample_ports(roots)) =>
                    Some(result.map_err(LocalProbeFailure::from_join).and_then(|sample| sample)),
            }
        }
        sample => Some(sample),
    }
}

async fn monitor_local(
    registry: &Registry,
    mut shutdown: watch::Receiver<bool>,
    period: Duration,
    probe: impl Fn(&[ActiveMonitorTarget]) -> JoinHandle<HashMap<WorkspaceId, LocalSample>>,
) {
    let mut interval = poll_interval(period);
    let mut unavailable = HashSet::new();
    loop {
        if !tick_or_shutdown(&mut interval, &mut shutdown).await {
            return;
        }

        let targets = registry.monitor_targets_with_roots().await;
        if targets.is_empty() {
            unavailable.clear();
            continue;
        }
        let result = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut shutdown) => return,
            result = probe(&targets) => result
        };
        let mut failures = HashSet::new();
        match result {
            Ok(mut local_by_ws) => {
                for target in targets {
                    if *shutdown.borrow() {
                        return;
                    }
                    let id = target.snapshot.workspace_id;
                    let sample = local_by_ws
                        .remove(&id)
                        .unwrap_or(Err(LocalProbeFailure::MissingSample));
                    let Some(sample) = resolve_local_sample(&mut shutdown, sample).await else {
                        return;
                    };
                    match sample {
                        Ok((mut ports, roots)) => {
                            if roots.iter().any(|root| root.live_pid().is_none()) {
                                ports.clear();
                            }
                            registry.update_local_ports(id, ports).await;
                        }
                        Err(failure) => {
                            failures.insert(failure);
                        }
                    }
                }
            }
            Err(error) => {
                failures.insert(LocalProbeFailure::from_join(error));
            }
        }
        for reason in failures.difference(&unavailable) {
            debug!(%reason, "local port discovery unavailable; retaining last successful observations");
        }
        unavailable = failures;
    }
}

async fn monitor_git(
    registry: &Registry,
    mut shutdown: watch::Receiver<bool>,
    period: Duration,
    probe: impl Fn(&Path) -> Result<GitSample, String> + Clone + Send + 'static,
) {
    let mut interval = poll_interval(period);
    let mut unavailable = HashSet::new();
    loop {
        if !tick_or_shutdown(&mut interval, &mut shutdown).await {
            return;
        }

        let targets = registry.git_monitor_targets().await;
        unavailable.retain(|id| targets.contains_key(id));
        let mut by_root = HashMap::<PathBuf, Vec<WorkspaceId>>::new();
        for (id, root) in targets {
            by_root.entry(root).or_default().push(id);
        }
        let mut targets = by_root.into_iter();
        let mut probes = JoinSet::new();
        loop {
            while probes.len() < MAX_CONCURRENT_GIT_POLLS {
                let Some((root, ids)) = targets.next() else {
                    break;
                };
                let probe = probe.clone();
                probes.spawn_blocking(move || {
                    let sample = probe(&root);
                    (ids, root, sample)
                });
            }
            let finished = tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown) => return,
                result = probes.join_next() => result,
            };
            match finished {
                Some(Ok((ids, root, Ok(sample)))) => {
                    for id in ids {
                        unavailable.remove(&id);
                        registry
                            .update_git_observation(id, &root, sample.clone())
                            .await;
                    }
                }
                Some(Ok((ids, root, Err(error)))) => {
                    for id in ids {
                        if unavailable.insert(id) {
                            debug!(workspace = %id, path = %root.display(), %error, "git unavailable; retaining last successful observation");
                        }
                    }
                }
                Some(Err(error)) => debug!(%error, "git poll task failed"),
                None => break,
            }
        }
    }
}

async fn monitor_docker(
    registry: &Registry,
    mut shutdown: watch::Receiver<bool>,
    period: Duration,
    connect: impl Fn() -> Option<Docker> + Clone + Send + 'static,
) {
    let mut interval = poll_interval(period);
    let mut docker_client: Option<Docker> = None;
    let mut connection_unavailable_logged = false;
    let mut unavailable = HashSet::new();

    loop {
        if !tick_or_shutdown(&mut interval, &mut shutdown).await {
            return;
        }
        let targets = registry.compose_monitor_targets().await;
        unavailable.retain(|id| targets.contains_key(id));
        if targets.is_empty() {
            continue;
        }
        if docker_client.is_none() {
            docker_client = tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown) => return,
                result = tokio::task::spawn_blocking(connect.clone()) => match result {
                    Ok(client) => client,
                    Err(error) => {
                        warn!(%error, "docker connect task failed");
                        Default::default()
                    }
                },
            };
        }
        let Some(docker) = &docker_client else {
            if !connection_unavailable_logged {
                debug!("docker unavailable; retaining last successful container observations");
                connection_unavailable_logged = true;
            }
            continue;
        };

        let mut targets = targets.into_iter();
        let mut probes = JoinSet::new();
        let mut observed = false;
        loop {
            while probes.len() < MAX_CONCURRENT_DOCKER_POLLS {
                let Some((workspace, project)) = targets.next() else {
                    break;
                };
                let docker = docker.clone();
                let mut logged = unavailable.contains(&workspace);
                probes.spawn(async move {
                    let sample = poll_compose_observations(&docker, &project, &mut logged).await;
                    (workspace, project, sample)
                });
            }
            let finished = tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown) => return,
                result = probes.join_next() => result,
            };
            match finished {
                Some(Ok((workspace, project, Some(sample)))) => {
                    observed = true;
                    unavailable.remove(&workspace);
                    registry
                        .update_compose_observation(workspace, &project, sample)
                        .await;
                }
                Some(Ok((workspace, _, None))) => {
                    unavailable.insert(workspace);
                }
                Some(Err(error)) => debug!(%error, "docker poll task failed"),
                None => break,
            }
        }
        if observed {
            connection_unavailable_logged = false;
        } else {
            // Socket discovery depends on the currently running Docker engine.
            // Keep the last observations but retry discovery after an outage.
            docker_client = None;
        }
    }
}

type LocalSample = Result<(Vec<PortMapping>, Vec<MonitorRoot>), LocalProbeFailure>;
type LocalPortObservation = Result<Vec<PortMapping>, LocalProbeFailure>;
pub(crate) type GitSample = (Option<GitWorkspaceStatus>, Option<String>);
pub(crate) type ComposeObservation = (Vec<ContainerHealth>, Vec<PortMapping>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LocalProbeFailure {
    WorkerCancelled,
    WorkerPanicked,
    MissingSample,
    #[cfg(target_os = "linux")]
    LinuxProcfs {
        path: &'static str,
        kind: std::io::ErrorKind,
    },
    #[cfg(windows)]
    WindowsProcessInventory(u32),
    #[cfg(windows)]
    WindowsListenerTable {
        family: u16,
        code: u32,
    },
}

impl LocalProbeFailure {
    fn from_join(error: tokio::task::JoinError) -> Self {
        if error.is_cancelled() {
            Self::WorkerCancelled
        } else {
            Self::WorkerPanicked
        }
    }
}

impl fmt::Display for LocalProbeFailure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorkerCancelled => out.write_str("worker cancelled"),
            Self::WorkerPanicked => out.write_str("worker panicked"),
            Self::MissingSample => out.write_str("workspace sample missing"),
            #[cfg(target_os = "linux")]
            Self::LinuxProcfs { path, kind } => write!(out, "/proc/{path} read failed ({kind})"),
            #[cfg(windows)]
            Self::WindowsProcessInventory(code) => {
                write!(out, "Toolhelp process enumeration returned {code}")
            }
            #[cfg(windows)]
            Self::WindowsListenerTable { family, code } => {
                write!(
                    out,
                    "GetExtendedTcpTable returned {code} for address family {family}"
                )
            }
        }
    }
}

fn probe_local_targets(
    targets: &[ActiveMonitorTarget],
) -> JoinHandle<HashMap<WorkspaceId, LocalSample>> {
    let targets: Vec<_> = targets
        .iter()
        .map(|t| (t.snapshot.workspace_id, t.monitor_roots.clone()))
        .collect();
    tokio::task::spawn_blocking(move || {
        #[cfg(any(target_os = "linux", windows))]
        {
            sample_port_targets(targets, local_ports::discover_local_ports_for_batch)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            targets
                .into_iter()
                .map(|(id, roots)| (id, sample_ports(roots)))
                .collect()
        }
    })
}

#[cfg(any(target_os = "linux", windows))]
fn sample_port_targets(
    mut targets: Vec<(WorkspaceId, Vec<MonitorRoot>)>,
    discover: impl FnOnce(&[Vec<u32>]) -> Vec<LocalPortObservation>,
) -> HashMap<WorkspaceId, LocalSample> {
    let root_sets: Vec<Vec<u32>> = targets
        .iter_mut()
        .map(|(_, roots)| {
            roots.retain(MonitorRoot::is_current);
            roots.iter().filter_map(MonitorRoot::live_pid).collect()
        })
        .collect();
    let observations = discover(&root_sets);
    targets
        .into_iter()
        .zip(observations)
        .map(|((id, roots), ports)| {
            let sample = if roots.iter().all(MonitorRoot::is_current) {
                ports.map(|ports| (ports, roots))
            } else {
                // A changed identity invalidates this workspace's batch sample.
                // Query surviving roots from a fresh inventory.
                sample_ports(roots)
            };
            (id, sample)
        })
        .collect()
}

fn sample_ports(mut roots: Vec<MonitorRoot>) -> LocalSample {
    for _ in 0..2 {
        roots.retain(MonitorRoot::is_current);
        let pids: Vec<_> = roots.iter().filter_map(MonitorRoot::live_pid).collect();
        let ports = local_ports::try_discover_local_ports_for_roots(&pids);
        if roots.iter().all(MonitorRoot::is_current) {
            return ports.map(|ports| (ports, roots));
        }
    }
    // Process churn exceeded the bounded retry budget for this poll.
    Ok((Vec::new(), Vec::new()))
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
    async fn local_monitor_retains_ports_until_a_successful_empty_sample() {
        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
        );
        let id = registry
            .create_workspace("local".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let port = PortMapping {
            host_port: 3100,
            container_port: None,
            service: None,
            source: PortSource::LocalProcess,
        };
        registry.update_local_ports(id, vec![port.clone()]).await;
        let mut events = registry.subscribe_events();
        let (stop, shutdown) = watch::channel(false);
        let (release, empty_ready) = watch::channel(false);
        let (probe_started, mut probes) = tokio::sync::mpsc::unbounded_channel();
        let call = std::sync::atomic::AtomicUsize::new(0);
        let monitor = monitor_local(&registry, shutdown, Duration::from_millis(10), move |_| {
            let current = call.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            probe_started.send(current).unwrap();
            match current {
                0 => {
                    let worker = tokio::spawn(std::future::pending());
                    worker.abort();
                    worker
                }
                1 => tokio::spawn(async { HashMap::new() }),
                _ => {
                    let mut empty_ready = empty_ready.clone();
                    tokio::spawn(async move {
                        wait_for_shutdown(&mut empty_ready).await;
                        HashMap::from([(id, Ok((Vec::new(), Vec::new())))])
                    })
                }
            }
        });
        let assert_observations = async {
            for expected in [0, 1, 2] {
                assert_eq!(probes.recv().await, Some(expected));
            }
            assert_eq!(registry.list_workspaces().await[0].bound_ports, [port]);
            assert!(matches!(
                events.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ));

            release.send(true).unwrap();
            assert!(matches!(
                events.recv().await.unwrap(),
                ServerEvent::WorkspaceRuntimeUpdated { workspace_id, bound_ports, .. }
                    if workspace_id == id && bound_ports.is_empty()
            ));
            stop.send(true).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(monitor, assert_observations);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn git_monitor_probes_each_distinct_path_once_and_updates_every_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
        );
        let shared = dir.path().to_path_buf();
        let separate = shared.join("separate");
        std::fs::create_dir(&separate).unwrap();
        let mut ids = HashSet::new();
        for (name, root) in [
            ("first", &shared),
            ("second", &shared),
            ("third", &separate),
        ] {
            ids.insert(
                registry
                    .create_workspace(name.into(), root.clone(), HashMap::new())
                    .await
                    .unwrap()
                    .id,
            );
        }
        let mut events = registry.subscribe_events();
        let (stop, shutdown) = watch::channel(false);
        let calls = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let monitor = monitor_git(&registry, shutdown, Duration::from_secs(60), {
            let calls = calls.clone();
            move |root| {
                *calls.lock().unwrap().entry(root.to_path_buf()).or_insert(0) += 1;
                Ok((None, Some("dev".into())))
            }
        });
        let assert_observations = async {
            while !ids.is_empty() {
                if let ServerEvent::WorkspaceRuntimeUpdated {
                    workspace_id,
                    git_branch,
                    ..
                } = events.recv().await.unwrap()
                {
                    assert!(ids.remove(&workspace_id));
                    assert_eq!(git_branch.as_deref(), Some("dev"));
                }
            }
            stop.send(true).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(monitor, assert_observations);
        })
        .await
        .unwrap();
        assert_eq!(
            *calls.lock().unwrap(),
            HashMap::from([(shared, 1), (separate, 1)])
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn initial_port_poll_uses_one_inventory_and_attributes_unrelated_roots() {
        use std::process::{Child, Command};

        struct Process(Child);
        impl Drop for Process {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let spawn = || Process(Command::new("sleep").arg("30").spawn().unwrap());
        let first = spawn();
        let second = spawn();
        let first_id = WorkspaceId::new();
        let second_id = WorkspaceId::new();
        let first_pid = first.0.id();
        let second_pid = second.0.id();

        let mut inventory_reads = 0;
        let mut inventories = Vec::new();
        let result = sample_port_targets(
            vec![
                (first_id, vec![MonitorRoot::new(first_pid)]),
                (second_id, vec![MonitorRoot::new(second_pid)]),
            ],
            |workspace_pids| {
                inventory_reads += 1;
                inventories.extend_from_slice(workspace_pids);
                workspace_pids
                    .iter()
                    .map(|pids| {
                        let host_port = if pids == &[first_pid] { 3101 } else { 3102 };
                        Ok(vec![PortMapping {
                            host_port,
                            container_port: None,
                            service: None,
                            source: PortSource::LocalProcess,
                        }])
                    })
                    .collect()
            },
        );
        assert_eq!(
            inventory_reads, 1,
            "one discovery call for the initial poll"
        );
        assert_eq!(inventories, [vec![first_pid], vec![second_pid]]);
        assert_eq!(result[&first_id].as_ref().unwrap().0[0].host_port, 3101);
        assert_eq!(result[&second_id].as_ref().unwrap().0[0].host_port, 3102);
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn port_poll_resamples_surviving_roots_when_a_root_retires() {
        let id = WorkspaceId::new();
        let live = MonitorRoot::new(std::process::id());
        let retired = MonitorRoot::new(std::process::id());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let result = sample_port_targets(vec![(id, vec![live, retired.clone()])], |_| {
            retired.retire();
            vec![Ok(vec![PortMapping {
                host_port: 0,
                container_port: None,
                service: None,
                source: PortSource::LocalProcess,
            }])]
        });
        let (ports, roots) = result[&id].as_ref().unwrap();
        assert_eq!(roots.len(), 1);
        assert!(ports.iter().any(|item| item.host_port == port));
        assert!(ports.iter().all(|item| item.host_port != 0));
    }

    #[tokio::test]
    async fn held_git_probe_does_not_block_ports_or_erase_last_success() {
        use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
        use std::sync::{Mutex, mpsc};

        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Arc::new(Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
        ));
        let id = registry
            .create_workspace("local".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;

        let mut events = registry.subscribe_events();
        let (stop, shutdown) = watch::channel(false);
        let (release, hold) = mpsc::channel();
        let hold = Arc::new(Mutex::new(hold));
        let (probe_started, mut probes) = tokio::sync::mpsc::unbounded_channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let port = Arc::new(AtomicU16::new(3000));
        let removed_git = Arc::new(AtomicBool::new(false));
        let git_status = GitWorkspaceStatus {
            is_worktree: true,
            dirty: true,
            ahead: 1,
            behind: 0,
        };
        let monitor = spawn_runtime_monitor_with(
            registry.clone(),
            shutdown,
            Duration::from_millis(40),
            || None,
            {
                let port = port.clone();
                move |targets| {
                    let samples = targets
                        .iter()
                        .map(|target| {
                            (
                                target.snapshot.workspace_id,
                                Ok((
                                    vec![PortMapping {
                                        host_port: port.load(Ordering::SeqCst),
                                        source: PortSource::LocalProcess,
                                        container_port: None,
                                        service: None,
                                    }],
                                    Vec::new(),
                                )),
                            )
                        })
                        .collect();
                    tokio::spawn(async move { samples })
                }
            },
            {
                let removed_git = removed_git.clone();
                move |_| {
                    let call = calls.fetch_add(1, Ordering::SeqCst);
                    let _ = probe_started.send(call);
                    match call {
                        0 => Ok((Some(git_status), Some("dev".into()))),
                        1 => {
                            hold.lock()
                                .unwrap()
                                .recv_timeout(Duration::from_secs(5))
                                .map_err(|error| error.to_string())?;
                            Err("injected transient Git error".into())
                        }
                        _ if removed_git.load(Ordering::SeqCst) => Ok((None, None)),
                        _ => Err("injected transient Git error".into()),
                    }
                }
            },
        );

        let wait = Duration::from_secs(2);
        assert_eq!(
            tokio::time::timeout(wait, probes.recv()).await.unwrap(),
            Some(0)
        );
        assert_eq!(
            tokio::time::timeout(wait, probes.recv()).await.unwrap(),
            Some(1)
        );
        port.store(3100, Ordering::SeqCst);
        tokio::time::timeout(wait, async {
            loop {
                if let ServerEvent::WorkspaceRuntimeUpdated {
                    workspace_id,
                    bound_ports,
                    git_status: observed,
                    git_branch,
                    ..
                } = events.recv().await.unwrap()
                    && workspace_id == id
                    && bound_ports.iter().any(|port| port.host_port == 3100)
                {
                    assert_eq!(observed, Some(git_status));
                    assert_eq!(git_branch.as_deref(), Some("dev"));
                    break;
                }
            }
        })
        .await
        .expect("ports should update while the Git worker is held");

        let cursor = registry.read_activity(id, None).await.unwrap().cursor;
        release.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(wait, probes.recv()).await.unwrap(),
            Some(2)
        );
        assert!(
            registry
                .read_activity(id, Some(cursor))
                .await
                .unwrap()
                .entries
                .is_empty(),
            "a failed Git observation must not produce an Activity entry"
        );
        let listed = registry.list_workspaces().await;
        assert_eq!(listed[0].git_status, Some(git_status));
        assert_eq!(listed[0].git_branch.as_deref(), Some("dev"));

        removed_git.store(true, Ordering::SeqCst);
        tokio::time::timeout(wait, async {
            loop {
                if let ServerEvent::WorkspaceRuntimeUpdated {
                    workspace_id,
                    bound_ports,
                    git_status,
                    git_branch,
                    ..
                } = events.recv().await.unwrap()
                    && workspace_id == id
                    && git_status.is_none()
                    && git_branch.is_none()
                {
                    assert!(bound_ports.iter().any(|port| port.host_port == 3100));
                    break;
                }
            }
        })
        .await
        .expect("a confirmed absence should clear the Git fields and retain ports");
        stop.send(true).unwrap();
        tokio::time::timeout(wait, monitor).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn local_samples_keep_publishing_with_a_bounded_number_of_held_docker_requests() {
        use std::sync::atomic::{AtomicU16, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let docker = Docker::connect_with_http(
            &format!("http://{}", listener.local_addr().unwrap()),
            5,
            bollard::API_DEFAULT_VERSION,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Arc::new(Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(64).0,
        ));
        let local_path = dir.path().join("local");
        std::fs::create_dir(&local_path).unwrap();
        let local = registry
            .create_workspace("local".into(), local_path, HashMap::new())
            .await
            .unwrap()
            .id;
        for index in 0..6 {
            let name = format!("compose-{index}");
            let path = dir.path().join(&name);
            std::fs::create_dir(&path).unwrap();
            std::fs::write(
                path.join("compose.yaml"),
                "services:\n  demo:\n    image: fixture\n",
            )
            .unwrap();
            registry
                .create_workspace(name, path, HashMap::new())
                .await
                .unwrap();
        }
        let port = Arc::new(AtomicU16::new(3000));
        let (stop, shutdown) = watch::channel(false);
        let mut events = registry.subscribe_events();
        let monitor = spawn_runtime_monitor_with(
            registry,
            shutdown,
            Duration::from_millis(40),
            move || Some(docker.clone()),
            {
                let port = Arc::clone(&port);
                move |targets| {
                    let local = PortMapping {
                        host_port: port.load(Ordering::Relaxed),
                        source: PortSource::LocalProcess,
                        container_port: None,
                        service: None,
                    };
                    let samples = targets
                        .iter()
                        .map(|target| {
                            (
                                target.snapshot.workspace_id,
                                Ok((vec![local.clone()], Vec::new())),
                            )
                        })
                        .collect();
                    tokio::spawn(async move { samples })
                }
            },
            |_| Ok((None, Some("dev".into()))),
        );

        let wait = Duration::from_millis(1400);
        let (stream, _) = tokio::time::timeout(wait, listener.accept())
            .await
            .expect("a Compose poll was started")
            .unwrap();
        port.store(3100, Ordering::Relaxed);
        tokio::time::timeout(wait, async {
            loop {
                if matches!(
                    events.recv().await.unwrap(),
                    ServerEvent::WorkspaceRuntimeUpdated { workspace_id, bound_ports, .. }
                        if workspace_id == local && bound_ports.iter().any(|p| p.host_port == 3100)
                ) {
                    break;
                }
            }
        })
        .await
        .expect("the next local sample should publish while the Compose reply is held");

        let mut held = Vec::new();
        for _ in 1..4 {
            held.push(
                tokio::time::timeout(wait, listener.accept())
                    .await
                    .expect("the other Compose polls start concurrently")
                    .unwrap()
                    .0,
            );
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err(),
            "a fifth Compose request started before one of four slots became free"
        );

        let mut stream = BufReader::new(stream);
        loop {
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        let body = r#"[{"Id":"demo","Ports":[{"PrivatePort":80,"PublicPort":8080,"Type":"tcp"}]}]"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
        tokio::time::timeout(wait, async {
            loop {
                if let ServerEvent::WorkspaceRuntimeUpdated {
                    bound_ports,
                    containers,
                    git_branch,
                    ..
                } = events.recv().await.unwrap()
                    && !containers.is_empty()
                {
                    assert_eq!(
                        bound_ports.iter().map(|p| p.host_port).collect::<Vec<_>>(),
                        [8080, 3100]
                    );
                    assert_eq!(git_branch.as_deref(), Some("dev"));
                    break;
                }
            }
        })
        .await
        .expect("Docker should merge with the latest local sample");
        held.push(
            tokio::time::timeout(wait, listener.accept())
                .await
                .expect("the freed slot should admit another request")
                .unwrap()
                .0,
        );
        stop.send(true).unwrap();
        tokio::time::timeout(wait, monitor)
            .await
            .expect("shutdown must cancel held Compose polls")
            .unwrap();
        drop(held);
    }

    #[tokio::test]
    async fn docker_monitor_rediscovers_after_every_workspace_poll_fails() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::{TcpListener, TcpStream};

        async fn respond(stream: TcpStream, status: &str, body: &str) {
            let mut stream = BufReader::new(stream);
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

        let client = |listener: &TcpListener| {
            Docker::connect_with_http(
                &format!("http://{}", listener.local_addr().unwrap()),
                5,
                bollard::API_DEFAULT_VERSION,
            )
            .unwrap()
        };
        let old_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let new_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let original = client(&old_listener);
        let replacement = client(&new_listener);
        let old_endpoint = tokio::spawn(async move {
            respond(
                old_listener.accept().await.unwrap().0,
                "200 OK",
                r#"[{"Id":"original"}]"#,
            )
            .await;
            respond(
                old_listener.accept().await.unwrap().0,
                "500 Internal Server Error",
                r#"{"message":"fixture went away"}"#,
            )
            .await;
        });

        let dir = tempfile::tempdir().unwrap();
        let mode = if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        };
        let registry = Arc::new(Registry::new(
            Supervisor::with_mode(mode),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(8).0,
        ));
        std::fs::write(dir.path().join("compose.yaml"), "services: {}\n").unwrap();
        let id = registry
            .create_workspace("demo".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let mut events = registry.subscribe_events();
        let (stop, shutdown) = watch::channel(false);
        let monitor = tokio::spawn({
            let registry = registry.clone();
            let discoveries = Arc::new(AtomicUsize::new(0));
            async move {
                monitor_docker(&registry, shutdown, Duration::from_millis(25), move || {
                    Some(if discoveries.fetch_add(1, Ordering::Relaxed) == 0 {
                        original.clone()
                    } else {
                        replacement.clone()
                    })
                })
                .await
            }
        });
        let wait = Duration::from_secs(3);
        assert!(matches!(
            tokio::time::timeout(wait, events.recv()).await.unwrap().unwrap(),
            ServerEvent::WorkspaceRuntimeUpdated { containers, .. } if containers[0].name == "original"
        ));
        let (stream, _) = tokio::time::timeout(wait, new_listener.accept())
            .await
            .expect("an entirely failed poll should rediscover the Docker endpoint")
            .unwrap();
        assert_eq!(
            registry.workspace_state(id).await.unwrap().containers[0].name,
            "original"
        );
        respond(stream, "200 OK", r#"[{"Id":"replacement"}]"#).await;
        assert!(matches!(
            tokio::time::timeout(wait, events.recv()).await.unwrap().unwrap(),
            ServerEvent::WorkspaceRuntimeUpdated { containers, .. } if containers[0].name == "replacement"
        ));
        stop.send(true).unwrap();
        tokio::time::timeout(wait, monitor).await.unwrap().unwrap();
        old_endpoint.await.unwrap();
    }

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
