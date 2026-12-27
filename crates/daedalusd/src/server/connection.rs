use super::action_auth::{Credentials, Grant, agent_scope_allows, sends_as_person};
use super::dispatch_request;
use super::outbound::{Outbound, OutboundFrame};
use super::subscription::{SubscriberExit, Subscription, forward_subscriber_events};
use crate::watch_flag::wait_until_set;

use crate::registry::Registry;
use crate::registry::client_local::DesktopRegistration;
use daedalus_proto::actions_v2::client_local::ClientType;
use daedalus_proto::transport::{IpcReadHalf, IpcStream};
use daedalus_proto::{
    ClientMessage, CodecError, MAX_FRAME_SIZE, ProtoError, Request, ResponsePayload, ServerEvent,
    ServerMessage, encode_frame, read_frame, read_frame_with_limit, write_frame,
};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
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
) -> Result<Option<Grant>, CodecError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if let Some(origin) = credentials.default_ipc_origin() {
        return Ok(Some(Grant::full(origin)));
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
                ClientMessage::Authenticate { token } => credentials.grant_ipc(&token),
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

pub(super) fn must_finish_during_shutdown(payload: &ClientMessage) -> bool {
    use daedalus_proto::actions_v2::ActionRequest;

    match payload {
        ClientMessage::ConfirmMachineCommit { .. }
        | ClientMessage::CreatePreviewedWorktreeV2 { .. }
        | ClientMessage::CreatePreviewedWorktree { .. }
        | ClientMessage::CreateWorktreeWorkspace { .. }
        | ClientMessage::CloseWorkspaceGroup { .. } => true,
        ClientMessage::CloseWorkspace {
            compose_down,
            remove_worktree,
            remove_clean_team_worktrees,
            ..
        } => *compose_down || *remove_worktree || *remove_clean_team_worktrees,
        ClientMessage::ExecuteActionV2(call) => match &call.request {
            ActionRequest::CreateWorktree { .. } | ActionRequest::CommitAll { .. } => true,
            ActionRequest::CloseWorkspace {
                compose_down,
                remove_worktree,
                remove_clean_team_worktrees,
                ..
            } => *compose_down || *remove_worktree || *remove_clean_team_worktrees,
            _ => false,
        },
        _ => false,
    }
}

/// State a single RPC connection carries between its requests.
struct ConnState {
    upload: Option<super::machine_file::Upload>,
    registry: Arc<Registry>,
    credentials: Arc<Credentials>,
    filter: Arc<Subscription>,
    grant: Grant,
    local_socket: bool,
    #[cfg(windows)]
    named_pipe: bool,
    local_registration: Option<DesktopRegistration>,
    #[cfg(unix)]
    pending_commit: Option<super::machine_commit::Review>,
    pending_command: Option<super::machine_command::Review>,
}

pub(super) async fn handle_client(
    mut stream: IpcStream,
    registry: Arc<Registry>,
    credentials: Arc<Credentials>,
    mut shutdown: watch::Receiver<bool>,
    auth_deadline: Instant,
) {
    let grant = match authenticate_connection(
        &mut stream,
        &credentials,
        &mut shutdown,
        auth_deadline,
    )
    .await
    {
        Ok(Some(grant)) => grant,
        Ok(None) => return,
        Err(error) => {
            debug!(kind = ?std::mem::discriminant(&error), "RPC authentication ended");
            return;
        }
    };
    let local_socket = cfg!(unix) && !matches!(&stream, IpcStream::Tcp(_));
    #[cfg(windows)]
    let named_pipe = matches!(&stream, IpcStream::NamedPipeServer(_));

    let filter = Arc::new(Subscription::default());
    let mut state = ConnState {
        registry: registry.clone(),
        credentials: credentials.clone(),
        filter: filter.clone(),
        grant,
        local_socket,
        #[cfg(windows)]
        named_pipe,
        local_registration: None,
        upload: None,
        pending_command: None,
        #[cfg(unix)]
        pending_commit: None,
    };
    let first = tokio::select! {
        biased;
        _ = wait_until_set(&mut shutdown) => return,
        request = initial_request(&mut stream, &mut state) => match request {
            Ok(Some(request)) => request,
            _ => return,
        },
    };
    let (out_tx, out_rx) = Outbound::channel(CLIENT_OUTBOUND_CAPACITY, CLIENT_OUTBOUND_BYTES);
    let (reader, writer) = stream.into_split();
    let (done_tx, done_rx) = watch::channel(false);
    let (lag_tx, reader_lag) = watch::channel(false);
    let writer_lag = reader_lag.clone();
    let reader_shutdown = shutdown.clone();
    let event_lag = lag_tx.clone();
    let writer_closed = lag_tx.clone();

    let (active_tx, active_rx) = watch::channel(state.grant);
    let writer_fut = writer_task(
        writer,
        out_rx,
        writer_lag,
        writer_closed,
        credentials.clone(),
        active_rx,
    );

    let event_rx = registry.subscribe_events();
    let sub_out_tx = out_tx.clone();
    let sub_filter = Arc::clone(&filter);
    let event_fut = event_task(event_rx, sub_out_tx, sub_filter, event_lag, done_rx);

    let reader_fut = reader_task(
        (reader, first),
        out_tx,
        done_tx,
        reader_shutdown,
        reader_lag,
        active_tx,
        state,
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
    mut writer: impl AsyncWrite + Unpin,
    mut out_rx: mpsc::Receiver<OutboundFrame>,
    mut writer_lag: watch::Receiver<bool>,
    writer_closed: watch::Sender<bool>,
    credentials: Arc<Credentials>,
    active: watch::Receiver<Grant>,
) {
    let write_messages = async {
        while let Some(frame) = out_rx.recv().await {
            // Subscriptions can outlive the last incoming request. Stop even
            // queued events when a named owner credential has been rotated.
            if credentials.revalidate(*active.borrow()).is_err() {
                break;
            }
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

#[cfg(test)]
pub(super) fn check_owner_stream(credentials: Arc<Credentials>, grant: Grant, expected: usize) {
    use tokio::io::AsyncReadExt;
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let (writer, mut reader) = tokio::io::duplex(128);
            let (tx, rx) = Outbound::channel(2, 128);
            assert!(tx.send(Box::new([1u8])).await);
            drop(tx);
            let (lag, stopped) = watch::channel(false);
            let (_guard, active) = watch::channel(grant);
            writer_task(writer, rx, stopped, lag, credentials, active).await;
            assert_eq!(reader.read(&mut [0]).await.unwrap(), expected);
        });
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

// SSH relays verify the authenticated peer with Ping. Allow exclusive
// protocols here, before subscriptions or another writer can own the socket.
async fn initial_request(
    stream: &mut IpcStream,
    state: &mut ConnState,
) -> Result<Option<Request>, CodecError> {
    while let Some(req) = read_frame::<_, Request>(stream).await? {
        match req.payload {
            // Daemons with no shared secret accept an optional explicit
            // owner login after the default local handshake.
            ClientMessage::Ping | ClientMessage::Authenticate { .. } => {
                let result = dispatch_connection_message(state, req.payload).await;
                let failed = result.is_err();
                write_frame(stream, &ServerMessage::Response { id: req.id, result }).await?;
                if failed {
                    return Ok(None);
                }
            }
            ClientMessage::ReviewForward {
                machine,
                local,
                remote,
            } => {
                super::forward::stream(
                    stream,
                    &state.registry,
                    &state.credentials,
                    state.grant,
                    req.id,
                    machine,
                    (local, remote),
                )
                .await?;
                return Ok(None);
            }
            ClientMessage::ReviewMachineStream(command) => {
                super::machine_command::stream(
                    stream,
                    &state.registry,
                    &state.credentials,
                    state.grant,
                    req.id,
                    command,
                )
                .await?;
                return Ok(None);
            }
            _ => return Ok(Some(req)),
        }
    }
    Ok(None)
}

async fn reader_task(
    (reader, first): (IpcReadHalf, Request),
    out_tx: Outbound,
    done_tx: watch::Sender<bool>,
    mut reader_shutdown: watch::Receiver<bool>,
    mut reader_lag: watch::Receiver<bool>,
    active: watch::Sender<Grant>,
    mut state: ConnState,
) {
    let mut first = Some(first);
    let mut reader = BufReader::with_capacity(1, reader);
    loop {
        // Stop intake on shutdown or subscription lag, including partial frames.
        let deadline = state.upload.as_ref().map(|u| u.deadline);
        let frame = tokio::select! {
            biased;
            _ = async { if let Some(at) = deadline { tokio::time::sleep_until(at).await } }, if deadline.is_some() => break,
            _ = wait_until_set(&mut reader_shutdown) => break,
            _ = wait_until_set(&mut reader_lag) => break,
            frame = async {
                if let Some(req) = first.take() {
                    Ok(Some(req))
                } else {
                    read_frame::<_, Request>(&mut reader).await
                }
            } => frame,
        };
        match frame {
            Ok(Some(req)) => {
                let finish_during_shutdown = must_finish_during_shutdown(&req.payload);
                let reauthenticating = matches!(req.payload, ClientMessage::Authenticate { .. });
                let exclusive = matches!(
                    req.payload,
                    ClientMessage::ConfirmMachineCommand { .. }
                        | ClientMessage::StartShellAgent { .. }
                        | ClientMessage::SendObserved { .. }
                );
                let publishing = matches!(
                    req.payload,
                    ClientMessage::MachineFile(daedalus_proto::machine_file::Request {
                        operation: daedalus_proto::machine_file::Operation::Commit { .. }
                            | daedalus_proto::machine_file::Operation::Replace { .. },
                        ..
                    })
                );
                let dispatch = dispatch_connection_message(&mut state, req.payload);
                let result = if finish_during_shutdown {
                    // Blocking Git and Compose commands can outlive their await.
                    // Let the registry settle their effects before shutting down.
                    dispatch.await
                } else {
                    tokio::select! {
                        biased;
                        _ = wait_until_set(&mut reader_shutdown) => break,
                        // EOF or a read error cancels guarded work. File writes allow
                        // pipelining, so leave a queued byte for the next frame.
                        true = async {
                            match reader.fill_buf().await {
                                Ok(bytes) => exclusive || bytes.is_empty(),
                                Err(_) => true,
                            }
                        }, if exclusive || publishing => break,
                        _ = wait_until_set(&mut reader_lag), if exclusive || publishing => break,
                        result = dispatch => result,
                    }
                };
                // Never accept another request on the previous grant after
                // a failed role change. Flush the refusal before closing.
                let failed_reauthentication = reauthenticating && result.is_err();
                if reauthenticating && result.is_ok() {
                    active.send_replace(state.grant);
                }
                let frame = match encode_rpc_response(req.id, result) {
                    Ok(frame) => frame,
                    Err(error) => {
                        debug!(kind = ?std::mem::discriminant(&error), "client response encoding failed");
                        break;
                    }
                };
                if !out_tx.send(frame).await || failed_reauthentication {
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
    let pending = state.upload.take();
    let review = state.pending_command.take();
    #[cfg(unix)]
    let commit = if matches!(
        payload,
        ClientMessage::Authenticate { .. }
            | ClientMessage::ReviewMachineCommit { .. }
            | ClientMessage::ConfirmMachineCommit { .. }
    ) {
        state.pending_commit.take()
    } else {
        None
    };
    state.credentials.revalidate(state.grant)?;
    if let Some(workspace) = state.grant.workspace
        && !matches!(payload, ClientMessage::Authenticate { .. })
        && !agent_scope_allows(&payload, workspace)
    {
        return Err(ProtoError::Unauthorized(if sends_as_person(&payload) {
            "Only the person can send as the person.".into()
        } else {
            "This agent token only reaches agent and plan actions in its own workspace.".into()
        }));
    }
    if matches!(
        payload,
        ClientMessage::StartShellAgent { .. } | ClientMessage::ResolveShellAgent { .. }
    ) && (!state.local_socket
        || state.grant.origin == daedalus_proto::actions::ActionOrigin::AutomationAuthenticated)
    {
        return Err(ProtoError::Unauthorized(
            "Named shell launches require a local owner connection.".into(),
        ));
    }
    let worktrees = state.grant.origin
        != daedalus_proto::actions::ActionOrigin::AutomationAuthenticated
        && !state
            .registry
            .managed_runner
            .load(std::sync::atomic::Ordering::Acquire);
    let local_worktrees = worktrees && state.local_socket;
    #[cfg(windows)]
    let native = state.named_pipe;
    #[cfg(not(windows))]
    let native = state.local_socket;
    let targets = worktrees
        && (native
            || (state.grant.workspace.is_none()
                && state.grant.origin
                    == daedalus_proto::actions::ActionOrigin::HumanAuthenticated));
    match payload {
        ClientMessage::Job(request) => {
            use daedalus_proto::{JobRequest, actions_v2::ActionKind};
            let registry = &state.registry;
            if registry
                .managed_runner
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(ProtoError::Unauthorized(
                    "Jobs are unavailable in managed sessions.".into(),
                ));
            }
            let owner = state.credentials.job_owner(state.grant, native)?;
            match request {
                JobRequest::Run { workspace, argv } => {
                    let key = registry
                        .run_job(workspace, argv, || {
                            state.credentials.job_owner(state.grant, native)
                        })
                        .await?;
                    registry
                        .record_action(Some(workspace), ActionKind::SpawnPane, state.grant.origin)
                        .await;
                    Ok(ResponsePayload::JobStarted(key))
                }
                JobRequest::Read { key, after } => registry
                    .jobs
                    .read(key, owner, after)
                    .map(ResponsePayload::JobPage),
                JobRequest::Interrupt(key) => {
                    let workspace = registry.jobs.interrupt(key, owner).await?;
                    registry
                        .record_action(Some(workspace), ActionKind::ClosePane, state.grant.origin)
                        .await;
                    Ok(ResponsePayload::Ok)
                }
                JobRequest::Remove(key) => {
                    registry.jobs.remove(key, owner)?;
                    Ok(ResponsePayload::Ok)
                }
            }
        }
        ClientMessage::InboxRead {
            credential,
            request,
        } => {
            state.credentials.check_inbox(state.grant, &credential)?;
            super::inbox_reads::execute(
                &state.registry,
                Arc::clone(&state.credentials),
                state.grant,
                credential,
                request,
            )
            .await
            .map(ResponsePayload::InboxReads)
        }
        ClientMessage::MachineFile(request) => {
            let (response, upload) = super::machine_file::execute_for_connection(
                &state.registry,
                Arc::clone(&state.credentials),
                state.grant,
                request,
                pending,
            )
            .await?;
            state.upload = upload;
            Ok(ResponsePayload::MachineFile(response))
        }
        ClientMessage::Authenticate { token } => {
            let grant = state.credentials.grant_ipc(&token)?;
            if grant != state.grant {
                // Already queued events cannot be narrowed to another workspace.
                if grant.workspace.is_some() {
                    return Err(ProtoError::Unauthorized(
                        "Reconnect with the scoped credential.".into(),
                    ));
                }
                state.filter.unsubscribe().await;
                state.grant = grant;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ExplainDetection { pane_id } if local_worktrees => {
            let pane = state.registry.get_pane(pane_id).await?;
            Ok(ResponsePayload::DetectorReport(
                pane.explain_detection().await?,
            ))
        }
        ClientMessage::ReloadDetectionRules | ClientMessage::FetchDetectionRules
            if local_worktrees =>
        {
            let report = tokio::task::spawn_blocking(move || match payload {
                ClientMessage::FetchDetectionRules => crate::agent_detector::fetch_rules(),
                _ => crate::agent_detector::reload_rules(),
            })
            .await
            .map_err(|_| ProtoError::Internal("Detector update failed.".into()))?
            .map_err(ProtoError::InvalidRequest)?;
            Ok(ResponsePayload::DetectorReport(report))
        }
        ClientMessage::Ping => {
            let mut reply = dispatch_request(
                &state.registry,
                &state.filter,
                ClientMessage::Ping,
                state.grant.origin,
            )
            .await?;
            if let ResponsePayload::Pong(info) = &mut reply {
                #[cfg(unix)]
                {
                    info.machine_commit =
                        super::machine_policy::commit_machine(&state.registry, state.grant);
                }
                info.jobs_supported = !state
                    .registry
                    .managed_runner
                    .load(std::sync::atomic::Ordering::Acquire)
                    && state.credentials.job_owner(state.grant, native).is_ok();
                info.worktree_preview_supported = local_worktrees;
                info.worktree_target_supported = targets;
                info.close_group_supported = targets;
            }
            Ok(reply)
        }
        ClientMessage::PreviewCloseGroup { id } if targets => Ok(
            ResponsePayload::CloseGroupPreview(state.registry.preview_close_group(id).await?),
        ),
        ClientMessage::CloseWorkspaceGroup { preview } if targets => {
            let unverified = state.registry.close_workspace_group(&preview).await?;
            for member in preview.members {
                state
                    .registry
                    .record_action(
                        Some(member.id),
                        daedalus_proto::actions_v2::ActionKind::CloseWorkspace,
                        state.grant.origin,
                    )
                    .await;
            }
            if unverified.is_empty() {
                Ok(ResponsePayload::Ok)
            } else {
                let panes = unverified
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                Ok(ResponsePayload::CloseGroupWarning(format!(
                    "Workspace group closed. The daemon could not confirm that these terminals stopped: {panes}. Check for running processes on the host."
                )))
            }
        }
        ClientMessage::PreviewWorktreeV2 {
            repo_dir,
            branch,
            target,
        } if targets => state
            .registry
            .preview_worktree_target(repo_dir, branch, target)
            .await
            .map(ResponsePayload::WorktreePreviewV2),
        ClientMessage::CreatePreviewedWorktreeV2 {
            repo_dir,
            branch,
            target,
            preview,
            options,
            env,
        } if targets => {
            let provisioned = state
                .registry
                .create_worktree_target(repo_dir, branch, target, preview, env, options)
                .await?;
            state
                .registry
                .record_action(
                    Some(provisioned.workspace_id),
                    daedalus_proto::actions_v2::ActionKind::CreateWorktree,
                    state.grant.origin,
                )
                .await;
            Ok(ResponsePayload::WorktreeProvisioned(provisioned))
        }
        ClientMessage::PreviewWorktree {
            repo_dir,
            branch,
            parent,
        } if local_worktrees => state
            .registry
            .preview_worktree(repo_dir, branch, parent)
            .await
            .map(ResponsePayload::WorktreePreview),
        ClientMessage::CreatePreviewedWorktree {
            repo_dir,
            branch,
            create_branch,
            destination,
            options,
        } if local_worktrees => {
            let provisioned = state
                .registry
                .create_previewed_worktree(repo_dir, branch, create_branch, destination, options)
                .await?;
            state
                .registry
                .record_action(
                    Some(provisioned.workspace_id),
                    daedalus_proto::actions_v2::ActionKind::CreateWorktree,
                    state.grant.origin,
                )
                .await;
            Ok(ResponsePayload::WorktreeProvisioned(provisioned))
        }
        #[cfg(unix)]
        ClientMessage::ReviewMachineCommit {
            machine,
            workspace,
            pane,
            revision,
            message,
        } => {
            let request = super::machine_commit::Request {
                machine,
                workspace,
                pane,
                revision,
                message,
            };
            let (pending, reply) = request
                .prepare(&state.registry, &state.credentials, state.grant)
                .await?;
            state.pending_commit = Some(pending);
            Ok(reply)
        }
        #[cfg(unix)]
        ClientMessage::ConfirmMachineCommit { challenge } => {
            super::machine_commit::confirm(
                &state.registry,
                &state.credentials,
                state.grant,
                commit,
                challenge,
            )
            .await
        }
        ClientMessage::ReviewMachineCommand(command) => {
            let review =
                super::machine_command::Review::prepare(&state.registry, state.grant, command)?;
            let response = review.response();
            state.pending_command = Some(review);
            Ok(response)
        }
        ClientMessage::ConfirmMachineCommand { challenge } => {
            super::machine_command::confirm(&state.registry, state.grant, review, challenge).await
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
        ClientMessage::ExecuteActionV2(call)
            if call.request.id() == "changes.commit_all"
                && (!state.local_socket
                    || state
                        .local_registration
                        .as_ref()
                        .is_none_or(|reg| Some(reg.session_id) != call.session_id)) =>
        {
            Err(ProtoError::Unauthorized(
                "Commit all requires a registered local desktop over a Unix socket.".into(),
            ))
        }
        other => dispatch_request(&state.registry, &state.filter, other, state.grant.origin).await,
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::agent_token::AgentKey;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::WorkspaceId;
    use daedalus_proto::agent_bus::Request as Bus;

    #[cfg(unix)]
    async fn machine_commit_fixture() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        ConnState,
        ClientMessage,
    ) {
        use crate::{
            persistence::StateStore,
            review::{changes, commit::tests::repo},
        };
        use std::{fs, os::unix::fs::PermissionsExt};
        let runtime = tempfile::tempdir().unwrap();
        let dir = runtime.path().canonicalize().unwrap();
        let checkout = repo();
        let root = checkout.path().canonicalize().unwrap();
        for (suffix, body) in [
            (
                "commits",
                serde_json::json!({"machine":"lab","enabled":true}),
            ),
            ("files", serde_json::json!({"machine":"lab","read":[root]})),
        ] {
            let path = dir.join(format!("state.{suffix}.json"));
            fs::write(&path, body.to_string()).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(&dir).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(dir.join("state"))),
        ));
        let workspace = registry
            .create_workspace("Review".into(), root.clone(), Default::default())
            .await
            .unwrap()
            .id;
        let pane = registry
            .spawn_pane(
                workspace,
                daedalus_proto::PaneRole::Agent,
                Some(vec!["/bin/cat".into()]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        let revision = changes::list(&root, Some(&root)).await.unwrap().revision;
        let connection = ConnState {
            registry,
            credentials: Arc::default(),
            filter: Arc::default(),
            grant: Grant::full(daedalus_proto::actions::ActionOrigin::HumanAuthenticated),
            local_socket: false,
            local_registration: None,
            upload: None,
            pending_command: None,
            pending_commit: None,
        };
        (
            runtime,
            checkout,
            connection,
            ClientMessage::ReviewMachineCommit {
                machine: "lab".into(),
                workspace,
                pane,
                revision,
                message: "reviewed".into(),
            },
        )
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_requires_read_and_current_head() {
        use crate::review::commit::tests::{git, state};
        use std::fs;
        let (runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path();
        let policy = runtime.path().join("state.files.json");
        let read = fs::read(&policy).unwrap();
        fs::write(
            &policy,
            serde_json::json!({"machine":"lab","write":[root]}).to_string(),
        )
        .unwrap();
        let dispatch = dispatch_connection_message;
        assert!(matches!(
            dispatch(&mut owner, request.clone()).await,
            Err(ProtoError::Unauthorized(_))
        ));
        fs::write(policy, read).unwrap();
        let grant = owner.grant;
        owner.grant = Grant::full(daedalus_proto::actions::ActionOrigin::DaemonRpc);
        assert!(
            matches!(dispatch(&mut owner,ClientMessage::Ping).await.unwrap(),ResponsePayload::Pong(info) if info.machine_commit.is_none())
        );
        assert!(dispatch(&mut owner, request.clone()).await.is_err());
        owner.grant = grant;
        let ResponsePayload::MachineCommitReview { challenge, .. } =
            dispatch(&mut owner, request).await.unwrap()
        else {
            panic!()
        };
        git(
            root,
            &["commit", "--allow-empty", "--only", "-m", "external"],
        );
        let before = state(root);
        assert!(
            dispatch(
                &mut owner,
                ClientMessage::ConfirmMachineCommit { challenge }
            )
            .await
            .is_err()
        );
        assert_eq!(state(root), before);
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_rechecks_rendered_patches() {
        use crate::review::{
            changes,
            commit::tests::{git, state},
        };
        let (_runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path().canonicalize().unwrap();
        let before = state(&root);
        let dispatch = dispatch_connection_message;
        git(&root, &["config", "diff.noprefix", "false"]);
        let ResponsePayload::MachineCommitReview {
            challenge, changes, ..
        } = dispatch(&mut owner, request).await.unwrap()
        else {
            panic!()
        };
        git(&root, &["config", "diff.noprefix", "true"]);
        assert_eq!(changes, changes::list(&root, Some(&root)).await.unwrap());
        assert!(
            dispatch(
                &mut owner,
                ClientMessage::ConfirmMachineCommit { challenge }
            )
            .await
            .is_err()
        );
        assert_eq!(state(&root), before);
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_prepared_hook_cannot_change_patches() {
        use crate::review::{
            changes,
            commit::tests::{git, state},
        };
        use std::{fs, os::unix::fs::PermissionsExt};
        let (_runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path().canonicalize().unwrap();
        git(&root, &["config", "diff.noprefix", "false"]);
        let hook = root.join(".git/hooks/reference-transaction");
        fs::write(
            &hook,
            r#"#!/bin/sh
if test "$1" = prepared; then git config diff.noprefix true; fi
"#,
        )
        .unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        let before = state(&root);
        let dispatch = dispatch_connection_message;
        let ResponsePayload::MachineCommitReview {
            challenge, changes, ..
        } = dispatch(&mut owner, request).await.unwrap()
        else {
            panic!()
        };
        let result = dispatch(
            &mut owner,
            ClientMessage::ConfirmMachineCommit { challenge },
        )
        .await;
        assert_eq!(git(&root, &["config", "diff.noprefix"]), "true");
        assert!(result.is_err());
        assert_eq!(state(&root), before);
        assert_eq!(changes, changes::list(&root, Some(&root)).await.unwrap());
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_prepared_hook_revocation_aborts() {
        use crate::review::commit::tests::{git, state};
        use std::{fs, os::unix::fs::PermissionsExt};
        let (runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path();
        let policy = runtime.path().join("state.commits.json");
        let hooks = runtime.path().join("hooks");
        fs::create_dir(&hooks).unwrap();
        git(root, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let hook = hooks.join("reference-transaction");
        fs::write(
            &hook,
            format!(
                "#!/bin/sh\nif test \"$1\" = prepared; then rm '{}'; fi\n",
                policy.display()
            ),
        )
        .unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        let before = state(root);
        let dispatch = dispatch_connection_message;
        let ResponsePayload::MachineCommitReview { challenge, .. } =
            dispatch(&mut owner, request).await.unwrap()
        else {
            panic!()
        };
        let result = dispatch(
            &mut owner,
            ClientMessage::ConfirmMachineCommit { challenge },
        )
        .await;
        assert!(!policy.exists());
        assert!(result.is_err());
        assert_eq!(state(root), before);
        assert!(!root.join(".git/refs/heads/main.lock").exists());
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_once() {
        use crate::review::commit::tests::git;
        let (_runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path();
        let remote = tempfile::tempdir().unwrap();
        git(
            root,
            &["clone", "--bare", ".", remote.path().to_str().unwrap()],
        );
        git(
            root,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        let before = git(remote.path(), &["rev-parse", "HEAD"]);
        let dispatch = dispatch_connection_message;
        assert!(
            matches!(dispatch(&mut owner,ClientMessage::Ping).await.unwrap(),ResponsePayload::Pong(info) if info.machine_commit.as_deref()==Some("lab"))
        );
        let ResponsePayload::MachineCommitReview {
            challenge,
            patches,
            checkout,
            ..
        } = dispatch(&mut owner, request).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(checkout, root.canonicalize().unwrap());
        assert_eq!(patches.len(), 4);
        let confirm = ClientMessage::ConfirmMachineCommit { challenge };
        let mut other = ConnState {
            registry: owner.registry.clone(),
            credentials: owner.credentials.clone(),
            filter: Arc::default(),
            grant: owner.grant,
            local_socket: false,
            local_registration: None,
            upload: None,
            pending_command: None,
            pending_commit: None,
        };
        assert!(dispatch(&mut other, confirm.clone()).await.is_err());
        assert!(
            matches!(dispatch(&mut owner,confirm.clone()).await.unwrap(),ResponsePayload::MachineCommitted{id} if id==git(root,&["rev-parse","HEAD"]))
        );
        assert!(dispatch(&mut owner, confirm).await.is_err());
        assert_eq!(git(root, &["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(git(remote.path(), &["rev-parse", "HEAD"]), before);
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_commit_stale_or_revoked() {
        use crate::review::commit::tests::state;
        use std::{fs, os::unix::fs::PermissionsExt};
        let (runtime, repo, mut owner, request) = machine_commit_fixture().await;
        let root = repo.path();
        let before = state(root);
        let policy = runtime.path().join("state.commits.json");
        let dispatch = dispatch_connection_message;
        let ResponsePayload::MachineCommitReview { challenge, .. } =
            dispatch(&mut owner, request.clone()).await.unwrap()
        else {
            panic!()
        };
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(60)).await;
        tokio::time::resume();
        assert!(
            dispatch(
                &mut owner,
                ClientMessage::ConfirmMachineCommit { challenge }
            )
            .await
            .is_err()
        );
        assert_eq!(state(root), before);
        for action in [
            "echo changed > \"$1\"".to_owned(),
            "echo changed > a".into(),
            format!("rm '{}'", policy.display()),
        ] {
            let hook = root.join(".git/hooks/commit-msg");
            fs::write(&hook, format!("#!/bin/sh\n{action}\n")).unwrap();
            fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
            let ResponsePayload::MachineCommitReview { challenge, .. } =
                dispatch(&mut owner, request.clone()).await.unwrap()
            else {
                panic!()
            };
            assert!(
                dispatch(
                    &mut owner,
                    ClientMessage::ConfirmMachineCommit { challenge }
                )
                .await
                .is_err()
            );
            assert_eq!(state(root), before);
            fs::write(root.join("a"), "complete").unwrap();
        }
        assert!(!policy.exists());
        owner.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn job_rpc_requires_the_same_terminal_grant() {
        use daedalus_proto::JobRequest;
        let mut credentials = Credentials::shared(Some("shared".into()));
        credentials
            .configure_roles(Some("human".into()), None)
            .unwrap();
        let (_dir, mut state, workspace, _) = inbox_viewer(Arc::new(credentials), "shared").await;
        state.local_socket = false;
        let run = || {
            ClientMessage::Job(JobRequest::Run {
                workspace,
                argv: vec!["/bin/sh".into(), "-c".into(), ":".into()],
            })
        };
        let ResponsePayload::Pong(info) =
            dispatch_connection_message(&mut state, ClientMessage::Ping)
                .await
                .unwrap()
        else {
            panic!()
        };
        assert!(info.jobs_supported);
        let ResponsePayload::JobStarted(key) = dispatch_connection_message(&mut state, run())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(Some(key.instance), info.daemon_epoch);
        let read = || ClientMessage::Job(JobRequest::Read { key, after: 0 });
        state.grant = state.credentials.grant_ipc("human").unwrap();
        for request in [
            read(),
            ClientMessage::Job(JobRequest::Interrupt(key)),
            ClientMessage::Job(JobRequest::Remove(key)),
        ] {
            assert!(
                dispatch_connection_message(&mut state, request)
                    .await
                    .is_err()
            );
        }
        let scoped = AgentKey::from_daemon_token(Some("shared"))
            .unwrap()
            .token(workspace);
        state.grant = state.credentials.grant_ipc(&scoped).unwrap();
        assert!(
            dispatch_connection_message(&mut state, run())
                .await
                .is_err()
        );
        state.grant = state.credentials.grant_ipc("shared").unwrap();
        assert!(
            dispatch_connection_message(&mut state, read())
                .await
                .is_ok()
        );
        state
            .registry
            .managed_runner
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(
            dispatch_connection_message(&mut state, run())
                .await
                .is_err()
        );
        state
            .registry
            .managed_runner
            .store(false, std::sync::atomic::Ordering::Release);
        state.credentials = Arc::new(Credentials::default());
        assert!(
            dispatch_connection_message(&mut state, run())
                .await
                .is_err()
        );
        state.local_socket = true;
        assert!(dispatch_connection_message(&mut state, run()).await.is_ok());
        state.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_forward_revoke_idle() {
        use daedalus_proto::{actions::ActionOrigin, rpc::ForwardFrame};
        use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
        use tokio::{io::AsyncReadExt, net::TcpListener};
        let credentials = Arc::new(Credentials::shared(Some("shared".into())));
        let (root, mut state, _, _) = inbox_viewer(credentials, "shared").await;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let policy = root.path().join("state.forwards.json");
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = target.local_addr().unwrap().port();
        for mode in ["shared", "denied", "switch", "revoke"] {
            let allowed = if mode == "denied" { port - 1 } else { port };
            fs::write(
                &policy,
                format!(r#"{{"enabled":true,"machine":"lab","ports":[{allowed}]}}"#),
            )
            .unwrap();
            fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
            let (mut client, peer) = tokio::net::UnixStream::pair().unwrap();
            let mut socket = IpcStream::Unix(peer);
            let session = async {
                initial_request(&mut socket, &mut state).await.unwrap();
                drop(socket);
            };
            let exercise = async {
                let request = Request {
                    id: 1,
                    payload: ClientMessage::ReviewForward {
                        machine: "lab".into(),
                        local: 8000,
                        remote: port,
                    },
                };
                write_frame(&mut client, &request).await.unwrap();
                let Some(ServerMessage::Response { result, .. }) =
                    read_frame(&mut client).await.unwrap()
                else {
                    panic!()
                };
                if matches!(mode, "shared" | "denied") {
                    assert!(result.is_err());
                    return;
                }
                let ResponsePayload::ForwardReview {
                    challenge,
                    local,
                    remote,
                } = result.unwrap()
                else {
                    panic!()
                };
                assert_eq!((local, remote), (8000, port));
                let payload = if mode == "switch" {
                    ClientMessage::ConfirmMachineStream { challenge }
                } else {
                    ClientMessage::ConfirmForward { challenge }
                };
                write_frame(&mut client, &Request { id: 2, payload })
                    .await
                    .unwrap();
                if mode == "revoke" {
                    assert!(matches!(
                        read_frame(&mut client).await.unwrap(),
                        Some(ServerMessage::Response {
                            result: Ok(ResponsePayload::Ok),
                            ..
                        })
                    ));
                    write_frame(&mut client, &ForwardFrame::Open(1))
                        .await
                        .unwrap();
                    let (mut idle, _) = target.accept().await.unwrap();
                    fs::remove_file(&policy).unwrap();
                    assert_eq!(idle.read(&mut [0]).await.unwrap(), 0);
                }
                assert!(
                    read_frame::<_, ServerMessage>(&mut client)
                        .await
                        .unwrap()
                        .is_none()
                );
            };
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(session, exercise);
            })
            .await
            .unwrap();
            state.grant = Grant::full(ActionOrigin::HumanAuthenticated);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_stream_exclusive_review_and_idle_revocation() {
        use daedalus_proto::{actions::ActionOrigin, rpc::MachineCommand};
        use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
        let credentials = Arc::new(Credentials::shared(Some("shared".into())));
        let (root, mut state, _, _) = inbox_viewer(credentials, "shared").await;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let policy = root.path().join("state.commands.json");
        fs::write(&policy, r#"{"enabled":true,"machine":"lab"}"#).unwrap();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        let command = MachineCommand {
            machine: "lab".into(),
            directory: root.path().display().to_string(),
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "touch started; exec sleep 15".into(),
            ],
            timeout_seconds: 10,
        };
        let request = Request {
            id: 1,
            payload: ClientMessage::ReviewMachineStream(command),
        };
        for mode in ["shared", "switch", "revoke"] {
            let (mut client, peer) = tokio::net::UnixStream::pair().unwrap();
            let mut socket = IpcStream::Unix(peer);
            let session = async {
                initial_request(&mut socket, &mut state).await.unwrap();
                drop(socket);
            };
            let exercise = async {
                write_frame(&mut client, &request).await.unwrap();
                let Some(ServerMessage::Response { result, .. }) =
                    read_frame(&mut client).await.unwrap()
                else {
                    panic!()
                };
                if mode == "shared" {
                    assert!(result.is_err());
                    return;
                }
                let ResponsePayload::MachineCommandReview { challenge, .. } = result.unwrap()
                else {
                    panic!()
                };
                let payload = if mode == "switch" {
                    ClientMessage::ConfirmMachineCommand { challenge }
                } else {
                    ClientMessage::ConfirmMachineStream { challenge }
                };
                write_frame(&mut client, &Request { id: 2, payload })
                    .await
                    .unwrap();
                if mode == "revoke" {
                    assert!(matches!(
                        read_frame(&mut client).await.unwrap(),
                        Some(ServerMessage::Response {
                            result: Ok(ResponsePayload::Ok),
                            ..
                        })
                    ));
                    while !root.path().join("started").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    fs::remove_file(&policy).unwrap();
                }
                assert!(
                    read_frame::<_, ServerMessage>(&mut client)
                        .await
                        .unwrap()
                        .is_none()
                );
                assert_eq!(root.path().join("started").exists(), mode == "revoke");
            };
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(session, exercise);
            })
            .await
            .unwrap();
            state.grant = Grant::full(ActionOrigin::HumanAuthenticated);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_permission_rotation() {
        use daedalus_proto::{NamedServer, rpc::MachineCommand};
        use std::{fs, os::unix::fs::PermissionsExt};

        // Isolate the named daemon's runtime directory from parallel tests.
        let Some(root) = std::env::var_os("DAEDALUS_TEST_COMMAND_RUNTIME") else {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "server::connection::tests::machine_permission_rotation",
                ])
                .env("XDG_RUNTIME_DIR", &root)
                .env("DAEDALUS_TEST_COMMAND_RUNTIME", &root)
                .status()
                .unwrap();
            assert!(status.success() && root.join("done").exists());
            return;
        };
        let root = std::path::PathBuf::from(root);
        assert_eq!(daedalus_proto::default_runtime_dir(), root.join("daedalus"));
        let server = NamedServer::new("commands").unwrap();
        for dir in [root.join("daedalus"), server.runtime_dir()] {
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(server.token_path(), uuid::Uuid::new_v4().to_string()).unwrap();
        server.provision_owner(false).unwrap();
        let shared = server.token().unwrap();
        let token = server.owner_token().unwrap();
        let mut credentials = Credentials::shared(Some(shared.clone()));
        credentials.configure_named(server.clone()).unwrap();
        let credentials = Arc::new(credentials);
        let (dir, mut owner, _, _) = inbox_viewer(credentials.clone(), &token).await;
        let (_other_dir, mut other, _, _) = inbox_viewer(credentials, &token).await;
        other.registry = owner.registry.clone();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let policy = dir.path().join("state.commands.json");
        fs::write(&policy, r#"{"enabled":true,"machine":"lab"}"#).unwrap();
        fs::set_permissions(policy, fs::Permissions::from_mode(0o600)).unwrap();
        async fn review(state: &mut ConnState) -> ClientMessage {
            let request = ClientMessage::ReviewMachineCommand(MachineCommand {
                machine: "lab".into(),
                directory: "/".into(),
                argv: vec!["/bin/true".into()],
                timeout_seconds: 1,
            });
            let ResponsePayload::MachineCommandReview { challenge, .. } =
                dispatch_connection_message(state, request).await.unwrap()
            else {
                panic!("expected command review")
            };
            ClientMessage::ConfirmMachineCommand { challenge }
        }
        let confirm = review(&mut owner).await;
        assert!(matches!(
            dispatch_connection_message(&mut other, confirm).await,
            Err(ProtoError::Unauthorized(_))
        ));
        let confirm = review(&mut owner).await;
        for token in [shared, token] {
            dispatch_connection_message(&mut owner, ClientMessage::Authenticate { token })
                .await
                .unwrap();
        }
        assert!(matches!(
            dispatch_connection_message(&mut owner, confirm).await,
            Err(ProtoError::Unauthorized(_))
        ));
        let confirm = review(&mut owner).await;
        server.provision_owner(true).unwrap();
        assert!(matches!(
            dispatch_connection_message(&mut owner, confirm).await,
            Err(ProtoError::Unauthorized(_))
        ));
        assert!(owner.pending_command.is_none());
        fs::write(root.join("done"), b"").unwrap();
    }

    #[cfg(unix)]
    async fn inbox_viewer(
        credentials: Arc<Credentials>,
        token: &str,
    ) -> (
        tempfile::TempDir,
        ConnState,
        WorkspaceId,
        daedalus_proto::rpc::InboxCredential,
    ) {
        use crate::persistence::{StateStore, write_json_atomic};
        use crate::server::inbox_reads::digest;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::acquire(state.clone()).unwrap()),
        ));
        let workspace_id = registry
            .create_workspace("Inbox".into(), dir.path().into(), Default::default())
            .await
            .unwrap()
            .id;
        let key = daedalus_proto::rpc::InboxCredential(format!("dinbox.{}", uuid::Uuid::new_v4()));
        write_json_atomic(
            &state.with_extension("inbox-users.json"),
            &serde_json::json!({uuid::Uuid::new_v4().to_string():digest(&key)}),
        )
        .unwrap();
        let connection = ConnState {
            registry,
            grant: credentials.grant_ipc(token).unwrap(),
            credentials,
            filter: Arc::default(),
            local_socket: true,
            local_registration: None,
            upload: None,
            pending_command: None,
            #[cfg(unix)]
            pending_commit: None,
        };
        (dir, connection, workspace_id, key)
    }

    #[cfg(unix)]
    pub(crate) fn check_queued_owner(server: &daedalus_proto::NamedServer) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let mut credentials = Credentials::shared(Some(server.token().unwrap()));
                credentials.configure_named(server.clone()).unwrap();
                let (_dir, mut viewer, workspace_id, credential) =
                    inbox_viewer(Arc::new(credentials), &server.owner_token().unwrap()).await;
                let (guard, _, _) = viewer.registry.inbox_snapshot(workspace_id).await.unwrap();
                let request = ClientMessage::InboxRead {
                    credential,
                    request: daedalus_proto::rpc::InboxRead::List { workspace_id },
                };
                let pending = dispatch_connection_message(&mut viewer, request);
                tokio::pin!(pending);
                // Poll through the initial grant check while the workspace is locked.
                tokio::select! {
                    biased;
                    _ = &mut pending => panic!("read completed while locked"),
                    _ = std::future::ready(()) => {}
                }
                server.provision_owner(true).unwrap();
                drop(guard);
                assert!(matches!(pending.await, Err(ProtoError::Unauthorized(_))));
            });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inbox_reads_keep_a_hidden_completion_until_cleared() {
        use daedalus_proto::{
            PaneRole, ProgramState,
            rpc::{InboxRead, InboxReceipt},
        };
        let (_dir, mut viewer, workspace_id, key) = inbox_viewer(
            Arc::new(Credentials::shared(Some("shared".into()))),
            "shared",
        )
        .await;
        let script = r#"while read -r state; do printf '\033]7501;%s\007' "$state"; done"#;
        let pane_id = viewer
            .registry
            .spawn_pane(
                workspace_id,
                PaneRole::Agent,
                Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        let pane = viewer.registry.get_pane(pane_id).await.unwrap();
        let report = async |message: &str, expected: Option<ProgramState>| {
            pane.send_input(format!("{message}\r").into_bytes())
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let status = pane.summary().await.unwrap().program_status;
                    if status.map(|s| s.state) == expected {
                        break status;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap()
        };
        let request = |request| ClientMessage::InboxRead {
            credential: key.clone(),
            request,
        };
        let list = || request(InboxRead::List { workspace_id });
        let done = report("state=done:id=a", Some(ProgramState::Done))
            .await
            .unwrap();
        let mark = || {
            request(InboxRead::Mark {
                workspace_id,
                receipt: InboxReceipt::Done {
                    pane_id,
                    revision: done.revision,
                },
            })
        };
        let first = dispatch_connection_message(&mut viewer, mark())
            .await
            .unwrap();
        report("state=blocked:id=b", Some(ProgramState::Blocked)).await;
        assert!(matches!(
            dispatch_connection_message(&mut viewer, mark()).await,
            Err(ProtoError::InvalidRequest(_))
        ));
        dispatch_connection_message(&mut viewer, list())
            .await
            .unwrap();
        assert_eq!(
            report("state=clear:id=b", Some(ProgramState::Done)).await,
            Some(done)
        );
        assert_eq!(
            dispatch_connection_message(&mut viewer, list())
                .await
                .unwrap(),
            first
        );
        report("state=clear:id=a", None).await;
        let ResponsePayload::InboxReads(reads) = dispatch_connection_message(&mut viewer, list())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(reads.receipts.is_empty());
        viewer.registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inbox_reads_merge_on_two_connections_and_survive_restart() {
        use crate::persistence::{StateStore, write_json_atomic};
        use daedalus_proto::rpc::{InboxRead, InboxReceipt};
        use serde_json::json;
        use uuid::Uuid;
        let credentials = Arc::new(Credentials::shared(Some("shared".into())));
        let (dir, mut a, workspace_id, key) =
            inbox_viewer(Arc::clone(&credentials), "shared").await;
        let registry = Arc::clone(&a.registry);
        let tasks = [Uuid::new_v4(), Uuid::new_v4()];
        let events: Vec<_> = tasks
            .iter()
            .enumerate()
            .map(|(i, task)| {
                json!({
                    "kind":"task_finished", "sequence":i + 1, "task":task, "name":"worker",
                    "outcome":"completed", "result":""
                })
            })
            .collect();
        write_json_atomic(
            &dir.path().join(format!("agent-bus/{workspace_id}.json")),
            &json!({"sequence":2,"participants":{},"tasks":[],"events":events}),
        )
        .unwrap();
        let connect = |registry: &Arc<Registry>, token: &str| ConnState {
            registry: Arc::clone(registry),
            credentials: Arc::clone(&credentials),
            filter: Arc::default(),
            grant: credentials.grant_ipc(token).unwrap(),
            local_socket: true,
            local_registration: None,
            upload: None,
            pending_command: None,
            #[cfg(unix)]
            pending_commit: None,
        };
        let request = |request| ClientMessage::InboxRead {
            credential: key.clone(),
            request,
        };
        let list = || request(InboxRead::List { workspace_id });
        let mark = |index: usize| {
            request(InboxRead::Mark {
                workspace_id,
                receipt: InboxReceipt::Board {
                    task_id: tasks[index],
                    sequence: index as u64 + 1,
                },
            })
        };
        let agent = AgentKey::from_daemon_token(Some("shared"))
            .unwrap()
            .token(workspace_id);
        assert!(matches!(
            dispatch_connection_message(&mut connect(&registry, &agent), list()).await,
            Err(ProtoError::Unauthorized(_))
        ));
        let mut b = connect(&registry, "shared");
        let (one, two) = tokio::join!(
            dispatch_connection_message(&mut a, mark(0)),
            dispatch_connection_message(&mut b, mark(1))
        );
        one.unwrap();
        two.unwrap();
        let first = dispatch_connection_message(&mut a, list()).await.unwrap();
        let ResponsePayload::InboxReads(ref reads) = first else {
            panic!()
        };
        assert_eq!(reads.revision, 2);
        assert_eq!(reads.receipts.len(), 2);
        drop((a, b, registry));
        let restarted = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::acquire(dir.path().join("state")).unwrap()),
        ));
        restarted.restore_persisted_workspaces().await.unwrap();
        assert_eq!(
            dispatch_connection_message(&mut connect(&restarted, "shared"), list())
                .await
                .unwrap(),
            first
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_reauthentication_ends_the_owner_connection() {
        use std::time::Duration;
        let runtime = tempfile::TempDir::new().unwrap();
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(runtime.path()).unwrap(),
            broadcast::channel(16).0,
            None,
        ));
        let mut credentials = Credentials::shared(Some("shared".into()));
        credentials
            .configure_roles(Some("owner".into()), None)
            .unwrap();
        let (server, mut peer) = tokio::net::UnixStream::pair().unwrap();
        let (_shutdown, shutdown_rx) = watch::channel(false);
        let task = tokio::spawn(handle_client(
            IpcStream::Unix(server),
            registry,
            Arc::new(credentials),
            shutdown_rx,
            Instant::now() + Duration::from_secs(5),
        ));
        for (id, token) in [(1, "owner"), (2, "invalid")] {
            write_frame(
                &mut peer,
                &Request {
                    id,
                    payload: ClientMessage::Authenticate {
                        token: token.into(),
                    },
                },
            )
            .await
            .unwrap();
            let Some(ServerMessage::Response { id: reply, result }) =
                read_frame(&mut peer).await.unwrap()
            else {
                panic!("expected authentication reply");
            };
            assert_eq!(id, reply);
            if id == 1 {
                assert_eq!(result, Ok(ResponsePayload::Ok));
            } else {
                assert!(matches!(result, Err(ProtoError::Unauthorized(_))));
            }
        }
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("a failed role change must end the previous owner session")
            .unwrap();
        assert!(
            read_frame::<_, ServerMessage>(&mut peer)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn granted_file_transaction_preserves_pipelined_ping() {
        use crate::persistence::StateStore;
        use daedalus_proto::machine_file::{self, Operation, Replacement, Reply};
        use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

        let runtime = tempfile::tempdir().unwrap();
        let base = runtime.path().canonicalize().unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let root = base.join("files");
        fs::create_dir(&root).unwrap();
        let policy = base.join("state.files.json");
        fs::write(
            &policy,
            serde_json::json!({"machine":"lab","read":[root],"write":[root]}).to_string(),
        )
        .unwrap();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(&base).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(base.join("state"))),
        ));
        let mut credentials = Credentials::shared(Some("shared".into()));
        credentials
            .configure_roles(Some("owner".into()), None)
            .unwrap();
        let (server, mut peer) = tokio::net::UnixStream::pair().unwrap();
        let (_shutdown, shutdown_rx) = watch::channel(false);
        let deadline = Instant::now() + Duration::from_secs(5);
        let path = root.join("note");
        let file = |operation| {
            ClientMessage::MachineFile(machine_file::Request {
                machine: "lab".into(),
                path: path.to_str().unwrap().into(),
                operation,
            })
        };
        // Queue all frames before starting the reader, including a complete
        // next request after each of the two operations that can publish.
        for (index, payload) in [
            ClientMessage::Authenticate {
                token: "owner".into(),
            },
            file(Operation::Begin { revision: None }),
            file(Operation::Append {
                offset: 0,
                bytes: b"one".to_vec(),
            }),
            file(Operation::Commit { length: 3 }),
            ClientMessage::Ping,
            file(Operation::Replace {
                revision: "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed".into(),
                edits: vec![Replacement {
                    old: "one".into(),
                    new: "two".into(),
                }],
            }),
            ClientMessage::Ping,
        ]
        .into_iter()
        .enumerate()
        {
            write_frame(
                &mut peer,
                &Request {
                    id: index as u64,
                    payload,
                },
            )
            .await
            .unwrap();
        }
        let task = tokio::spawn(handle_client(
            IpcStream::Unix(server),
            registry,
            Arc::new(credentials),
            shutdown_rx,
            deadline,
        ));
        tokio::time::timeout_at(deadline, async {
            for expected in 0..7 {
                let Some(ServerMessage::Response { id, result }) =
                    read_frame(&mut peer).await.unwrap()
                else {
                    panic!("missing reply {expected}");
                };
                assert_eq!(id, expected);
                match (id, result.unwrap()) {
                    (0, ResponsePayload::Ok)
                    | (1 | 2, ResponsePayload::MachineFile(Reply::Ready))
                    | (3 | 5, ResponsePayload::MachineFile(Reply::Written { .. }))
                    | (4 | 6, ResponsePayload::Pong(_)) => {}
                    _ => panic!("unexpected reply {id}"),
                }
            }
            // With no further frame, EOF still cancels publication.
            write_frame(
                &mut peer,
                &Request {
                    id: 7,
                    payload: file(Operation::Replace {
                        revision:
                            "3fc4ccfe745870e2c0d99f71f30ff0656c8dedd41cc1d7d3d376b0dbe685e2f3"
                                .into(),
                        edits: vec![Replacement {
                            old: "two".into(),
                            new: "three".into(),
                        }],
                    }),
                },
            )
            .await
            .unwrap();
            peer.shutdown().await.unwrap();
            assert!(
                read_frame::<_, ServerMessage>(&mut peer)
                    .await
                    .unwrap()
                    .is_none()
            );
            drop(peer);
            task.await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"two");
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    async fn granted_file_transaction_revoke_before_publish() {
        use crate::persistence::StateStore;
        #[cfg(windows)]
        use crate::server::machine_windows::protect_fixture;
        use daedalus_proto::{
            PaneRole,
            actions::ActionOrigin,
            machine_file::{Operation, Request},
        };
        use std::fs;
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        // A named server reads the owner credential from the process runtime.
        // Isolate that location so this test can rotate a real disposable key.
        let Some(root) = std::env::var_os("DAEDALUS_TEST_UPLOAD_RUNTIME") else {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "server::connection::tests::granted_file_transaction_revoke_before_publish",
                    "--nocapture",
                ])
                .env("XDG_RUNTIME_DIR", &root)
                .env("DAEDALUS_TEST_UPLOAD_RUNTIME", &root)
                .status()
                .unwrap();
            assert!(status.success() && root.join("done").exists());
            return;
        };
        let root = std::path::PathBuf::from(root);
        assert_eq!(daedalus_proto::default_runtime_dir(), root.join("daedalus"));
        let server = daedalus_proto::NamedServer::new("upload").unwrap();
        for dir in [root.join("daedalus"), server.runtime_dir()] {
            fs::create_dir(&dir).unwrap();
            #[cfg(unix)]
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(server.token_path(), uuid::Uuid::new_v4().to_string()).unwrap();
        server.provision_owner(false).unwrap();
        let mut credentials = Credentials::shared(Some(server.token().unwrap()));
        credentials.configure_named(server.clone()).unwrap();
        let runtime = tempfile::TempDir::new().unwrap();
        #[cfg(unix)]
        fs::set_permissions(runtime.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let base = runtime.path().canonicalize().unwrap();
        #[cfg(windows)]
        let base = daedalus_proto::strip_windows_verbatim_prefix(base);
        #[cfg(windows)]
        protect_fixture(&base);
        let allowed = base.join("allowed");
        fs::create_dir(&allowed).unwrap();
        let policy = runtime.path().join("state.files.json");
        let enable = || {
            fs::write(
                &policy,
                serde_json::json!({"machine":"lab","read":[allowed],"write":[allowed]}).to_string(),
            )
            .unwrap()
        };
        enable();
        #[cfg(windows)]
        protect_fixture(&policy);
        #[cfg(unix)]
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        let registry = Arc::new(Registry::new_with_state_store(
            #[cfg(unix)]
            Supervisor::with_mode(IsolationMode::PgidFallback),
            #[cfg(windows)]
            Supervisor::with_mode(IsolationMode::WindowsProcessTree),
            ShellIntegration::prepare(runtime.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(base.join("state"))),
        ));
        let connection = |origin| ConnState {
            registry: registry.clone(),
            credentials: Arc::default(),
            filter: Arc::default(),
            grant: Grant::full(origin),
            local_socket: true,
            #[cfg(windows)]
            named_pipe: false,
            local_registration: None,
            upload: None,
            pending_command: None,
            #[cfg(unix)]
            pending_commit: None,
        };
        let ws = registry
            .create_workspace("Upload".into(), allowed.clone(), Default::default())
            .await
            .unwrap()
            .id;
        let pane_id = registry
            .spawn_pane(
                ws,
                PaneRole::Agent,
                #[cfg(windows)]
                Some(vec!["cmd.exe".into(), "/d".into(), "/q".into()]),
                #[cfg(unix)]
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    r"printf '\033]7;file://localhost/tmp\007'; touch ready; read -r line; cd other && touch moved; exec sleep 60".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap()
            .id;
        let shell = registry.get_pane(pane_id).await.unwrap();
        #[cfg(windows)]
        fs::write(
            allowed.join("spoof"),
            b"\x1b]7;file://localhost/C:/elsewhere\x07",
        )
        .unwrap();
        #[cfg(windows)]
        shell
            .send_input(b"type spoof && type nul >ready\r".to_vec())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !allowed.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let request = |operation| {
            ClientMessage::MachineFile(Request {
                machine: "lab".into(),
                path: "one 測試".into(),
                operation,
            })
        };
        let begin = request(Operation::BeginPaneUpload { pane_id });
        let append = request(Operation::Append {
            offset: 0,
            bytes: vec![0, 255],
        });
        let commit = request(Operation::Commit { length: 2 });
        let dispatch = dispatch_connection_message;
        assert!(
            dispatch(
                &mut connection(ActionOrigin::AutomationAuthenticated),
                begin.clone()
            )
            .await
            .is_err()
        );
        let mut owner = connection(ActionOrigin::HumanAuthenticated);
        owner.credentials = Arc::new(credentials);
        owner.grant = owner
            .credentials
            .grant_ipc(&server.owner_token().unwrap())
            .unwrap();
        let target = allowed.join("one 測試");
        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(&mut owner, append.clone()).await.unwrap();
        let entries = |dir: &std::path::Path| {
            fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = entries(&allowed);
        let revoke = policy.clone();
        owner.upload.as_mut().unwrap().after_sync =
            Some(Box::new(move || fs::write(&revoke, "{}").unwrap()));
        assert!(dispatch(&mut owner, commit.clone()).await.is_err());
        assert_eq!(entries(&allowed), before);
        enable();
        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(&mut owner, append.clone()).await.unwrap();
        let rotate = server.clone();
        owner.upload.as_mut().unwrap().after_sync =
            Some(Box::new(move || rotate.provision_owner(true).unwrap()));
        let rotated = dispatch(&mut owner, commit.clone()).await;
        assert!(owner.credentials.revalidate(owner.grant).is_err());
        assert!(rotated.is_err());
        assert_eq!(entries(&allowed), before);
        owner.grant = owner
            .credentials
            .grant_ipc(&server.owner_token().unwrap())
            .unwrap();

        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(&mut owner, append.clone()).await.unwrap();
        dispatch(&mut owner, commit.clone()).await.unwrap();
        assert_eq!(fs::read(&target).unwrap(), [0, 255]);
        // A create-only collision is decided atomically at publication.
        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(
            &mut owner,
            request(Operation::Append {
                offset: 0,
                bytes: b"no".to_vec(),
            }),
        )
        .await
        .unwrap();
        assert!(dispatch(&mut owner, commit.clone()).await.is_err());
        assert_eq!(fs::read(&target).unwrap(), [0, 255]);
        fs::remove_file(&target).unwrap();
        #[cfg(unix)]
        {
            dispatch(&mut owner, begin.clone()).await.unwrap();
            dispatch(&mut owner, append.clone()).await.unwrap();
            let original = allowed.clone();
            let old = base.join("old");
            owner.upload.as_mut().unwrap().after_sync = Some(Box::new(move || {
                fs::rename(&original, &old).unwrap();
                fs::create_dir(&original).unwrap();
            }));
            assert!(dispatch(&mut owner, commit.clone()).await.is_err());
            assert!(entries(&allowed).is_empty());
            assert_eq!(entries(&base.join("old")), before);
            fs::remove_dir(&allowed).unwrap();
            fs::rename(base.join("old"), &allowed).unwrap();
        }
        let other = allowed.join("other");
        fs::create_dir(&other).unwrap();
        #[cfg(windows)]
        protect_fixture(&other);
        dispatch(&mut owner, begin.clone()).await.unwrap();
        let mut moved = connection(ActionOrigin::HumanAuthenticated);
        moved.credentials = Arc::clone(&owner.credentials);
        moved.grant = owner.grant;
        dispatch(&mut moved, begin.clone()).await.unwrap();
        dispatch(&mut moved, append.clone()).await.unwrap();
        let before = (entries(&allowed), entries(&other));
        let marker = other.join("moved");
        let runtime = tokio::runtime::Handle::current();
        moved.upload.as_mut().unwrap().after_sync = Some(Box::new(move || {
            runtime.block_on(async {
                #[cfg(windows)]
                let change = b"cd other && type nul >moved\r".to_vec();
                #[cfg(unix)]
                let change = b"go\r".to_vec();
                shell.send_input(change).await.unwrap();
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !marker.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            });
        }));
        // One change invalidates both an in-flight commit and a pending first chunk.
        assert!(dispatch(&mut moved, commit.clone()).await.is_err());
        assert!(dispatch(&mut owner, append.clone()).await.is_err());
        assert!(owner.upload.is_none());
        #[cfg(unix)]
        fs::remove_file(other.join("moved")).unwrap();
        // cmd.exe can expose the marker before closing its redirection handle.
        // Only retry that sharing violation, never the upload or its assertions.
        #[cfg(windows)]
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match fs::remove_file(other.join("moved")) {
                    Ok(()) => break,
                    Err(error) if error.raw_os_error() == Some(32) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("cannot remove shell marker: {error}"),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!((entries(&allowed), entries(&other)), before);

        dispatch(&mut owner, begin).await.unwrap();
        dispatch(&mut owner, append).await.unwrap();
        let runtime = tokio::runtime::Handle::current();
        owner.upload.as_mut().unwrap().after_sync = Some(Box::new(move || {
            runtime.block_on(registry.close_pane(pane_id)).unwrap();
        }));
        assert!(dispatch(&mut owner, commit).await.is_err());
        assert_eq!((entries(&allowed), entries(&other)), before);
        fs::write(root.join("done"), b"").unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_review_requires_owner_and_is_consumed_on_its_connection() {
        use crate::persistence::StateStore;
        use daedalus_proto::{actions::ActionOrigin, rpc::MachineCommand};
        use std::{fs, os::unix::fs::PermissionsExt};

        let runtime = tempfile::TempDir::new().unwrap();
        fs::set_permissions(runtime.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let policy = runtime.path().join("state.commands.json");
        let enable = || fs::write(&policy, r#"{"enabled":true,"machine":"lab"}"#).unwrap();
        enable();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(runtime.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(
                runtime.path().canonicalize().unwrap().join("state"),
            )),
        ));
        let connection = |origin| ConnState {
            registry: registry.clone(),
            credentials: Arc::default(),
            filter: Arc::default(),
            grant: Grant::full(origin),
            local_socket: true,
            local_registration: None,
            upload: None,
            pending_command: None,
            #[cfg(unix)]
            pending_commit: None,
        };
        let request = ClientMessage::ReviewMachineCommand(MachineCommand {
            machine: "lab".into(),
            directory: "/".into(),
            argv: vec!["/bin/echo".into(), "a b".into(), "$HOME".into()],
            timeout_seconds: 5,
        });
        for origin in [
            ActionOrigin::DaemonRpc,
            ActionOrigin::AutomationAuthenticated,
        ] {
            assert!(
                dispatch_connection_message(&mut connection(origin), request.clone())
                    .await
                    .is_err()
            );
        }
        let mut owner = connection(ActionOrigin::HumanAuthenticated);
        let mut other = connection(ActionOrigin::HumanAuthenticated);
        let confirmation = |reply| match reply {
            ResponsePayload::MachineCommandReview { challenge, .. } => {
                ClientMessage::ConfirmMachineCommand { challenge }
            }
            _ => panic!("missing review"),
        };
        let confirm = confirmation(
            dispatch_connection_message(&mut owner, request.clone())
                .await
                .unwrap(),
        );
        assert!(
            dispatch_connection_message(&mut other, confirm.clone())
                .await
                .is_err()
        );
        assert!(
            matches!(dispatch_connection_message(&mut owner, confirm.clone()).await,
            Ok(ResponsePayload::MachineCommandOutput(output)) if output.stdout == b"a b $HOME\n")
        );
        assert!(
            dispatch_connection_message(&mut owner, confirm)
                .await
                .is_err()
        );

        let confirm = confirmation(
            dispatch_connection_message(&mut owner, request.clone())
                .await
                .unwrap(),
        );
        fs::write(&policy, "{}").unwrap();
        assert!(
            dispatch_connection_message(&mut owner, confirm.clone())
                .await
                .is_err()
        );
        enable();
        assert!(
            dispatch_connection_message(&mut owner, confirm)
                .await
                .is_err()
        );
        registry
            .managed_runner
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(
            dispatch_connection_message(&mut owner, request)
                .await
                .is_err()
        );
    }

    #[test]
    fn an_agent_token_cannot_send_as_the_person() {
        use daedalus_proto::actions_v2::{ActionCall, ActionRequest};
        use daedalus_proto::agent_bus::{PERSON, TEAM};
        let own = WorkspaceId::new();
        let bus = |from: &str, to: &str| ClientMessage::AgentBus {
            workspace_id: own,
            request: Bus::Send {
                from: from.into(),
                to: to.into(),
                text: "hello".into(),
            },
        };
        let action = |from: &str, to: &str| {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                session_id: None,
                request_id: None,
                request: ActionRequest::AgentSend {
                    workspace_id: own,
                    from: from.into(),
                    to: to.into(),
                    text: "hello".into(),
                },
            }))
        };
        for message in [bus(PERSON, "builder"), action(PERSON, "builder")] {
            assert!(!agent_scope_allows(&message, own), "{message:?}");
        }
        // An agent still reaches the person and the team under its own name.
        for message in [
            bus("builder", PERSON),
            bus("builder", TEAM),
            action("builder", PERSON),
            action("builder", TEAM),
        ] {
            assert!(agent_scope_allows(&message, own), "{message:?}");
        }
    }

    #[tokio::test]
    async fn an_agent_token_connection_is_refused_outside_its_scope_until_it_reauthenticates() {
        let runtime = tempfile::TempDir::new().unwrap();
        #[cfg(windows)]
        let supervisor = Supervisor::with_mode(IsolationMode::WindowsProcessTree);
        #[cfg(not(windows))]
        let supervisor = Supervisor::with_mode(IsolationMode::PgidFallback);
        let (event_tx, _) = broadcast::channel(16);
        let registry = Arc::new(Registry::new(
            supervisor,
            ShellIntegration::prepare(runtime.path()).unwrap(),
            event_tx,
        ));
        let credentials = Arc::new(Credentials::shared(Some("daemon secret".into())));
        let own = WorkspaceId::new();
        let token = AgentKey::from_daemon_token(Some("daemon secret"))
            .unwrap()
            .token(own);
        let mut state = ConnState {
            registry,
            credentials: Arc::clone(&credentials),
            filter: Arc::default(),
            grant: credentials.grant_ipc(&token).unwrap(),
            local_socket: true,
            #[cfg(windows)]
            named_pipe: false,
            local_registration: None,
            upload: None,
            pending_command: None,
            #[cfg(unix)]
            pending_commit: None,
        };
        let refused = |result: Result<ResponsePayload, ProtoError>| matches!(result, Err(ProtoError::Unauthorized(message)) if message.contains("agent token"));
        assert!(refused(
            dispatch_connection_message(&mut state, ClientMessage::ListWorkspaces).await
        ));
        assert!(refused(
            dispatch_connection_message(
                &mut state,
                ClientMessage::AgentBus {
                    workspace_id: WorkspaceId::new(),
                    request: Bus::Board,
                },
            )
            .await
        ));
        assert!(refused(
            dispatch_connection_message(
                &mut state,
                ClientMessage::RegisterDesktopClient {
                    session_id: uuid::Uuid::new_v4(),
                },
            )
            .await
        ));
        let owner_requests = || {
            [
                ClientMessage::ResolveShellAgent {
                    alias: "test".into(),
                },
                ClientMessage::StartShellAgent {
                    pane_id: daedalus_proto::PaneId::new(),
                    alias: "test".into(),
                    argv: vec!["codex".into()],
                    timeout_ms: 1000,
                },
                ClientMessage::ExplainDetection {
                    pane_id: daedalus_proto::PaneId::new(),
                },
                ClientMessage::ReloadDetectionRules,
                ClientMessage::FetchDetectionRules,
            ]
        };
        for request in owner_requests() {
            assert!(refused(
                dispatch_connection_message(&mut state, request).await
            ));
        }
        // Its own workspace's board gets past the scope; the empty registry answers it.
        let own_board = dispatch_connection_message(
            &mut state,
            ClientMessage::AgentBus {
                workspace_id: own,
                request: Bus::Board,
            },
        )
        .await;
        assert!(!refused(own_board), "the scope admits its own workspace");

        dispatch_connection_message(
            &mut state,
            ClientMessage::Authenticate {
                token: "daemon secret".into(),
            },
        )
        .await
        .unwrap();
        assert!(
            !refused(dispatch_connection_message(&mut state, ClientMessage::ListWorkspaces).await),
            "the daemon token lifts the scope"
        );
        let owner = state.grant;
        for (local, origin) in [
            (
                true,
                daedalus_proto::actions::ActionOrigin::AutomationAuthenticated,
            ),
            (
                false,
                daedalus_proto::actions::ActionOrigin::HumanAuthenticated,
            ),
            (false, daedalus_proto::actions::ActionOrigin::DaemonRpc),
        ] {
            state.local_socket = local;
            state.grant = Grant::full(origin);
            for request in owner_requests() {
                assert!(matches!(
                    dispatch_connection_message(&mut state, request).await,
                    Err(ProtoError::Unauthorized(_))
                ));
            }
        }
        state.grant = owner;
        state.local_socket = false;
        let preview = || ClientMessage::PreviewWorktreeV2 {
            repo_dir: runtime.path().into(),
            branch: "topic".into(),
            target: daedalus_proto::WorktreeTarget {
                base: None,
                parent: None,
                path: None,
                intent: daedalus_proto::actions_v2::BranchIntent::Create,
            },
        };
        assert!(matches!(
            dispatch_connection_message(&mut state, preview()).await,
            Err(ProtoError::Unauthorized(_))
        ));
        use daedalus_proto::actions::ActionOrigin;
        let shared = state.grant;
        for (origin, supported) in [
            (ActionOrigin::DaemonRpc, false),
            (ActionOrigin::AutomationAuthenticated, false),
            (ActionOrigin::HumanAuthenticated, true),
        ] {
            state.grant = Grant::full(origin);
            let ResponsePayload::Pong(info) =
                dispatch_connection_message(&mut state, ClientMessage::Ping)
                    .await
                    .unwrap()
            else {
                panic!("expected ping response")
            };
            assert_eq!(info.worktree_target_supported, supported);
            assert_eq!(info.close_group_supported, supported);
            for request in [
                ClientMessage::PreviewCloseGroup { id: own },
                ClientMessage::CloseWorkspaceGroup {
                    preview: daedalus_proto::CloseGroupPreview {
                        epoch: uuid::Uuid::nil(),
                        primary: own,
                        members: Vec::new(),
                    },
                },
            ] {
                let result = dispatch_connection_message(&mut state, request).await;
                assert!(result.is_err(), "missing workspace cannot be closed");
                assert_eq!(
                    matches!(result, Err(ProtoError::Unauthorized(_))),
                    !supported
                );
            }
            assert!(!info.worktree_preview_supported);
            assert_eq!(
                matches!(
                    dispatch_connection_message(&mut state, preview()).await,
                    Err(ProtoError::Unauthorized(_))
                ),
                !supported
            );
        }
        state.grant = shared;
        assert!(matches!(
            dispatch_connection_message(
                &mut state,
                ClientMessage::CreatePreviewedWorktree {
                    repo_dir: runtime.path().into(),
                    branch: "topic".into(),
                    create_branch: true,
                    destination: daedalus_proto::WorktreeDestination {
                        parent: None,
                        expected: runtime.path().join("topic")
                    },
                    options: daedalus_proto::actions::PaneProvisionOptions {
                        agent: daedalus_proto::actions::DefaultAgent::Shell,
                        cols: 80,
                        rows: 24,
                        launch_project_commands: false
                    },
                }
            )
            .await,
            Err(ProtoError::Unauthorized(_))
        ));

        assert!(matches!(
            dispatch_connection_message(
                &mut state,
                ClientMessage::PreviewWorktree {
                    repo_dir: runtime.path().into(),
                    branch: "topic".into(),
                    parent: None
                }
            )
            .await,
            Err(ProtoError::Unauthorized(_))
        ));
    }
}
