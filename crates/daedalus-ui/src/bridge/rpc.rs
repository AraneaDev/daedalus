use super::{UiEvent, UiEventSink};
use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
use daedalus_proto::transport::{IpcReadHalf, IpcStream, IpcWriteHalf};
use daedalus_proto::{
    ClientMessage, ProtoError, Request, ResponsePayload, ServerEvent, ServerMessage, read_frame,
    write_frame,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle as TokioJoinHandle;
use tracing::{debug, warn};
use uuid::Uuid;

pub(super) use super::rpc_error::RpcError;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const WORKTREE_RPC_TIMEOUT: Duration = Duration::from_secs(120);

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<ResponsePayload, ProtoError>>>>>;
pub(super) type ResizeClaims = Arc<Mutex<HashMap<daedalus_proto::PaneId, Uuid>>>;

pub(super) struct RpcConnection {
    pub(super) capabilities: daedalus_proto::PongInfo,
    pub(super) session_id: Uuid,
    pub(super) inbox_connection: Option<Uuid>,
    pub(super) resize_claims: ResizeClaims,
    membership: Arc<Notify>,
    write_tx: mpsc::UnboundedSender<Request>,
    pending: PendingMap,
    next_id: AtomicU64,
    disconnect_tx: watch::Sender<bool>,
    disconnect_rx: watch::Receiver<bool>,
    reader_task: TokioJoinHandle<()>,
    writer_task: TokioJoinHandle<()>,
}

impl RpcConnection {
    pub(super) fn new(stream: IpcStream, sink: Arc<dyn UiEventSink>) -> Self {
        let (reader, writer) = stream.into_split();
        let (write_tx, write_rx) = mpsc::unbounded_channel::<Request>();
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (disconnect_tx, disconnect_rx) = watch::channel(false);

        let writer_task = spawn_writer(
            writer,
            write_rx,
            Arc::clone(&pending),
            disconnect_tx.clone(),
        );

        let membership = Arc::new(Notify::new());
        let reader_task = spawn_reader(
            reader,
            sink,
            Arc::clone(&pending),
            disconnect_tx.clone(),
            Arc::clone(&membership),
        );

        Self {
            capabilities: Default::default(),
            session_id: Uuid::new_v4(),
            inbox_connection: None,
            resize_claims: Default::default(),
            membership,
            write_tx,
            pending,
            next_id: AtomicU64::new(1),
            disconnect_tx,
            disconnect_rx,
            reader_task,
            writer_task,
        }
    }

    pub(super) fn membership_notifications(&self) -> Arc<Notify> {
        Arc::clone(&self.membership)
    }

    pub(super) async fn call(&self, payload: ClientMessage) -> Result<ResponsePayload, RpcError> {
        if let Some(action) = super::typed_actions::action_for(&payload)
            && self.supports(action.id())
        {
            return super::typed_actions::rpc_value(self.action(action).await?);
        }
        let timeout = match &payload {
            ClientMessage::CreatePreviewedWorktreeV2 { .. }
            | ClientMessage::CreatePreviewedWorktree { .. }
            | ClientMessage::CreateWorktreeWorkspace { .. }
            | ClientMessage::CloseWorkspaceGroup { .. }
            | ClientMessage::CloseWorkspace { .. }
            | ClientMessage::ExecuteActionFrom {
                request: daedalus_proto::actions::ActionRequest::CreateWorkspace { .. },
                ..
            } => WORKTREE_RPC_TIMEOUT,
            _ => RPC_TIMEOUT,
        };
        self.call_with_timeout(payload, timeout).await
    }

    pub(super) fn supports(&self, action_id: &str) -> bool {
        self.capabilities
            .action_v2_ids
            .iter()
            .any(|id| id == action_id)
    }

    pub(super) fn prepare_background(&self, legacy: ClientMessage) -> ClientMessage {
        match super::typed_actions::action_for(&legacy) {
            Some(action) if self.supports(action.id()) => self.action_message(action),
            _ => legacy,
        }
    }

    pub(super) fn action_message(&self, request: ActionRequest) -> ClientMessage {
        self.action_message_with_id(request, None)
    }

    pub(super) fn action_message_with_id(
        &self,
        request: ActionRequest,
        request_id: Option<Uuid>,
    ) -> ClientMessage {
        ClientMessage::ExecuteActionV2(Box::new(ActionCall {
            request_id: request
                .mutates()
                .then(|| request_id.unwrap_or_else(Uuid::new_v4)),
            session_id: Some(self.session_id),
            request,
        }))
    }

    pub(super) async fn action(&self, request: ActionRequest) -> Result<ActionValue, RpcError> {
        self.action_with_id(request, None).await
    }

    pub(super) async fn action_with_id(
        &self,
        request: ActionRequest,
        request_id: Option<Uuid>,
    ) -> Result<ActionValue, RpcError> {
        let timeout = match request {
            ActionRequest::CreateWorkspace { .. }
            | ActionRequest::CreateWorktree { .. }
            | ActionRequest::CloseWorkspace { .. }
            | ActionRequest::ProvisionWorkspace { .. } => WORKTREE_RPC_TIMEOUT,
            _ => RPC_TIMEOUT,
        };
        let action = request.id();
        match self
            .call_with_timeout(self.action_message_with_id(request, request_id), timeout)
            .await?
        {
            ResponsePayload::ActionV2(reply) => Ok(reply.result),
            _ => Err(super::typed_actions::unexpected(action)),
        }
    }

    async fn call_with_timeout(
        &self,
        payload: ClientMessage,
        timeout: Duration,
    ) -> Result<ResponsePayload, RpcError> {
        let mut disconnect_rx = self.disconnect_rx.clone();
        if *disconnect_rx.borrow() {
            return Err(RpcError::Disconnected);
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().expect("pending mutex poisoned");
            guard.insert(id, tx);
        }

        if self.write_tx.send(Request { id, payload }).is_err() {
            self.pending
                .lock()
                .expect("pending mutex poisoned")
                .remove(&id);
            return Err(RpcError::Disconnected);
        }

        let response = tokio::select! {
            biased;
            res = rx => match res {
                Ok(Ok(resp)) => Ok(resp),
                Ok(Err(proto_err)) => Err(RpcError::Proto(proto_err)),
                Err(_) => Err(RpcError::Disconnected),
            },
            _ = disconnect_rx.wait_for(|&disconnected| disconnected) => Err(RpcError::Disconnected),
            _ = tokio::time::sleep(timeout) => {
                // The daemon may have committed the request without delivering its response.
                self.disconnect_tx.send_replace(true);
                Err(RpcError::TimedOut)
            }
        };
        self.pending
            .lock()
            .expect("pending mutex poisoned")
            .remove(&id);
        response
    }

    pub(super) async fn disconnected(&mut self) {
        if *self.disconnect_rx.borrow() {
            return;
        }
        while self.disconnect_rx.changed().await.is_ok() {
            if *self.disconnect_rx.borrow() {
                return;
            }
        }
    }

    pub(super) async fn close(self) {
        drop(self.write_tx);
        self.reader_task.abort();
        self.writer_task.abort();
        let _ = self.reader_task.await;
        let _ = self.writer_task.await;
    }
}

/// Where a daemon event goes once it reaches the bridge.
// Unboxed like `UiEvent` itself: every daemon event passes through here.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
enum EventRoute {
    Emit(UiEvent),
    MembershipChanged,
}

fn translate_server_event(event: ServerEvent) -> EventRoute {
    match event {
        ServerEvent::AgentStateChanged {
            workspace_id,
            pane_id,
            state,
        } => EventRoute::Emit(UiEvent::AgentStateChanged {
            workspace_id,
            pane_id,
            state,
        }),
        ServerEvent::WorkspaceRuntimeUpdated {
            workspace_id,
            bound_ports,
            containers,
            git_status,
            git_branch,
        } => EventRoute::Emit(UiEvent::WorkspaceRuntimeUpdated {
            workspace_id,
            bound_ports,
            containers,
            git_status,
            git_branch,
        }),
        ServerEvent::ProjectSetupChanged {
            root_dir,
            assignments,
        } => EventRoute::Emit(UiEvent::ProjectSetupChanged {
            root_dir,
            assignments,
        }),
        ServerEvent::WorkspaceMembershipChanged => EventRoute::MembershipChanged,
        other => EventRoute::Emit(UiEvent::ServerEvent(other)),
    }
}

/// Drops all pending waiters so in-flight RPC calls immediately see Disconnected.
fn fail_pending(pending: &PendingMap, disconnect: &watch::Sender<bool>) {
    pending.lock().expect("pending mutex poisoned").clear();
    let _ = disconnect.send(true);
}

fn spawn_writer(
    mut writer: IpcWriteHalf,
    mut write_rx: mpsc::UnboundedReceiver<Request>,
    pending: PendingMap,
    disconnect: watch::Sender<bool>,
) -> TokioJoinHandle<()> {
    tokio::spawn(async move {
        while let Some(req) = write_rx.recv().await {
            if let Err(err) = write_frame(&mut writer, &req).await {
                debug!(error = %err, "bridge write_frame failed");
                break;
            }
        }
        fail_pending(&pending, &disconnect);
    })
}

fn spawn_reader(
    mut reader: IpcReadHalf,
    sink: Arc<dyn UiEventSink>,
    pending: PendingMap,
    disconnect: watch::Sender<bool>,
    membership: Arc<Notify>,
) -> TokioJoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match read_frame::<_, ServerMessage>(&mut reader).await {
                Ok(Some(ServerMessage::Event(event))) => match translate_server_event(event) {
                    EventRoute::Emit(event) => sink.emit(event),
                    EventRoute::MembershipChanged => membership.notify_one(),
                },
                Ok(Some(ServerMessage::Response { id, result })) => {
                    let tx = pending.lock().expect("pending mutex poisoned").remove(&id);
                    if let Some(tx) = tx {
                        let _ = tx.send(result);
                    }
                }
                Ok(None) => {
                    debug!("daedalusd socket closed cleanly");
                    break;
                }
                Err(err) => {
                    warn!(kind = ?std::mem::discriminant(&err), "daedalusd read_frame failed");
                    break;
                }
            }
        }
        fail_pending(&pending, &disconnect);
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{NoopSink, ipc_pair};
    use super::*;

    #[tokio::test]
    async fn advertised_actions_send_one_typed_request_with_a_session_and_mutation_id() {
        use daedalus_proto::actions_v2::{ActionReply, ActionRequest, EventCursor};
        let (stream, mut peer) = ipc_pair().await;
        let mut conn = RpcConnection::new(stream, Arc::new(NoopSink));
        conn.capabilities.action_v2_ids = vec!["terminal.send_bytes".into()];
        let pane_id = daedalus_proto::PaneId::new();
        let (response, ()) = tokio::join!(
            conn.call(ClientMessage::SendInput {
                pane_id,
                data: vec![0x0b]
            }),
            async {
                let req: Request = read_frame(&mut peer).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(call) = req.payload else {
                    panic!("expected advertised action, received {:?}", req.payload);
                };
                assert_eq!(
                    call.request,
                    ActionRequest::TerminalBytes {
                        pane_id,
                        data: vec![0x0b]
                    }
                );
                assert!(call.session_id.is_some());
                assert!(call.request_id.is_some());
                write_frame(
                    &mut peer,
                    &ServerMessage::Response {
                        id: req.id,
                        result: Ok(ResponsePayload::ActionV2(Box::new(ActionReply {
                            result: ResponsePayload::Ok.into(),
                            cursor: EventCursor {
                                epoch: uuid::Uuid::new_v4(),
                                sequence: 1,
                            },
                        }))),
                    },
                )
                .await
                .unwrap();
            },
        );
        assert_eq!(response.unwrap(), ResponsePayload::Ok);
        conn.close().await;
    }

    #[tokio::test]
    async fn a_peer_that_stays_open_without_reply_invalidates_the_connection() {
        let (client_stream, mut peer) = ipc_pair().await;
        let mut conn = RpcConnection::new(client_stream, Arc::new(NoopSink));

        let (response, request) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                conn.call_with_timeout(ClientMessage::Ping, Duration::from_millis(50)),
                read_frame::<_, Request>(&mut peer),
            )
        })
        .await
        .expect("the first RPC must reach the peer and then time out");
        assert_eq!(request.unwrap().unwrap().payload, ClientMessage::Ping);
        assert!(matches!(response, Err(RpcError::TimedOut)));
        assert!(conn.pending.lock().unwrap().is_empty());
        conn.disconnected().await;
        assert!(matches!(
            conn.call(ClientMessage::Ping).await,
            Err(RpcError::Disconnected)
        ));
        conn.close().await;
        assert!(read_frame::<_, Request>(&mut peer).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rpc_call_fails_immediately_when_disconnected_before_or_during_call() {
        // Case 1: peer closes before `call()` is invoked
        let (client_stream, server_stream) = ipc_pair().await;
        let mut conn = RpcConnection::new(client_stream, Arc::new(NoopSink));
        drop(server_stream);

        tokio::time::timeout(Duration::from_secs(2), conn.disconnected())
            .await
            .expect("expected connection to notice peer EOF");

        let res = tokio::time::timeout(Duration::from_secs(2), conn.call(ClientMessage::Ping))
            .await
            .expect("call() deadlocked after disconnect");
        assert!(matches!(res, Err(RpcError::Disconnected)));
        assert!(conn.pending.lock().unwrap().is_empty());
        conn.close().await;

        // Case 2: peer closes while `call()` is awaiting a response
        let (client_stream, mut server_stream) = ipc_pair().await;
        let conn = RpcConnection::new(client_stream, Arc::new(NoopSink));

        let peer_task = tokio::spawn(async move {
            // Read the request so it's definitely in flight, then drop without replying.
            let _req: Option<Request> = read_frame(&mut server_stream).await.unwrap();
            drop(server_stream);
        });

        let res = tokio::time::timeout(Duration::from_secs(2), conn.call(ClientMessage::Ping))
            .await
            .expect("call() deadlocked when peer dropped mid-RPC");
        assert!(matches!(res, Err(RpcError::Disconnected)));
        peer_task.await.unwrap();
        assert!(conn.pending.lock().unwrap().is_empty());
        conn.close().await;
    }

    #[test]
    fn membership_changes_wake_the_session_instead_of_reaching_the_ui() {
        assert!(matches!(
            translate_server_event(ServerEvent::WorkspaceMembershipChanged),
            EventRoute::MembershipChanged
        ));
    }

    #[test]
    fn known_events_get_their_own_ui_event_and_the_rest_pass_through() {
        let root_dir = std::path::PathBuf::from("/tmp/project");
        assert!(matches!(
            translate_server_event(ServerEvent::ProjectSetupChanged {
                root_dir: root_dir.clone(),
                assignments: Vec::new(),
            }),
            EventRoute::Emit(UiEvent::ProjectSetupChanged { root_dir: dir, assignments })
                if dir == root_dir && assignments.is_empty()
        ));
        let pane_id = daedalus_proto::PaneId::new();
        assert!(matches!(
            translate_server_event(ServerEvent::ResyncRequired { pane_id }),
            EventRoute::Emit(UiEvent::ServerEvent(ServerEvent::ResyncRequired { pane_id: id }))
                if id == pane_id
        ));
    }
}
