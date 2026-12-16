use super::action_auth::{Credentials, Grant};
use super::dispatch_request;
use super::outbound::{Outbound, OutboundFrame};
use super::subscription::{SubscriberExit, Subscription, forward_subscriber_events};
use crate::watch_flag::wait_until_set;

use crate::registry::Registry;
use crate::registry::client_local::DesktopRegistration;
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions_v2::client_local::ClientType;
use daedalus_proto::transport::{IpcReadHalf, IpcStream};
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

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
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
        ClientMessage::CreatePreviewedWorktreeV2 { .. }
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
    let (reader, writer) = stream.into_split();
    let (out_tx, out_rx) = Outbound::channel(CLIENT_OUTBOUND_CAPACITY, CLIENT_OUTBOUND_BYTES);
    let filter = Arc::new(Subscription::default());
    let (done_tx, done_rx) = watch::channel(false);
    let (lag_tx, reader_lag) = watch::channel(false);
    let writer_lag = reader_lag.clone();
    let reader_shutdown = shutdown.clone();
    let event_lag = lag_tx.clone();
    let writer_closed = lag_tx.clone();

    let (active_tx, active_rx) = watch::channel(grant);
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
        reader,
        out_tx,
        done_tx,
        reader_shutdown,
        reader_lag,
        active_tx,
        ConnState {
            registry,
            credentials,
            filter,
            grant,
            local_socket,
            #[cfg(windows)]
            named_pipe,
            local_registration: None,
            upload: None,
            pending_command: None,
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

async fn reader_task(
    mut reader: IpcReadHalf,
    out_tx: Outbound,
    done_tx: watch::Sender<bool>,
    mut reader_shutdown: watch::Receiver<bool>,
    mut reader_lag: watch::Receiver<bool>,
    active: watch::Sender<Grant>,
    mut state: ConnState,
) {
    loop {
        // Stop intake on shutdown or subscription lag, including partial frames.
        let deadline = state.upload.as_ref().map(|u| u.deadline);
        let frame = tokio::select! {
            biased;
            _ = async { if let Some(at) = deadline { tokio::time::sleep_until(at).await } }, if deadline.is_some() => break,
            _ = wait_until_set(&mut reader_shutdown) => break,
            _ = wait_until_set(&mut reader_lag) => break,
            frame = read_frame::<_, Request>(&mut reader) => frame,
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
                let dispatch = dispatch_connection_message(&mut state, req.payload);
                let result = if finish_during_shutdown {
                    // Blocking Git and Compose commands can outlive their await.
                    // Let the registry settle their effects before shutting down.
                    dispatch.await
                } else {
                    tokio::select! {
                        biased;
                        _ = wait_until_set(&mut reader_shutdown) => break,
                        // Guarded launches and confirmations use one request at a time. EOF or
                        // further input cancels execution and closes the connection.
                        _ = tokio::io::AsyncReadExt::read_u8(&mut reader), if exclusive => break,
                        _ = wait_until_set(&mut reader_lag), if exclusive => break,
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

// OSC 7 is terminal output. Only an OS sample of the live PTY root may
// determine the destination of an owner-authorized upload.
fn pane_upload_target(pid: u32, basename: &str) -> Result<String, ProtoError> {
    use super::machine_file::denied;
    if std::path::Path::new(basename).file_name() != Some(std::ffi::OsStr::new(basename))
        || basename.contains('\\')
        || basename.chars().any(char::is_control)
    {
        return Err(denied());
    }
    let dir = process_directory(pid)
        .filter(|dir| dir.is_absolute())
        .ok_or_else(denied)?;
    dir.join(basename)
        .into_os_string()
        .into_string()
        .map_err(|_| denied())
}

#[cfg(target_os = "linux")]
fn process_directory(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let proc = format!("/proc/{pid}/cwd");
    let path = std::fs::read_link(&proc).ok()?;
    let actual = std::fs::metadata(&proc).ok()?;
    let resolved = std::fs::metadata(&path).ok()?;
    ((actual.dev(), actual.ino()) == (resolved.dev(), resolved.ino())).then_some(path)
}

#[cfg(target_os = "macos")]
fn process_directory(pid: u32) -> Option<std::path::PathBuf> {
    use nix::libc;
    use std::os::unix::ffi::OsStringExt;
    let mut buffer = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: proc_pidinfo gets a writable buffer of the requested type and exact size.
    let bytes = unsafe {
        libc::proc_pidinfo(
            pid.try_into().ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            buffer.as_mut_ptr().cast(),
            size,
        )
    };
    if bytes != size {
        return None;
    }
    // SAFETY: the initialized structure is entirely numeric, with a fixed-size path array.
    let path = unsafe { buffer.assume_init() }.pvi_cdir.vip_path;
    let bytes: Vec<u8> = path.into_iter().flatten().map(|b| b as u8).collect();
    let end = bytes.iter().position(|&b| b == 0)?;
    Some(std::ffi::OsString::from_vec(bytes[..end].to_vec()).into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_directory(_: u32) -> Option<std::path::PathBuf> {
    None
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[test]
fn granted_file_transaction_uses_only_the_live_directory_and_a_basename() {
    let pid = std::process::id();
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(
        std::path::PathBuf::from(pane_upload_target(pid, "log 1.txt").unwrap()),
        cwd.join("log 1.txt")
    );
    for bad in ["", "..", ".", "../secret", "/tmp/x", "x/", "a\\b", "x\n"] {
        assert!(pane_upload_target(pid, bad).is_err());
    }
    assert!(pane_upload_target(u32::MAX, "file").is_err());
}

/// Answers the messages that read or change this connection's own state,
/// and hands everything else to the shared router.
async fn dispatch_connection_message(
    state: &mut ConnState,
    payload: ClientMessage,
) -> Result<ResponsePayload, ProtoError> {
    let review = state.pending_command.take();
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
    let pending = state.upload.take();
    match payload {
        ClientMessage::MachineFile(mut request) => {
            use daedalus_proto::machine_file::Operation;
            state.grant.require_file_owner()?;
            if state
                .registry
                .managed_runner
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(ProtoError::Unauthorized(
                    "Machine files unavailable.".into(),
                ));
            }
            let path = state
                .registry
                .state_path()
                .ok_or_else(super::machine_file::denied)?
                .to_owned();
            let pane = match &request.operation {
                Operation::BeginPaneUpload { pane_id } => Some(*pane_id),
                Operation::Append { .. } | Operation::Commit { .. } => {
                    pending.as_ref().and_then(|upload| upload.pane)
                }
                _ => None,
            };
            let root = if let Some(id) = pane {
                let handle = state.registry.get_pane(id).await?;
                Some(
                    handle
                        .monitor_root()
                        .ok_or_else(super::machine_file::denied)?,
                )
            } else {
                None
            };
            let (response, upload) = tokio::task::spawn_blocking(move || {
                if let Some(root) = root {
                    let pid = root.live_pid().ok_or_else(super::machine_file::denied)?;
                    request.path = pane_upload_target(pid, &request.path)?;
                    if !root.is_current() {
                        return Err(super::machine_file::denied());
                    }
                    if matches!(request.operation, Operation::BeginPaneUpload { .. }) {
                        request.operation = Operation::Begin { revision: None };
                    }
                }
                let (reply, mut upload) = super::machine_file::execute(&path, request, pending)?;
                if let Some(upload) = &mut upload {
                    upload.pane = pane;
                }
                Ok((reply, upload))
            })
            .await
            .map_err(|_| ProtoError::Internal("File worker failed.".into()))??;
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
        ClientMessage::Ping if local_worktrees || targets => {
            let mut reply = dispatch_request(
                &state.registry,
                &state.filter,
                ClientMessage::Ping,
                state.grant.origin,
            )
            .await?;
            if let ResponsePayload::Pong(info) = &mut reply {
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

/// Whether an agent pane's token, scoped to `workspace`, may send `payload`. It reaches the
/// agent bus and goal plans of its own workspace, and nothing that sets policy or decides
/// on a task: approving, rejecting and the approval mode stay with the person.
pub(super) fn agent_scope_allows(payload: &ClientMessage, workspace: WorkspaceId) -> bool {
    use daedalus_proto::actions_v2::ActionRequest as Action;
    use daedalus_proto::agent_bus::Request as Bus;
    match payload {
        ClientMessage::Ping => true,
        ClientMessage::AgentBus {
            workspace_id,
            request,
        } => {
            *workspace_id == workspace
                && !matches!(
                    request,
                    Bus::Approve { .. } | Bus::Reject { .. } | Bus::SetApprovalMode { .. }
                )
                && !sends_as_person(payload)
        }
        ClientMessage::ExecuteActionV2(call) => match &call.request {
            // An agent speaks under its own name, never as the person.
            Action::AgentSend { .. } if sends_as_person(payload) => false,
            Action::AgentJoin { workspace_id, .. }
            | Action::AgentLeave { workspace_id, .. }
            | Action::AgentSelectOrchestrator { workspace_id, .. }
            | Action::AgentList { workspace_id }
            | Action::AgentBoard { workspace_id }
            | Action::AutomationStatus { workspace_id }
            | Action::AgentPlanGet { workspace_id }
            | Action::AgentPlanApply { workspace_id, .. }
            | Action::AgentDispatch { workspace_id, .. }
            | Action::AgentDispatchChecked { workspace_id, .. }
            | Action::AgentClaim { workspace_id, .. }
            | Action::AgentFinish { workspace_id, .. }
            | Action::AgentCancel { workspace_id, .. }
            | Action::AgentSend { workspace_id, .. }
            | Action::AgentSetNudges { workspace_id, .. }
            | Action::AgentRequest { workspace_id, .. }
            | Action::AgentReadInbox { workspace_id, .. }
            | Action::AgentPeekInbox { workspace_id, .. }
            | Action::AgentInbox { workspace_id, .. }
            | Action::AgentTimeline { workspace_id, .. } => *workspace_id == workspace,
            _ => false,
        },
        _ => false,
    }
}

/// Whether `payload` sends a message as the person, on the agent bus or as `agent.send`.
fn sends_as_person(payload: &ClientMessage) -> bool {
    use daedalus_proto::actions_v2::ActionRequest as Action;
    use daedalus_proto::agent_bus::{PERSON, Request as Bus};
    match payload {
        ClientMessage::AgentBus {
            request: Bus::Send { from, .. },
            ..
        } => from == PERSON,
        ClientMessage::ExecuteActionV2(call) => {
            matches!(&call.request, Action::AgentSend { from, .. } if from == PERSON)
        }
        _ => false,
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
mod tests {
    use super::*;
    use crate::agent_token::AgentKey;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::agent_bus::Request as Bus;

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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn granted_file_transaction_checks_live_pane_and_grants_at_commit() {
        use crate::persistence::StateStore;
        use daedalus_proto::{
            PaneRole,
            actions::ActionOrigin,
            machine_file::{Operation, Request},
        };
        use std::time::Duration;
        use std::{fs, os::unix::fs::PermissionsExt};

        let runtime = tempfile::TempDir::new().unwrap();
        fs::set_permissions(runtime.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let allowed = runtime.path().canonicalize().unwrap().join("allowed");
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
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    r"printf '\033]7;file://localhost/tmp\007'; touch ready; exec sleep 60".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap()
            .id;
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
                path: "one file".into(),
                operation,
            })
        };
        let begin = request(Operation::BeginPaneUpload { pane_id });
        let append = request(Operation::Append {
            offset: 0,
            bytes: b"ok".to_vec(),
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
        let target = allowed.join("one file");
        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(&mut owner, append.clone()).await.unwrap();
        fs::write(&policy, "{}").unwrap();
        assert!(dispatch(&mut owner, commit.clone()).await.is_err());
        assert!(!target.exists());
        enable();
        dispatch(&mut owner, begin.clone()).await.unwrap();
        dispatch(&mut owner, append.clone()).await.unwrap();
        dispatch(&mut owner, commit.clone()).await.unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"ok");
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
        assert_eq!(fs::read(&target).unwrap(), b"ok");
        fs::remove_file(&target).unwrap();
        dispatch(&mut owner, begin).await.unwrap();
        dispatch(&mut owner, append).await.unwrap();
        registry.close_pane(pane_id).await.unwrap();
        assert!(dispatch(&mut owner, commit).await.is_err());
        assert!(!target.exists());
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
