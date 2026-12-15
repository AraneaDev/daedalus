//! Generation-scoped routes for live machines and observers for unopened hosts.
use crate::state::inbox::InboxStatus;
pub use daedalus_proto::hosts::{MachineEndpoint, diagnose_host};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload, WorkspaceInfo};
use daedalus_proto::{
    PaneId, Request, ServerMessage, WorkspaceId,
    actions_v2::{ActionCall, ActionRequest, ActionValue, TerminalTasks},
    read_frame, write_frame,
};
use std::collections::HashMap;
use tokio::io::{AsyncBufReadExt, BufReader};

use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const POLL: Duration = Duration::from_secs(2);
const INITIAL_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);

type Tasks = HashMap<WorkspaceId, TerminalTasks>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HostTarget {
    pub machine: Uuid,
    pub connection: Uuid,
    pub workspace: WorkspaceId,
    pub pane: PaneId,
    pub status: Option<InboxStatus>,
}

pub struct HostSession<'a> {
    pub machine: Uuid,
    pub connection: Option<Uuid>,
    pub workspaces: &'a [WorkspaceInfo],
}

#[derive(Debug, PartialEq, Eq)]
pub enum RouteError {
    StaleConnection,
    MissingPane,
}

pub fn route_command(target: HostTarget, active: &HostSession<'_>) -> Result<(), RouteError> {
    if target.machine != active.machine || Some(target.connection) != active.connection {
        return Err(RouteError::StaleConnection);
    }
    active
        .workspaces
        .iter()
        .find(|ws| ws.id == target.workspace)
        .and_then(|ws| {
            ws.panes
                .iter()
                .find(|p| p.id == target.pane && p.workspace_id == ws.id)
        })
        .filter(|p| {
            target
                .status
                .is_none_or(|status| InboxStatus::from_summary(p) == Some(status))
        })
        .map(|_| ())
        .ok_or(RouteError::MissingPane)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailTarget {
    pub machine: Uuid,
    pub connection: Uuid,
    pub workspace: Option<WorkspaceId>,
}

#[derive(Debug, Clone)]
pub struct HostRow {
    pub target: HostTarget,
    pub label: String,
    pub search: String,
    pub pinned: bool,
}

pub fn task_label(tasks: Option<&TerminalTasks>, pane: PaneId) -> String {
    let Some(tasks) = tasks else {
        return String::new();
    };
    let mut label = String::new();
    if let Some(tab) = tasks.tabs.iter().find(|t| t.panes.contains(&pane)) {
        label.push_str(&format!(" · {}", tab.name));
    }
    if let Some(name) = tasks.names.get(&pane.to_string()) {
        label.push_str(&format!(" · {name}"));
    }
    label
}

pub fn merge_hosts(snapshots: &[HostSnapshot], query: &str) -> Vec<HostRow> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for host in snapshots {
        let Ok(list) = &host.result else { continue };
        for ws in list {
            let tasks = host.tasks.get(&ws.id);
            for pane in &ws.panes {
                if pane.workspace_id != ws.id || tasks.is_some_and(|t| t.parked.contains(&pane.id))
                {
                    continue;
                }
                let status = InboxStatus::from_summary(pane);
                let mut label = format!(
                    "{}{} / {} · {}{} · {}",
                    if pane.pinned { "★ " } else { "" },
                    host.name,
                    ws.name,
                    pane.session_name
                        .clone()
                        .unwrap_or_else(|| pane.role.to_string()),
                    task_label(tasks, pane.id),
                    status.map_or("Terminal", InboxStatus::label)
                );
                if pane.pinned {
                    label.push_str(" · Pinned");
                }
                let search = format!(
                    "{label} {} {} {} {} {}",
                    ws.root_dir.display(),
                    ws.id,
                    pane.id,
                    pane.role,
                    pane.launch_preset.as_deref().unwrap_or_default()
                )
                .to_lowercase();
                if search.contains(&query) {
                    rows.push(HostRow {
                        target: HostTarget {
                            machine: host.id,
                            connection: host.connection,
                            workspace: ws.id,
                            pane: pane.id,
                            status,
                        },
                        label,
                        search,
                        pinned: pane.pinned,
                    });
                }
            }
        }
    }
    rows
}

#[derive(Clone)]
pub struct HostSnapshot {
    pub id: Uuid,
    pub connection: Uuid,
    pub version: Option<String>,
    pub name: String,
    pub sequence: u64,
    pub tasks: Tasks,
    pub result: Result<Vec<WorkspaceInfo>, String>,
}

/// Dropping the sender stops the runtime, cancelling pending I/O and dropping
/// tunnel guards on the observer thread without joining it on the UI thread.
#[must_use]
pub struct Monitor {
    _stop: oneshot::Sender<()>,
}

impl Monitor {
    pub fn start(
        endpoints: Vec<MachineEndpoint>,
        notify: impl Fn(HostSnapshot) + Send + Sync + 'static,
    ) -> Self {
        Self::start_with_refresh(endpoints, false, notify)
    }

    pub fn start_with_refresh(
        endpoints: Vec<MachineEndpoint>,
        refresh: bool,
        notify: impl Fn(HostSnapshot) + Send + Sync + 'static,
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        if !endpoints.is_empty() {
            std::thread::spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    for host in endpoints {
                        notify(HostSnapshot {
                            id: host.id,
                            connection: Uuid::new_v4(),
                            version: None,
                            name: String::new(),
                            sequence: 1,
                            tasks: Tasks::new(),
                            result: Err("Could not start machine monitor".into()),
                        });
                    }
                    return;
                };
                let notify = Arc::new(notify);
                for host in endpoints {
                    runtime.spawn(observe(host, refresh, notify.clone()));
                }
                let _ = runtime.block_on(stopped);
            });
        }
        Self { _stop: stop }
    }
}

async fn observe(
    host: MachineEndpoint,
    mut refresh: bool,
    notify: Arc<dyn Fn(HostSnapshot) + Send + Sync>,
) {
    let mut previous = None;
    let mut sequence = 0;
    let mut retry = INITIAL_RETRY;
    loop {
        let connection = Uuid::new_v4();
        let mut publish =
            |version: Option<String>, tasks: Tasks, result: Result<Vec<WorkspaceInfo>, String>| {
                let observation = (result, tasks);
                if previous.as_ref() != Some(&observation) {
                    previous = Some(observation.clone());
                    let (result, tasks) = observation;
                    sequence += 1;
                    notify(HostSnapshot {
                        id: host.id,
                        connection,
                        version,
                        sequence,
                        tasks,
                        name: String::new(),
                        result,
                    });
                }
            };
        let Err(error) = connected(&host, refresh, |version, workspaces, tasks| {
            // Keep forcing a fresh login until the explicit check succeeds.
            refresh = false;
            retry = INITIAL_RETRY;
            publish(Some(version), tasks, Ok(workspaces));
        })
        .await;
        publish(None, Tasks::new(), Err(error));
        sleep(retry).await;
        retry = (retry * 2).min(MAX_RETRY);
    }
}

async fn connected(
    host: &MachineEndpoint,
    refresh: bool,
    mut publish: impl FnMut(String, Vec<WorkspaceInfo>, Tasks),
) -> Result<std::convert::Infallible, String> {
    let peer = if refresh {
        diagnose_host(host).await
    } else {
        daedalus_proto::hosts::monitor_host(host).await
    }
    .map_err(|e| e.to_string())?;
    let mut rpc = Observer {
        stream: BufReader::new(peer.stream),
        id: 2,
        changed: false,
    };
    let subscribed = peer.membership
        && matches!(
            rpc.call(ClientMessage::WatchWorkspaceMembership).await?,
            Ok(ResponsePayload::Ok)
        );
    let mut tasks = Tasks::new();
    let mut cursor = 0;
    loop {
        rpc.changed = false;
        let workspaces = match rpc.call(ClientMessage::ListWorkspaces).await? {
            Ok(ResponsePayload::Workspaces(list)) => list,
            Err(ProtoError::Unauthorized(_)) => {
                return Err("Authentication required or token rejected".into());
            }
            _ => return Err("Machine rejected the workspace request".into()),
        };
        // Rotate a bounded batch so large catalogs cannot monopolize a monitor.
        if peer.tasks && !workspaces.is_empty() {
            tasks.retain(|id, _| workspaces.iter().any(|ws| ws.id == *id));
            for _ in 0..workspaces.len().min(2) {
                let workspace_id = workspaces[cursor % workspaces.len()].id;
                cursor += 1;
                let call = ActionCall {
                    request_id: None,
                    session_id: None,
                    request: ActionRequest::TerminalTasks { workspace_id },
                };
                tasks.remove(&workspace_id);
                if let Ok(ResponsePayload::ActionV2(reply)) = rpc
                    .call(ClientMessage::ExecuteActionV2(Box::new(call)))
                    .await?
                    && let ActionValue::Tasks(value) = reply.result
                {
                    tasks.insert(workspace_id, value);
                }
            }
        }
        publish(peer.version.clone(), workspaces, tasks.clone());
        if subscribed {
            // Coalesce bursts. Only cancel fill_buf, never a partial frame read.
            sleep(Duration::from_millis(200)).await;
            if !rpc.changed {
                let _ = timeout(POLL, rpc.stream.fill_buf()).await;
            }
        } else {
            sleep(POLL).await;
        }
    }
}

struct Observer {
    stream: BufReader<IpcStream>,
    id: u64,
    changed: bool,
}

impl Observer {
    async fn call(
        &mut self,
        payload: ClientMessage,
    ) -> Result<Result<ResponsePayload, ProtoError>, String> {
        self.id += 1;
        let id = self.id;
        let interrupted = "Machine connection interrupted";
        timeout(Duration::from_secs(5), async {
            write_frame(self.stream.get_mut(), &Request { id, payload })
                .await
                .map_err(|_| interrupted)?;
            loop {
                match read_frame::<_, ServerMessage>(&mut self.stream)
                    .await
                    .map_err(|_| interrupted)?
                {
                    Some(ServerMessage::Response { id: reply, result }) if reply == id => {
                        return Ok(result);
                    }
                    Some(ServerMessage::Event(
                        daedalus_proto::ServerEvent::WorkspaceMembershipChanged,
                    )) => self.changed = true,
                    _ => return Err(interrupted.into()),
                }
            }
        })
        .await
        .map_err(|_| "Machine did not respond in time")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{PaneId, Request, ServerMessage, WorkspaceId, read_frame, write_frame};
    use std::path::PathBuf;
    use tokio::sync::mpsc;

    async fn endpoint(path: PathBuf, token: Option<String>) -> (MachineEndpoint, IpcListener) {
        let listener = IpcListener::bind(&path).await.unwrap();
        (
            MachineEndpoint {
                id: Uuid::new_v4(),
                endpoint: path,
                token,
            },
            listener,
        )
    }

    async fn request(stream: &mut IpcStream, expected: ClientMessage) -> u64 {
        let request: Request = read_frame(stream).await.unwrap().unwrap();
        assert_eq!(request.payload, expected);
        request.id
    }

    async fn reply(stream: &mut IpcStream, id: u64, result: Result<ResponsePayload, ProtoError>) {
        write_frame(stream, &ServerMessage::Response { id, result })
            .await
            .unwrap();
    }

    async fn hello(stream: &mut IpcStream) {
        let id = request(stream, ClientMessage::Ping).await;
        reply(
            stream,
            id,
            Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                version: "0.0.53".into(),
                ..Default::default()
            })),
        )
        .await;
    }

    async fn list(stream: &mut IpcStream, workspace: &WorkspaceInfo) {
        let id = request(stream, ClientMessage::ListWorkspaces).await;
        reply(
            stream,
            id,
            Ok(ResponsePayload::Workspaces(vec![workspace.clone()])),
        )
        .await;
    }

    fn workspace() -> WorkspaceInfo {
        let id = WorkspaceId::new();
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "project", "root_dir": "/project",
            "slot_index": 0, "injected_env": {},
            "panes": [{
                "id": PaneId::new(), "workspace_id": id, "role": "agent",
                "status": "idle", "cols": 80, "rows": 24, "has_failure_trace": false,
                "agent_state": "waiting_for_approval", "program_status": {"state":"done","revision":7},
                "pinned": true
            }]
        })).unwrap()
    }

    #[tokio::test]
    async fn duplicate_ids_stay_independent_during_disconnect_and_reconnect() {
        timeout(Duration::from_secs(15), async {
            let dir = tempfile::tempdir().unwrap();
            let (a, mut local) = endpoint(dir.path().join("a"), None).await;
            let (b, mut remote) = endpoint(dir.path().join("b"), None).await;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let monitor = Monitor::start(vec![a.clone(), b.clone()], move |event| {
                let _ = tx.send(event);
            });
            let mut first = local.accept().await.unwrap();
            let mut second = remote.accept().await.unwrap();
            hello(&mut first).await;
            hello(&mut second).await;
            let mut project = workspace();
            let mut other = project.clone();
            other.name = "remote".into();

            list(&mut first, &project).await;
            let initial = rx.recv().await.unwrap();
            assert_eq!(initial.id, a.id);
            assert_eq!(initial.result, Ok(vec![project.clone()]));
            list(&mut second, &other).await;
            let peer = rx.recv().await.unwrap();
            assert_eq!(peer.id, b.id);
            assert_eq!(peer.result, Ok(vec![other.clone()]));
            assert_ne!(peer.connection, initial.connection);

            // Repeat identical local data while the other socket drops mid-request.
            list(&mut first, &project).await;
            request(&mut second, ClientMessage::ListWorkspaces).await;
            drop(second);
            let offline = rx.recv().await.unwrap();
            assert_eq!(offline.id, b.id);
            assert_eq!(offline.connection, peer.connection);
            assert!(offline.result.is_err());

            project.panes[0].pinned = false;
            list(&mut first, &project).await;
            let updated = rx.recv().await.unwrap();
            assert_eq!(updated.id, a.id);
            assert_eq!(updated.connection, initial.connection);
            assert_eq!(updated.result, Ok(vec![project]));

            let mut replacement = remote.accept().await.unwrap();
            hello(&mut replacement).await;
            list(&mut replacement, &other).await;
            let restored = rx.recv().await.unwrap();
            assert_eq!(restored.id, b.id);
            assert_ne!(restored.connection, peer.connection);
            assert_eq!(restored.result, Ok(vec![other]));
            drop(monitor);
            assert!(rx.recv().await.is_none());
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn authentication_errors_never_repeat_credentials() {
        timeout(Duration::from_secs(5), async {
            let dir = tempfile::tempdir().unwrap();
            let token = "test-token".to_owned();
            let (host, mut listener) =
                endpoint(dir.path().join("private"), Some(token.clone())).await;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let _monitor = Monitor::start_with_refresh(vec![host], true, move |event| {
                let _ = tx.send(event);
            });
            let mut stream = listener.accept().await.unwrap();
            let id = request(
                &mut stream,
                ClientMessage::Authenticate {
                    token: token.clone(),
                },
            )
            .await;
            reply(
                &mut stream,
                id,
                Err(ProtoError::Unauthorized(token.clone())),
            )
            .await;
            let error = rx.recv().await.unwrap().result.unwrap_err();
            assert!(error.contains("Authentication"));
            assert!(!error.contains(&token));

            // Correct the login on the fake peer without restarting the desktop.
            let mut retry = listener.accept().await.unwrap();
            let id = request(&mut retry, ClientMessage::Authenticate { token }).await;
            reply(&mut retry, id, Ok(ResponsePayload::Ok)).await;
            hello(&mut retry).await;
            let ws = workspace();
            list(&mut retry, &ws).await;
            let snapshot = rx.recv().await.unwrap();
            assert_eq!(snapshot.version.as_deref(), Some("0.0.53"));
            assert_eq!(snapshot.result, Ok(vec![ws]));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase_12_host_version_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut listener) = endpoint(dir.path().join("old"), None).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _monitor = Monitor::start(vec![host], move |event| {
            let _ = tx.send(event);
        });
        timeout(Duration::from_secs(5), async {
            let mut stream = listener.accept().await.unwrap();
            let id = request(&mut stream, ClientMessage::Ping).await;
            let info = daedalus_proto::PongInfo {
                version: "9.0.0".into(),
                action_api_version: Some(99),
                home_dir: Some("/Users/test".into()),
                ..Default::default()
            };
            reply(&mut stream, id, Ok(ResponsePayload::Pong(info))).await;
            let error = rx.recv().await.unwrap().result.unwrap_err();
            assert!(
                error.contains("Incompatible")
                    && error.contains("Update")
                    && error.contains("macOS"),
                "{error}"
            );
            assert!(
                read_frame::<_, Request>(&mut stream)
                    .await
                    .unwrap()
                    .is_none()
            );
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn phase_13_membership_wakes_monitor_and_indexes_task_names() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut listener) = endpoint(dir.path().join("live"), None).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _monitor = Monitor::start(vec![host], move |snapshot| {
            let _ = tx.send(snapshot);
        });
        timeout(Duration::from_secs(5), async {
            let mut stream = listener.accept().await.unwrap();
            let id = request(&mut stream, ClientMessage::Ping).await;
            reply(
                &mut stream,
                id,
                Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                    workspace_membership_supported: true,
                    action_v2_ids: vec!["terminal.tasks".into()],
                    ..Default::default()
                })),
            )
            .await;
            let id = request(&mut stream, ClientMessage::WatchWorkspaceMembership).await;
            reply(&mut stream, id, Ok(ResponsePayload::Ok)).await;
            let mut ws = workspace();
            list(&mut stream, &ws).await;
            let id = request(
                &mut stream,
                ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                    session_id: None,
                    request_id: None,
                    request: ActionRequest::TerminalTasks {
                        workspace_id: ws.id,
                    },
                })),
            )
            .await;
            use daedalus_proto::actions_v2::{ActionReply, EventCursor, TerminalTask};
            let tasks = TerminalTasks {
                tabs: vec![TerminalTask {
                    id: Uuid::new_v4(),
                    name: "Deploy".into(),
                    panes: vec![ws.panes[0].id],
                    ratio: 50,
                    vertical: false,
                }],
                ..Default::default()
            };
            reply(
                &mut stream,
                id,
                Ok(ResponsePayload::ActionV2(Box::new(ActionReply {
                    result: ActionValue::Tasks(tasks),
                    cursor: EventCursor {
                        epoch: Uuid::new_v4(),
                        sequence: 1,
                    },
                }))),
            )
            .await;
            let first = rx.recv().await.unwrap();
            let mut other = first.clone();
            other.id = Uuid::new_v4();
            other.name = "Build".into();
            let rows = merge_hosts(&[first, other], "deploy");
            assert_eq!(rows.len(), 2);
            assert_ne!(rows[0].target, rows[1].target);
            write_frame(
                &mut stream,
                &ServerMessage::Event(daedalus_proto::ServerEvent::WorkspaceMembershipChanged),
            )
            .await
            .unwrap();
            ws.panes[0].pinned = false;
            timeout(Duration::from_secs(1), list(&mut stream, &ws))
                .await
                .unwrap();
        })
        .await
        .unwrap();
    }
}
