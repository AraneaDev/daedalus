mod action_auth;
mod actions;
mod legacy_actions;
mod outbound;
#[cfg(unix)]
mod runtime_directory;
mod subscription;
mod task_exit;
mod web;
mod workbench;

use action_auth::Credentials;
use outbound::Outbound;
use subscription::{SubscriberExit, Subscription, forward_subscriber_events};
use task_exit::{join_worker, report_task_exit};

use crate::external_hook::ExternalHookServer;
use crate::persistence::StateStore;
#[cfg(unix)]
use crate::persistence::same_file_destination;
use crate::registry::Registry;
use crate::runtime_monitor;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::Supervisor;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::ActionKind;
use daedalus_proto::transport::{IpcEndpoint, IpcListener, IpcStream, parse_endpoint};
use daedalus_proto::{
    ClientMessage, CodecError, MAX_FRAME_SIZE, ProtoError, Request, ResponsePayload, ServerMessage,
    default_events_socket_path, default_state_file_path, encode_frame, read_frame,
    read_frame_with_limit, write_frame,
};
use daedalus_vt::{VtConfig, create_vt_engine};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, error, info, warn};

const CLIENT_OUTBOUND_CAPACITY: usize = 256;
const CLIENT_OUTBOUND_BYTES: usize = 2 * (MAX_FRAME_SIZE + 4);
const MAX_TCP_RPC_CLIENTS: usize = 32;
const MAX_RPC_CONNECTIONS: usize = 64;
const RPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MIN_RPC_HANDSHAKE_FRAME_LIMIT: usize = 64 * 1024;
// Space for the MessagePack headers, field names, variant, and request ID.
const RPC_AUTHENTICATE_OVERHEAD: usize = 128;

#[cfg(unix)]
fn same_file_identity(left: &std::path::Path, right: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let identity = |path| std::fs::metadata(path).map(|metadata| (metadata.dev(), metadata.ino()));
    identity(left).is_ok_and(|left| identity(right).is_ok_and(|right| left == right))
}

pub struct DaemonServer {
    listener: IpcListener,
    registry: Arc<Registry>,
    external_hook: Option<ExternalHookServer>,
    web_listener: Option<web::WebListener>,
    credentials: Arc<Credentials>,
}

impl DaemonServer {
    pub async fn bind(socket_path: PathBuf, runtime_dir: PathBuf) -> std::io::Result<Self> {
        let supervisor = Supervisor::detect();
        Self::bind_with_options(
            socket_path,
            runtime_dir,
            Some(default_events_socket_path()),
            Some(default_state_file_path()),
            supervisor,
        )
        .await
    }

    pub async fn bind_with_supervisor(
        socket_path: PathBuf,
        runtime_dir: PathBuf,
        supervisor: Supervisor,
    ) -> std::io::Result<Self> {
        Self::bind_with_options(socket_path, runtime_dir, None, None, supervisor).await
    }

    pub async fn bind_with_events_socket(
        socket_path: PathBuf,
        runtime_dir: PathBuf,
        events_socket_path: Option<PathBuf>,
        supervisor: Supervisor,
    ) -> std::io::Result<Self> {
        Self::bind_with_options(
            socket_path,
            runtime_dir,
            events_socket_path,
            None,
            supervisor,
        )
        .await
    }

    pub async fn bind_with_options(
        socket_path: PathBuf,
        runtime_dir: PathBuf,
        events_socket_path: Option<PathBuf>,
        state_path: Option<PathBuf>,
        supervisor: Supervisor,
    ) -> std::io::Result<Self> {
        Self::bind_with_auth(
            socket_path,
            runtime_dir,
            events_socket_path,
            state_path,
            supervisor,
            None,
        )
        .await
    }

    /// Binds the daemon RPC listener, which requires a nonblank token for TCP endpoints.
    pub async fn bind_with_auth(
        socket_path: PathBuf,
        runtime_dir: PathBuf,
        events_socket_path: Option<PathBuf>,
        state_path: Option<PathBuf>,
        supervisor: Supervisor,
        auth_token: Option<String>,
    ) -> std::io::Result<Self> {
        let endpoint = parse_endpoint(&socket_path);
        if matches!(endpoint, IpcEndpoint::Tcp(_))
            && auth_token
                .as_deref()
                .is_none_or(|token| token.trim().is_empty())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "TCP RPC listeners require a nonblank token (--auth-token or DAEDALUS_AUTH_TOKEN)",
            ));
        }
        if let Some(events_path) = &events_socket_path {
            ExternalHookServer::validate_endpoint(events_path)?;
        }
        let auth_token = auth_token.filter(|token| !token.is_empty());
        #[cfg(unix)]
        runtime_directory::prepare_if_managed(
            &runtime_dir,
            &endpoint,
            events_socket_path.as_deref(),
        )?;
        std::fs::create_dir_all(&runtime_dir)?;

        let state_store = state_path.map(StateStore::acquire).transpose()?;
        #[cfg(unix)]
        if let Some(store) = &state_store {
            let rpc_path = match &endpoint {
                IpcEndpoint::Local(path) => Some(path.as_path()),
                IpcEndpoint::Tcp(_) => None,
            };
            if rpc_path
                .into_iter()
                .chain(events_socket_path.as_deref())
                .any(|path| same_file_destination(path, store.path(), cfg!(target_os = "macos")))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "The state file and Unix sockets must have distinct paths.",
                ));
            }
        }
        #[cfg(unix)]
        let state_destination = state_store.as_ref().map(|store| store.path().to_path_buf());
        #[cfg(unix)]
        let filesystem_rpc = matches!(&endpoint, IpcEndpoint::Local(_));
        let shell_integration = ShellIntegration::prepare_with_state_path(
            &runtime_dir,
            state_store.as_ref().map(StateStore::path),
        )?;
        let (event_tx, _) = broadcast::channel(1024);
        let registry = Arc::new(Registry::new_with_state_store(
            supervisor,
            shell_integration,
            event_tx,
            state_store,
        ));
        let listener = IpcListener::bind_endpoint(endpoint).await?;
        let external_hook = match events_socket_path {
            Some(events_path) => {
                match ExternalHookServer::bind(events_path, Arc::clone(&registry)).await {
                    Ok(hook) => Some(hook),
                    Err(err) => {
                        listener.cleanup();
                        return Err(err);
                    }
                }
            }
            None => None,
        };
        #[cfg(unix)]
        if let Some(state) = state_destination
            && (filesystem_rpc && same_file_identity(&listener.local_endpoint(), &state)
                || external_hook
                    .as_ref()
                    .is_some_and(|hook| same_file_identity(&hook.socket_path(), &state)))
        {
            listener.cleanup();
            if let Some(hook) = &external_hook {
                hook.cleanup();
            }
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "The state file and Unix sockets must have distinct paths.",
            ));
        }
        if let Err(err) = registry.restore_persisted_workspaces().await {
            warn!(error = %err, "workspace persistence disabled; preserving the existing state snapshot until daemon restart");
        }
        let bound_endpoint = listener.local_endpoint();
        info!(socket = %bound_endpoint.display(), "daedalusd listening");

        Ok(Self {
            listener,
            registry,
            external_hook,
            web_listener: None,
            credentials: Arc::new(Credentials::shared(auth_token)),
        })
    }

    /// Configures distinct credentials for attributed human and automation requests.
    pub fn configure_action_credentials(
        &mut self,
        human: Option<String>,
        automation: Option<String>,
    ) -> std::io::Result<()> {
        Arc::get_mut(&mut self.credentials)
            .ok_or_else(|| {
                std::io::Error::other(
                    "Configure action credentials before enabling the web workbench.",
                )
            })?
            .configure_roles(human, automation)
    }

    /// Enables the loopback workbench and returns its per-process launch URL.
    pub async fn enable_web_workbench(&mut self, port: u16) -> std::io::Result<String> {
        let listener = web::WebListener::bind(
            port,
            Arc::clone(&self.registry),
            Arc::clone(&self.credentials),
        )
        .await?;
        let url = listener.launch_url();
        self.web_listener = Some(listener);
        Ok(url)
    }

    pub fn socket_path(&self) -> PathBuf {
        self.listener.local_endpoint()
    }

    pub fn set_worktrees_dir(&self, dir: PathBuf) {
        self.registry.set_worktrees_dir(dir);
    }

    pub async fn serve(self, shutdown: impl Future<Output = ()>) -> std::io::Result<()> {
        let connection_limit = if matches!(
            parse_endpoint(&self.listener.local_endpoint()),
            IpcEndpoint::Tcp(_)
        ) {
            MAX_TCP_RPC_CLIENTS
        } else {
            MAX_RPC_CONNECTIONS
        };
        self.serve_with_connection_limit(shutdown, connection_limit)
            .await
    }

    async fn serve_with_connection_limit(
        mut self,
        shutdown: impl Future<Output = ()>,
        connection_limit: usize,
    ) -> std::io::Result<()> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut monitor_handle = Some(runtime_monitor::spawn_runtime_monitor(
            Arc::clone(&self.registry),
            shutdown_rx.clone(),
        ));
        let mut widgets = Some(crate::workbench::scheduler::spawn(
            Arc::clone(&self.registry),
            shutdown_rx.clone(),
        ));
        let mut hook_handle = self.external_hook.map(|hook| {
            let mut hook_shutdown = shutdown_rx.clone();
            tokio::spawn(async move {
                if let Err(e) = hook
                    .serve(async move {
                        while !*hook_shutdown.borrow() {
                            if hook_shutdown.changed().await.is_err() {
                                break;
                            }
                        }
                    })
                    .await
                {
                    error!(error = %e, "external hook server failed");
                }
            })
        });

        let mut web_handle = self.web_listener.take().map(|listener| {
            let shutdown = shutdown_rx.clone();
            tokio::spawn(async move {
                if let Err(error) = listener.serve(shutdown).await {
                    error!(%error, "web workbench listener failed");
                }
            })
        });

        tokio::pin!(shutdown);
        let mut client_tasks = JoinSet::new();
        let mut local_expiry = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    info!("shutting down daedalusd");
                    break;
                }
                _ = local_expiry.tick() => self.registry.client_local.sweep(),
                Some(result) = client_tasks.join_next(), if !client_tasks.is_empty() => {
                    report_task_exit("rpc_client", false, false, result);
                }
                result = join_worker(&mut monitor_handle) => {
                    report_task_exit("runtime_monitor", true, false, result);
                }
                result = join_worker(&mut widgets) => {
                    report_task_exit("widget_scheduler", true, false, result);
                }
                result = join_worker(&mut hook_handle) => {
                    report_task_exit("external_status_hook", true, false, result);
                }
                result = join_worker(&mut web_handle) => {
                    report_task_exit("web_workbench", true, false, result);
                }
                accept_res = self.listener.accept(), if client_tasks.len() < connection_limit => {
                    match accept_res {
                        Ok(stream) => {
                            let reg = Arc::clone(&self.registry);
                            let credentials = Arc::clone(&self.credentials);
                            client_tasks.spawn(handle_client(
                                stream,
                                reg,
                                credentials,
                                shutdown_rx.clone(),
                                Instant::now() + RPC_HANDSHAKE_TIMEOUT,
                            ));
                        }
                        Err(e) => {
                            error!(error = %e, "accept failed");
                        }
                    }
                }
            }
        }

        let _ = shutdown_tx.send(true);
        // Settle admitted Git and Compose operations before closing the remaining workspaces.
        while let Some(result) = client_tasks.join_next().await {
            report_task_exit("rpc_client", false, true, result);
        }
        for (name, handle) in [
            ("runtime_monitor", monitor_handle),
            ("widget_scheduler", widgets),
            ("external_status_hook", hook_handle),
            ("web_workbench", web_handle),
        ] {
            if let Some(handle) = handle {
                report_task_exit(name, true, true, handle.await);
            }
        }
        self.registry.close_all().await;
        self.listener.cleanup();
        Ok(())
    }
}

async fn wait_for_done(done_rx: &mut watch::Receiver<bool>) {
    while !*done_rx.borrow() {
        if done_rx.changed().await.is_err() {
            break;
        }
    }
}

async fn authenticate_connection<S>(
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
        _ = wait_for_done(shutdown) => Ok(None),
        _ = tokio::time::sleep_until(deadline) => {
            Err(CodecError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "RPC authentication timed out",
            )))
        }
        result = handshake => result,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let byte_a = a.get(i).copied().unwrap_or(0);
        let byte_b = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(byte_a ^ byte_b);
    }
    diff == 0
}

fn must_finish_during_shutdown(payload: &ClientMessage) -> bool {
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

async fn handle_client(
    mut stream: IpcStream,
    registry: Arc<Registry>,
    credentials: Arc<Credentials>,
    mut shutdown: watch::Receiver<bool>,
    auth_deadline: Instant,
) {
    let mut origin = match authenticate_connection(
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
    let (mut reader, mut writer) = stream.into_split();
    let (out_tx, mut out_rx) = Outbound::channel(CLIENT_OUTBOUND_CAPACITY, CLIENT_OUTBOUND_BYTES);
    let filter = Arc::new(Subscription::default());
    let (done_tx, mut done_rx) = watch::channel(false);
    let (lag_tx, mut reader_lag) = watch::channel(false);
    let mut writer_lag = reader_lag.clone();
    let mut reader_shutdown = shutdown.clone();
    let event_lag = lag_tx.clone();
    let writer_closed = lag_tx.clone();

    let writer_fut = async move {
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
            _ = wait_for_done(&mut writer_lag) => {}
            _ = write_messages => {}
        };
        drop(out_rx);
        writer_closed.send_replace(true);
    };

    let event_rx = registry.subscribe_events();
    let sub_out_tx = out_tx.clone();
    let sub_filter = Arc::clone(&filter);
    let event_fut = async move {
        tokio::select! {
            exit = forward_subscriber_events(event_rx, sub_out_tx, sub_filter) => {
                if exit == SubscriberExit::Lagged {
                    event_lag.send_replace(true);
                }
            }
            _ = wait_for_done(&mut done_rx) => {}
        }
    };

    let reader_fut = async move {
        let mut local_registration: Option<crate::registry::client_local::DesktopRegistration> =
            None;
        loop {
            // Stop intake on shutdown or subscription lag, including partial frames.
            let frame = tokio::select! {
                biased;
                _ = wait_for_done(&mut reader_shutdown) => break,
                _ = wait_for_done(&mut reader_lag) => break,
                frame = read_frame::<_, Request>(&mut reader) => frame,
            };
            match frame {
                Ok(Some(req)) => {
                    let finish_during_shutdown = must_finish_during_shutdown(&req.payload);
                    let dispatch = async {
                        match req.payload {
                            ClientMessage::Authenticate { token } => {
                                credentials.authenticate_ipc(&token).map(|authenticated| {
                                    origin = authenticated;
                                    ResponsePayload::Ok
                                })
                            }
                            ClientMessage::RegisterDesktopClient { session_id } => {
                                if local_registration.is_some() {
                                    Err(ProtoError::InvalidRequest(
                                        "This connection already owns a client session.".into(),
                                    ))
                                } else {
                                    registry.client_local.register_desktop(session_id).map(
                                        |registration| {
                                            local_registration = Some(registration);
                                            ResponsePayload::Ok
                                        },
                                    )
                                }
                            }
                            ClientMessage::LocalClient(command) => match &local_registration {
                                Some(registration) => registry
                                    .client_local_command(registration.owner, false, command)
                                    .await
                                    .map(ResponsePayload::LocalClient),
                                None => Err(ProtoError::Unauthorized(
                                    "Register this desktop connection first.".into(),
                                )),
                            },
                            other => dispatch_request(&registry, &filter, other, origin).await,
                        }
                    };
                    let result = if finish_during_shutdown {
                        // Blocking Git and Compose commands can outlive their await.
                        // Let the registry settle their effects before shutting down.
                        dispatch.await
                    } else {
                        tokio::select! {
                            biased;
                            _ = wait_for_done(&mut reader_shutdown) => break,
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
    };

    let output_fut = async move {
        // Drop the outbound receiver on shutdown so dispatch can finish even
        // when the peer is stalled and the outbound queue is full.
        tokio::select! {
            biased;
            _ = wait_for_done(&mut shutdown) => {}
            _ = async { tokio::join!(writer_fut, event_fut); } => {}
        }
    };
    tokio::join!(reader_fut, output_fut);
    drop(lag_tx);
}

fn encode_rpc_response(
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

async fn dispatch_request(
    registry: &Registry,
    filter: &Subscription,
    msg: ClientMessage,
    origin: ActionOrigin,
) -> Result<ResponsePayload, ProtoError> {
    let mutation = legacy_actions::LegacyMutation::identify(registry, &msg).await;
    let response = dispatch(registry, filter, msg, origin).await?;
    if let Some(mutation) = mutation {
        mutation.record(registry, &response, origin).await;
    }
    Ok(response)
}

async fn dispatch(
    registry: &Registry,
    filter: &Subscription,
    msg: ClientMessage,
    origin: ActionOrigin,
) -> Result<ResponsePayload, ProtoError> {
    match msg {
        ClientMessage::RegisterDesktopClient { .. } | ClientMessage::LocalClient(_) => Err(
            ProtoError::Unauthorized("A live registered desktop connection is required.".into()),
        ),
        ClientMessage::ExecuteActionV2(call) => Ok(ResponsePayload::ActionV2(Box::new(
            actions::execute(registry, *call, origin).await?,
        ))),
        ClientMessage::ReadActionEventsV2 { after } => Ok(ResponsePayload::ActionEventsV2(
            registry.action_events_v2(after).await,
        )),
        ClientMessage::ExecuteAction(request) => Ok(ResponsePayload::Action(
            registry.execute_action_from(request, origin).await?,
        )),
        ClientMessage::ExecuteActionFrom { request, source } => Ok(ResponsePayload::Action(
            registry
                .execute_action_from(
                    request,
                    if origin.is_authenticated_role() {
                        origin
                    } else {
                        source.into()
                    },
                )
                .await?,
        )),
        ClientMessage::ReadActionEvents { after } => Ok(ResponsePayload::ActionEvents(
            registry.action_events(after).await,
        )),
        ClientMessage::AgentBus {
            workspace_id,
            request,
        } => {
            let action = legacy_actions::bus_mutation_kind(&request);
            let (reply, committed) = registry.agent_bus_tracked(workspace_id, request).await?;
            if committed && let Some(action) = action {
                registry
                    .record_action(Some(workspace_id), action, origin)
                    .await;
            }
            Ok(ResponsePayload::AgentBus(reply))
        }
        ClientMessage::Ping => {
            let vt_backend = create_vt_engine(VtConfig::default())
                .backend_name()
                .to_string();
            Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                version: env!("CARGO_PKG_VERSION").to_string(),
                vt_backend,
                isolation_mode: registry.isolation_mode().as_str().to_string(),
                journal_supported: true,
                inspect_setup_supported: true,
                recent_projects_supported: true,
                project_setup_supported: true,
                image_preview_supported: cfg!(unix),
                paste_supported: true,
                workbench_supported: true,
                workspace_membership_supported: true,
                runner_assignment_supported: true,
                guarded_runner_assignment_supported: true,
                resolved_import_preview_supported: true,
                agent_launch_metadata_supported: true,
                default_pane_fallback_supported: true,
                bounded_scrollback_offsets_supported: true,
                agent_board_supported: true,
                action_api_version: Some(daedalus_proto::actions::VERSION),
                action_v2_ids: daedalus_proto::actions_v2::action_ids()
                    .iter()
                    .map(|id| (*id).to_owned())
                    .collect(),
                persistence_health: registry.persistence_health(),
                home_dir: std::env::home_dir(),
            }))
        }
        ClientMessage::Authenticate { .. } => Ok(ResponsePayload::Ok),
        ClientMessage::CreateManualWorkspace { name, root_dir } => {
            Ok(ResponsePayload::WorkspaceCreated(
                registry
                    .create_workspace_with_mode(name, root_dir, Default::default(), true)
                    .await?,
            ))
        }
        ClientMessage::CreateWorkspace {
            name,
            root_dir,
            env,
        } => Ok(ResponsePayload::WorkspaceCreated(
            registry.create_workspace(name, root_dir, env).await?,
        )),
        ClientMessage::InspectSetup {
            root_dir,
            executables,
        } => Ok(ResponsePayload::SetupInspection(
            Registry::inspect_project_setup(root_dir, executables).await?,
        )),
        ClientMessage::ResolveWorkspaceDirectory { root_dir } => Ok(
            ResponsePayload::WorkspaceResolved(registry.workspace_for_directory(root_dir).await?),
        ),
        ClientMessage::ReadActivity {
            workspace_id,
            cursor,
        } => Ok(ResponsePayload::Activity(
            registry.read_activity(workspace_id, cursor).await?,
        )),
        ClientMessage::WatchWorkspaceMembership => {
            filter.watch_membership().await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ListWorkspaces => Ok(ResponsePayload::Workspaces(
            registry.list_workspaces().await,
        )),
        ClientMessage::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        } => {
            actions::close_workspace(
                registry,
                id,
                compose_down,
                remove_worktree,
                force_remove_worktree,
                origin,
            )
            .await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::SetAgentState {
            pane_id,
            workspace_id,
            root_dir,
            state,
        } => {
            let (id, committed) = registry
                .set_agent_state_tracked(pane_id, workspace_id, root_dir, state)
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::SetAgentStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ClearExternalStatus {
            workspace_id,
            root_dir,
            source,
        } => {
            let (id, committed) = registry
                .clear_external_status_tracked(workspace_id, root_dir, Some(source))
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::ClearStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::DiscoverWorktrees { repo_dir } => Ok(ResponsePayload::Worktrees(
            registry.discover_worktrees(repo_dir).await?,
        )),
        ClientMessage::CreateWorktreeWorkspace {
            repo_dir,
            branch,
            create_branch,
            env,
        } => Ok(ResponsePayload::WorkspaceCreated(
            registry
                .create_worktree_workspace(repo_dir, branch, create_branch, env)
                .await?,
        )),
        ClientMessage::PublishExternalStatus {
            workspace_id,
            root_dir,
            source,
            level,
            label,
            detail,
        } => {
            let (_, id, committed) = registry
                .publish_external_status_tracked(
                    workspace_id,
                    root_dir,
                    source,
                    level,
                    label,
                    detail,
                )
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::PublishStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::SpawnPane {
            workspace_id,
            role,
            command,
            shell,
            cols,
            rows,
            env,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .spawn_pane(workspace_id, role, command, shell, cols, rows, env)
                .await?,
        )),
        ClientMessage::EnsureDefaultPane {
            workspace_id,
            role,
            command,
            cols,
            rows,
        } => {
            registry
                .ensure_default_pane(workspace_id, role, command, cols, rows)
                .await
        }
        ClientMessage::ReplaceAgentPane {
            workspace_id,
            old_pane_id,
            command,
            cols,
            rows,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .replace_agent_pane(workspace_id, old_pane_id, command, cols, rows)
                .await?,
        )),
        ClientMessage::LaunchRunnerAssignment {
            workspace_id,
            assignment_id,
            expected,
            cols,
            rows,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .launch_runner_assignment(
                    workspace_id,
                    &assignment_id,
                    expected.as_ref(),
                    cols,
                    rows,
                )
                .await?,
        )),
        ClientMessage::ClosePane { pane_id } => {
            registry.close_pane(pane_id).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::SendInput { pane_id, data } => {
            registry.get_pane(pane_id).await?.send_input(data).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::Paste { pane_id, data } => {
            registry.get_pane(pane_id).await?.paste(data).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ResizePane {
            pane_id,
            cols,
            rows,
        } => {
            let pane = registry.get_pane(pane_id).await?;
            if pane.resize_for(None, cols, rows).await? {
                registry
                    .record_action(
                        Some(pane.workspace_id()),
                        ActionKind::TerminalResize,
                        origin,
                    )
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::GetSnapshot { pane_id } => Ok(ResponsePayload::Snapshot(
            registry.get_pane(pane_id).await?.snapshot().await?,
        )),
        ClientMessage::GetScrollback {
            pane_id,
            offset_from_bottom,
            count,
        } => {
            let history = registry
                .get_pane(pane_id)
                .await?
                .scrollback_page(offset_from_bottom, count)
                .await?;
            Ok(ResponsePayload::ScrollbackRows {
                pane_id,
                total_scrollback: history.total_scrollback,
                rows: history.rows,
                page: history.page,
            })
        }
        ClientMessage::SearchPane {
            pane_id,
            query,
            case_sensitive,
        } => {
            let (total_scrollback, matches) = registry
                .get_pane(pane_id)
                .await?
                .search(query, case_sensitive)
                .await?;
            Ok(ResponsePayload::SearchMatches {
                pane_id,
                total_scrollback,
                matches,
            })
        }
        ClientMessage::GetFailureTrace { pane_id } => Ok(ResponsePayload::FailureTrace(
            registry.get_failure_trace(pane_id).await?,
        )),
        ClientMessage::Subscribe {
            pane_ids,
            project_setup_events,
        } => {
            filter.subscribe(pane_ids, project_setup_events).await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::PreviewImage { workspace_id, path } => Ok(ResponsePayload::ImagePreview(
            registry.preview_image(workspace_id, path).await?,
        )),
        ClientMessage::ListRecentProjects => Ok(ResponsePayload::RecentProjects(
            registry.recent_projects().await,
        )),
        ClientMessage::SetProjectSetup {
            workspace_id,
            assignments,
            expected,
        } => {
            let (conflict, committed) = registry
                .try_set_project_setup_tracked(workspace_id, assignments, expected)
                .await?;
            if committed {
                registry
                    .record_action(Some(workspace_id), ActionKind::SaveAndLaunch, origin)
                    .await;
            }
            Ok(conflict.map_or(ResponsePayload::Ok, ResponsePayload::ProjectSetupConflict))
        }
        ClientMessage::Unsubscribe => {
            filter.unsubscribe().await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::RunWorkspaceAction {
            workspace_id,
            action_id,
        } => {
            registry
                .run_workspace_action(workspace_id, &action_id)
                .await?;
            Ok(ResponsePayload::Ok)
        }
        request @ (ClientMessage::GetWorkbench { .. }
        | ClientMessage::WatchWorkbench { .. }
        | ClientMessage::UpdateWorkbench { .. }
        | ClientMessage::SeedLegacyWorkbench { .. }
        | ClientMessage::ListWidgetTemplates
        | ClientMessage::UpdateWidgetTemplates { .. }
        | ClientMessage::PreviewWorkspaceImport { .. }
        | ClientMessage::ResolveWorkspaceImport { .. }
        | ClientMessage::ApplyWorkspaceImport { .. }
        | ClientMessage::ExportWorkspace { .. }
        | ClientMessage::PreviewWorkspaceCreation { .. }
        | ClientMessage::ApplyWorkspaceCreation { .. }
        | ClientMessage::CheckWorkspaceRepo { .. }
        | ClientMessage::DecodeWidgetTemplate { .. }
        | ClientMessage::EncodeWidgetTemplate { .. }
        | ClientMessage::PreviewWidget { .. }
        | ClientMessage::GetWidgetResults { .. }
        | ClientMessage::InvokeWidgetAction { .. }
        | ClientMessage::ActivateWidget { .. }) => {
            workbench::dispatch(registry, filter, request, origin).await
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::subscription::tests::dummy_delta;
    use super::*;
    #[cfg(unix)]
    use crate::supervisor::IsolationMode;
    #[cfg(unix)]
    use daedalus_proto::PaneId;
    #[cfg(unix)]
    use tempfile::TempDir;

    #[tokio::test]
    async fn credential_required_connection_respects_its_existing_deadline() {
        let credentials = Credentials::shared(Some("shared key".into()));
        let (mut client, mut server) = tokio::io::duplex(128);
        write_frame(
            &mut client,
            &Request {
                id: 1,
                payload: ClientMessage::Authenticate {
                    token: "shared key".into(),
                },
            },
        )
        .await
        .unwrap();
        let deadline = Instant::now() - std::time::Duration::from_secs(1);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        let result =
            authenticate_connection(&mut server, &credentials, &mut shutdown_rx, deadline).await;
        assert!(
            matches!(result, Err(CodecError::Io(error)) if error.kind() == std::io::ErrorKind::TimedOut)
        );
    }

    #[tokio::test]
    async fn successful_handshake_leaves_the_following_request_for_dispatch() {
        let credentials = Credentials::shared(Some("shared key".into()));
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        let (mut client, mut server) = tokio::io::duplex(256);
        for (id, payload) in [
            (
                1,
                ClientMessage::Authenticate {
                    token: "shared key".into(),
                },
            ),
            (2, ClientMessage::Ping),
        ] {
            write_frame(&mut client, &Request { id, payload })
                .await
                .unwrap();
        }

        assert_eq!(
            authenticate_connection(&mut server, &credentials, &mut shutdown_rx, deadline)
                .await
                .unwrap(),
            Some(ActionOrigin::DaemonRpc)
        );
        assert!(matches!(
            read_frame(&mut client).await.unwrap(),
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Ok)
            })
        ));
        assert!(matches!(
            read_frame(&mut server).await.unwrap(),
            Some(Request {
                id: 2,
                payload: ClientMessage::Ping
            })
        ));
    }

    #[tokio::test]
    async fn oversized_rpc_reply_preserves_the_request_id_and_retry_guidance() {
        let result = Err(ProtoError::IoError("e".repeat(MAX_FRAME_SIZE)));
        let frame = encode_rpc_response(19, result).unwrap();
        assert_eq!(
            read_frame::<_, ServerMessage>(&mut frame.as_ref())
                .await
                .unwrap(),
            Some(ServerMessage::Response {
                id: 19,
                result: Err(ProtoError::IoError(
                    "The daemon reply exceeded the frame size. Check the current state before retrying."
                        .into(),
                )),
            })
        );
    }

    #[tokio::test]
    async fn handshake_preserves_trusted_local_and_token_connections() {
        let (mut client, mut server) = tokio::io::duplex(128);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        assert_eq!(
            authenticate_connection(
                &mut server,
                &Credentials::default(),
                &mut shutdown_rx,
                Instant::now() + Duration::ZERO
            )
            .await
            .unwrap(),
            Some(ActionOrigin::DaemonRpc)
        );

        let credentials = Credentials::shared(Some("ordinary fixture token".into()));
        let response = async {
            write_frame(
                &mut client,
                &Request {
                    id: 1,
                    payload: ClientMessage::Authenticate {
                        token: "ordinary fixture token".into(),
                    },
                },
            )
            .await
            .unwrap();
            read_frame::<_, ServerMessage>(&mut client).await.unwrap()
        };
        let (origin, reply) = tokio::join!(
            authenticate_connection(
                &mut server,
                &credentials,
                &mut shutdown_rx,
                Instant::now() + Duration::from_secs(1)
            ),
            response,
        );
        assert_eq!(origin.unwrap(), Some(ActionOrigin::DaemonRpc));
        assert_eq!(
            reply,
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Ok)
            })
        );
    }

    #[tokio::test]
    async fn handshake_frame_limit_allows_a_long_configured_role_token() {
        let (mut client, mut server) = tokio::io::duplex(8192);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        let token = "x".repeat(MIN_RPC_HANDSHAKE_FRAME_LIMIT);
        let mut credentials = Credentials::shared(Some("ordinary fixture token".into()));
        credentials
            .configure_roles(Some(token.clone()), None)
            .unwrap();
        let response = async {
            write_frame(
                &mut client,
                &Request {
                    id: 2,
                    payload: ClientMessage::Authenticate { token },
                },
            )
            .await
            .unwrap();
            read_frame::<_, ServerMessage>(&mut client).await.unwrap()
        };
        let (origin, reply) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                authenticate_connection(
                    &mut server,
                    &credentials,
                    &mut shutdown_rx,
                    Instant::now() + Duration::from_secs(1)
                ),
                response,
            )
        })
        .await
        .expect("configured token handshake should finish");
        assert_eq!(origin.unwrap(), Some(ActionOrigin::HumanAuthenticated));
        assert_eq!(
            reply,
            Some(ServerMessage::Response {
                id: 2,
                result: Ok(ResponsePayload::Ok)
            })
        );
    }

    #[tokio::test]
    async fn required_handshake_expires_when_its_deadline_passes() {
        let (_client, mut server) = tokio::io::duplex(64);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        let credentials = Credentials::shared(Some("ordinary fixture token".into()));
        let result = authenticate_connection(
            &mut server,
            &credentials,
            &mut shutdown_rx,
            Instant::now() + Duration::ZERO,
        )
        .await;
        assert!(
            matches!(result, Err(CodecError::Io(error)) if error.kind() == std::io::ErrorKind::TimedOut)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rpc_admission_resumes_after_an_active_client_disconnects() {
        let dir = TempDir::new().unwrap();
        let socket = dir.path().join("admission.sock");
        let server = DaemonServer::bind_with_supervisor(
            socket.clone(),
            dir.path().join("runtime"),
            Supervisor::with_mode(IsolationMode::PgidFallback),
        )
        .await
        .unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(server.serve_with_connection_limit(
            async {
                let _ = shutdown_rx.await;
            },
            1,
        ));
        let mut first = IpcStream::connect(&socket).await.unwrap();
        let mut second = IpcStream::connect(&socket).await.unwrap();
        let ping = Request {
            id: 1,
            payload: ClientMessage::Ping,
        };
        write_frame(&mut first, &ping).await.unwrap();
        let first_reply = tokio::time::timeout(
            Duration::from_secs(1),
            read_frame::<_, ServerMessage>(&mut first),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(
            first_reply,
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Pong(_))
            })
        ));
        write_frame(&mut second, &ping).await.unwrap();
        let mut second_reply = std::pin::pin!(read_frame::<_, ServerMessage>(&mut second));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut second_reply)
                .await
                .is_err()
        );
        drop(first);
        let reply = tokio::time::timeout(Duration::from_secs(1), second_reply)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            reply,
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Pong(_))
            })
        ));
        shutdown_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[test]
    fn both_close_routes_drain_only_when_cleanup_was_requested() {
        use daedalus_proto::WorkspaceId;
        use daedalus_proto::actions_v2::{ActionCall, ActionRequest};

        let id = WorkspaceId::new();
        for (compose_down, remove_worktree, drain) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
            (true, true, true),
        ] {
            let legacy = ClientMessage::CloseWorkspace {
                id,
                compose_down,
                remove_worktree,
                force_remove_worktree: false,
            };
            let typed = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: None,
                session_id: None,
                request: ActionRequest::CloseWorkspace {
                    workspace_id: id,
                    compose_down,
                    remove_worktree,
                    force_remove_worktree: false,
                },
            }));
            assert_eq!(must_finish_during_shutdown(&legacy), drain);
            assert_eq!(must_finish_during_shutdown(&typed), drain);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lagged_subscriber_closes_the_transport_even_without_peer_eof() {
        let dir = TempDir::new().unwrap();
        let socket = dir.path().join("lag.sock");
        let mut listener = IpcListener::bind(&socket).await.unwrap();
        let (stream, peer) = tokio::join!(listener.accept(), IpcStream::connect(&socket));
        let mut peer = peer.unwrap();
        let (events, _) = broadcast::channel(2);
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir.path()).unwrap(),
            events.clone(),
            None,
        ));
        let (_shutdown, shutdown_rx) = watch::channel(false);
        let mut connection = std::pin::pin!(handle_client(
            stream.unwrap(),
            registry,
            Arc::new(Credentials::default()),
            shutdown_rx,
            Instant::now() + RPC_HANDSHAKE_TIMEOUT,
        ));

        let subscribe = async {
            write_frame(
                &mut peer,
                &Request {
                    id: 1,
                    payload: ClientMessage::Subscribe {
                        pane_ids: None,
                        project_setup_events: true,
                    },
                },
            )
            .await
            .unwrap();
            read_frame::<_, ServerMessage>(&mut peer).await.unwrap()
        };
        let reply = tokio::select! {
            _ = &mut connection => panic!("client closed before its subscription was active"),
            reply = tokio::time::timeout(Duration::from_secs(1), subscribe) => reply.unwrap(),
        };
        assert_eq!(
            reply,
            Some(ServerMessage::Response {
                id: 1,
                result: Ok(ResponsePayload::Ok),
            })
        );

        // Leave the pinned client unpolled while filling its broadcast receiver.
        let pane = PaneId::new();
        for seq in 1..=3 {
            events.send(dummy_delta(pane, seq)).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), &mut connection)
            .await
            .expect("the lagged server connection must not wait for the reader's EOF");
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                read_frame::<_, ServerMessage>(&mut peer)
            )
            .await
            .expect("peer must observe the closed socket")
            .unwrap()
            .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bind_preserves_existing_parent_permissions_and_sets_0700_on_created_parent() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let existing_parent = dir.path().join("existing");
        std::fs::create_dir(&existing_parent).unwrap();
        std::fs::set_permissions(&existing_parent, std::fs::Permissions::from_mode(0o755)).unwrap();

        let runtime = dir.path().join("runtime");
        let sock1 = existing_parent.join("daedalusd.sock");
        let srv1 = DaemonServer::bind_with_supervisor(
            sock1,
            runtime.clone(),
            Supervisor::with_mode(IsolationMode::PgidFallback),
        )
        .await
        .unwrap();

        let mode1 = std::fs::metadata(&existing_parent)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode1, 0o755);
        drop(srv1);

        let created_parent = dir.path().join("newly_created");
        let sock2 = created_parent.join("daedalusd.sock");
        let srv2 = DaemonServer::bind_with_supervisor(
            sock2,
            runtime,
            Supervisor::with_mode(IsolationMode::PgidFallback),
        )
        .await
        .unwrap();

        let mode2 = std::fs::metadata(&created_parent)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode2, 0o700);
        drop(srv2);
    }

    #[test]
    fn constant_time_eq_checks_bytes_and_lengths() {
        assert!(constant_time_eq(b"", b""));
        assert!(constant_time_eq(b"secret-token-123", b"secret-token-123"));
        assert!(!constant_time_eq(b"secret-token-123", b"secret-token-124"));
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
        assert!(!constant_time_eq(b"secret-longer", b"secret"));
        assert!(!constant_time_eq(b"", b"nonempty"));
    }
}
