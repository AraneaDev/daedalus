//! Session-scoped, read-only observers for inactive machines.
use crate::bridge::exchange;
use daedalus_proto::remote::{SshTarget, SshTunnel};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload, WorkspaceInfo};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const POLL: Duration = Duration::from_secs(2);
const INITIAL_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct MachineEndpoint {
    pub id: Uuid,
    pub endpoint: PathBuf,
    pub token: Option<String>,
}

#[derive(Clone)]
pub struct HostSnapshot {
    pub id: Uuid,
    pub connection: Uuid,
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
                            result: Err("Could not start machine monitor".into()),
                        });
                    }
                    return;
                };
                let notify = Arc::new(notify);
                for host in endpoints {
                    runtime.spawn(observe(host, notify.clone()));
                }
                let _ = runtime.block_on(stopped);
            });
        }
        Self { _stop: stop }
    }
}

async fn observe(host: MachineEndpoint, notify: Arc<dyn Fn(HostSnapshot) + Send + Sync>) {
    let mut previous = None;
    let mut retry = INITIAL_RETRY;
    loop {
        let connection = Uuid::new_v4();
        let mut publish = |result: Result<Vec<WorkspaceInfo>, String>| {
            if previous.as_ref() != Some(&result) {
                previous = Some(result.clone());
                notify(HostSnapshot {
                    id: host.id,
                    connection,
                    result,
                });
            }
        };
        let Err(error) = connected(&host, |workspaces| {
            retry = INITIAL_RETRY;
            publish(Ok(workspaces));
        })
        .await;
        publish(Err(error.into()));
        sleep(retry).await;
        retry = (retry * 2).min(MAX_RETRY);
    }
}

async fn connect_endpoint(endpoint: &Path) -> std::io::Result<(IpcStream, Option<SshTunnel>)> {
    let tunnel = if let Some(uri) = endpoint.to_str().filter(|uri| uri.starts_with("ssh://")) {
        let target = SshTarget::parse(uri).map_err(std::io::Error::other)?;
        Some(SshTunnel::start_background(target).await?)
    } else {
        None
    };
    let address = tunnel.as_ref().map_or(endpoint, |ssh| ssh.local_endpoint());
    Ok((IpcStream::connect(address).await?, tunnel))
}

async fn connected(
    host: &MachineEndpoint,
    mut publish: impl FnMut(Vec<WorkspaceInfo>),
) -> Result<std::convert::Infallible, &'static str> {
    let (mut stream, _tunnel) = timeout(Duration::from_secs(15), connect_endpoint(&host.endpoint))
        .await
        .map_err(|_| "Connection timed out")?
        .map_err(|_| "Could not connect to machine")?;
    if let Some(token) = host.token.as_ref().filter(|token| !token.is_empty()) {
        let auth = ClientMessage::Authenticate {
            token: token.clone(),
        };
        if !matches!(read(&mut stream, 1, auth).await?, ResponsePayload::Ok) {
            return Err("Unexpected authentication response");
        }
    }
    let mut id = 2;
    loop {
        let ResponsePayload::Workspaces(workspaces) =
            read(&mut stream, id, ClientMessage::ListWorkspaces).await?
        else {
            return Err("Unexpected workspace response");
        };
        publish(workspaces);
        id += 1;
        sleep(POLL).await;
    }
}

async fn read(
    stream: &mut IpcStream,
    id: u64,
    request: ClientMessage,
) -> Result<ResponsePayload, &'static str> {
    // Never pass through untrusted diagnostics, which can echo credentials.
    timeout(
        Duration::from_secs(5),
        exchange(stream, "machine", id, request),
    )
    .await
    .map_err(|_| "Machine did not respond in time")?
    .map_err(|_| "Machine connection interrupted")?
    .map_err(|error| match error {
        ProtoError::Unauthorized(_) => "Authentication required or token rejected",
        _ => "Machine rejected the request",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{PaneId, Request, ServerMessage, WorkspaceId, read_frame, write_frame};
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
            let _monitor = Monitor::start(vec![host], move |event| {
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
        })
        .await
        .unwrap();
    }
}
