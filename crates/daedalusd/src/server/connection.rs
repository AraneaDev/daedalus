use super::action_auth::Credentials;
use super::dispatch_request;
use super::outbound::{Outbound, OutboundFrame};
use super::subscription::{SubscriberExit, Subscription, forward_subscriber_events};
use crate::watch_flag::wait_until_set;

use crate::registry::Registry;
use crate::registry::client_local::DesktopRegistration;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::client_local::ClientType;
use daedalus_proto::transport::{IpcReadHalf, IpcStream, IpcWriteHalf};
use daedalus_proto::{
    ClientMessage, CodecError, MAX_FRAME_SIZE, ProtoError, Request, ResponsePayload, ServerEvent,
    ServerMessage, encode_frame, read_frame, read_frame_with_limit, write_frame,
};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;
use tracing::{debug, warn};

const CLIENT_OUTBOUND_CAPACITY: usize = 256;
const CLIENT_OUTBOUND_BYTES: usize = 2 * (MAX_FRAME_SIZE + 4);
pub(super) const MIN_RPC_HANDSHAKE_FRAME_LIMIT: usize = 64 * 1024;
// Space for the MessagePack headers, field names, variant, and request ID.
const RPC_AUTHENTICATE_OVERHEAD: usize = 128;

pub(super) async fn authenticate_connection<S>(
    stream: &mut S,
    credentials: &Credentials,
    shutdown: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> Result<Option<ActionOrigin>, CodecError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if let Some(origin) = credentials.default_ipc_origin() {
        return Ok(Some(origin));
    }
    let handshake_frame_limit = credentials
        .longest_ipc_token_len()
        .saturating_add(RPC_AUTHENTICATE_OVERHEAD)
        .max(MIN_RPC_HANDSHAKE_FRAME_LIMIT);
    let handshake = async {
        while let Some(request) =
            read_frame_with_limit::<_, Request>(stream, handshake_frame_limit).await?
        {
            let origin = match request.payload {
                ClientMessage::Authenticate { token } => credentials.authenticate_ipc(&token),
                _ => Err(ProtoError::Unauthorized("authentication required".into())),
            };
            let (origin, result) = match origin {
                Ok(origin) => (Some(origin), Ok(ResponsePayload::Ok)),
                Err(error) => (None, Err(error)),
            };
            write_frame(
                stream,
                &ServerMessage::Response {
                    id: request.id,
                    result,
                },
            )
            .await?;
            if origin.is_some() {
                return Ok(origin);
            }
        }
        Ok(None)
    };
    tokio::select! {
        biased;
        _ = wait_until_set(shutdown) => Ok(None),
        _ = tokio::time::sleep_until(deadline) => {
            Err(CodecError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "RPC authentication timed out",
            )))
        }
        result = handshake => result,
    }
}

pub(super) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let byte_a = a.get(i).copied().unwrap_or(0);
        let byte_b = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(byte_a ^ byte_b);
    }
    diff == 0
}

pub(super) fn must_finish_during_shutdown(payload: &ClientMessage) -> bool {
    use daedalus_proto::actions_v2::ActionRequest;

    match payload {
        ClientMessage::CreateWorktreeWorkspace { .. } => true,
        ClientMessage::CloseWorkspace {
            compose_down,
            remove_worktree,
            ..
        } => *compose_down || *remove_worktree,
        ClientMessage::ExecuteActionV2(call) => match &call.request {
            ActionRequest::CreateWorktree { .. } => true,
            ActionRequest::CloseWorkspace {
                compose_down,
                remove_worktree,
                ..
            } => *compose_down || *remove_worktree,
            _ => false,
        },
        _ => false,
    }
}

/// State a single RPC connection carries between its requests.
struct ConnState {
    registry: Arc<Registry>,
    credentials: Arc<Credentials>,
    filter: Arc<Subscription>,
    origin: ActionOrigin,
    local_registration: Option<DesktopRegistration>,
}

pub(super) async fn handle_client(
    mut stream: IpcStream,
    registry: Arc<Registry>,
    credentials: Arc<Credentials>,
    mut shutdown: watch::Receiver<bool>,
    auth_deadline: Instant,
) {
    let origin = match authenticate_connection(
        &mut stream,
        &credentials,
        &mut shutdown,
        auth_deadline,
    )
    .await
    {
        Ok(Some(origin)) => origin,
        Ok(None) => return,
        Err(error) => {
            debug!(kind = ?std::mem::discriminant(&error), "RPC authentication ended");
            return;
        }
    };
    let (reader, writer) = stream.into_split();
    let (out_tx, out_rx) = Outbound::channel(CLIENT_OUTBOUND_CAPACITY, CLIENT_OUTBOUND_BYTES);
    let filter = Arc::new(Subscription::default());
    let (done_tx, done_rx) = watch::channel(false);
    let (lag_tx, reader_lag) = watch::channel(false);
    let writer_lag = reader_lag.clone();
    let reader_shutdown = shutdown.clone();
    let event_lag = lag_tx.clone();
    let writer_closed = lag_tx.clone();

    let writer_fut = writer_task(writer, out_rx, writer_lag, writer_closed);

    let event_rx = registry.subscribe_events();
    let sub_out_tx = out_tx.clone();
    let sub_filter = Arc::clone(&filter);
    let event_fut = event_task(event_rx, sub_out_tx, sub_filter, event_lag, done_rx);

    let reader_fut = reader_task(
        reader,
        out_tx,
        done_tx,
        reader_shutdown,
        reader_lag,
        ConnState {
            registry,
            credentials,
            filter,
            origin,
            local_registration: None,
        },
    );

    let output_fut = async move {
        // Drop the outbound receiver on shutdown so dispatch can finish even
        // when the peer is stalled and the outbound queue is full.
        tokio::select! {
            biased;
            _ = wait_until_set(&mut shutdown) => {}
            _ = async { tokio::join!(writer_fut, event_fut); } => {}
        }
    };
    tokio::join!(reader_fut, output_fut);
    drop(lag_tx);
}

async fn writer_task(
    mut writer: IpcWriteHalf,
    mut out_rx: mpsc::Receiver<OutboundFrame>,
    mut writer_lag: watch::Receiver<bool>,
    writer_closed: watch::Sender<bool>,
) {
    let write_messages = async {
        while let Some(frame) = out_rx.recv().await {
            let result = async {
                writer.write_all(&frame.bytes).await?;
                writer.flush().await
            }
            .await;
            if let Err(error) = result {
                debug!(%error, "client write failed");
                break;
            }
        }
    };
    tokio::select! {
        biased;
        _ = wait_until_set(&mut writer_lag) => {}
        _ = write_messages => {}
    };
    drop(out_rx);
    writer_closed.send_replace(true);
}

async fn event_task(
    event_rx: broadcast::Receiver<ServerEvent>,
    sub_out_tx: Outbound,
    sub_filter: Arc<Subscription>,
    event_lag: watch::Sender<bool>,
    mut done_rx: watch::Receiver<bool>,
) {
    tokio::select! {
        exit = forward_subscriber_events(event_rx, sub_out_tx, sub_filter) => {
            if exit == SubscriberExit::Lagged {
                event_lag.send_replace(true);
            }
        }
        _ = wait_until_set(&mut done_rx) => {}
    }
}

async fn reader_task(
    mut reader: IpcReadHalf,
    out_tx: Outbound,
    done_tx: watch::Sender<bool>,
    mut reader_shutdown: watch::Receiver<bool>,
    mut reader_lag: watch::Receiver<bool>,
    mut state: ConnState,
) {
    loop {
        // Stop intake on shutdown or subscription lag, including partial frames.
        let frame = tokio::select! {
            biased;
            _ = wait_until_set(&mut reader_shutdown) => break,
            _ = wait_until_set(&mut reader_lag) => break,
            frame = read_frame::<_, Request>(&mut reader) => frame,
        };
        match frame {
            Ok(Some(req)) => {
                let finish_during_shutdown = must_finish_during_shutdown(&req.payload);
                let dispatch = dispatch_connection_message(&mut state, req.payload);
                let result = if finish_during_shutdown {
                    // Blocking Git and Compose commands can outlive their await.
                    // Let the registry settle their effects before shutting down.
                    dispatch.await
                } else {
                    tokio::select! {
                        biased;
                        _ = wait_until_set(&mut reader_shutdown) => break,
                        result = dispatch => result,
                    }
                };
                let frame = match encode_rpc_response(req.id, result) {
                    Ok(frame) => frame,
                    Err(error) => {
                        debug!(kind = ?std::mem::discriminant(&error), "client response encoding failed");
                        break;
                    }
                };
                if !out_tx.send(frame).await {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                warn!(kind = ?std::mem::discriminant(&e), "client protocol error; disconnecting");
                break;
            }
        }
    }
    let _ = done_tx.send(true);
    drop(out_tx);
}

/// Answers the messages that read or change this connection's own state,
/// and hands everything else to the shared router.
async fn dispatch_connection_message(
    state: &mut ConnState,
    payload: ClientMessage,
) -> Result<ResponsePayload, ProtoError> {
    match payload {
        ClientMessage::Authenticate { token } => {
            state
                .credentials
                .authenticate_ipc(&token)
                .map(|authenticated| {
                    state.origin = authenticated;
                    ResponsePayload::Ok
                })
        }
        ClientMessage::RegisterDesktopClient { session_id } => {
            if state.local_registration.is_some() {
                Err(ProtoError::InvalidRequest(
                    "This connection already owns a client session.".into(),
                ))
            } else {
                state
                    .registry
                    .register_desktop(session_id)
                    .map(|registration| {
                        state.local_registration = Some(registration);
                        ResponsePayload::Ok
                    })
            }
        }
        ClientMessage::LocalClient(command) => match &state.local_registration {
            Some(registration) => state
                .registry
                .client_local_command(registration.owner, ClientType::Desktop, command)
                .await
                .map(ResponsePayload::LocalClient),
            None => Err(ProtoError::Unauthorized(
                "Register this desktop connection first.".into(),
            )),
        },
        other => dispatch_request(&state.registry, &state.filter, other, state.origin).await,
    }
}

pub(super) fn encode_rpc_response(
    id: u64,
    result: Result<ResponsePayload, ProtoError>,
) -> Result<Box<[u8]>, CodecError> {
    match encode_frame(&ServerMessage::Response { id, result }) {
        Err(CodecError::FrameTooLarge(bytes)) => {
            debug!(bytes, "client response exceeds the frame size");
            encode_frame(&ServerMessage::Response {
                id,
                result: Err(ProtoError::IoError(
                    "The daemon reply exceeded the frame size. Check the current state before retrying."
                        .into(),
                )),
            })
        }
        encoded => encoded,
    }
}
