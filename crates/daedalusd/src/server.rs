mod action_auth;
mod actions;
mod connection;
mod dispatch;
mod forward;
mod inbox_reads;
mod legacy_actions;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod live;
mod machine_command;
#[cfg(unix)]
mod machine_commit;
mod machine_file;
mod machine_policy;
#[cfg(windows)]
mod machine_windows;
#[cfg(windows)]
pub(crate) use machine_windows::verified_directory;
mod outbound;
#[cfg(unix)]
pub mod runtime_directory;
mod subscription;
mod task_exit;
mod web;
mod workbench;

use crate::agent_token::AgentKey;
use action_auth::Credentials;
use connection::handle_client;
use dispatch::dispatch_request;
use task_exit::{Phase, TaskKind, join_worker, report_task_exit};

use crate::accept_backoff::AcceptBackoff;
use crate::external_hook::ExternalHookServer;
use crate::persistence::StateStore;
#[cfg(unix)]
use crate::persistence::same_file_destination;
use crate::registry::Registry;
use crate::runtime_monitor;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::Supervisor;
use crate::watch_flag::wait_until_set;
use daedalus_proto::transport::{IpcEndpoint, IpcListener, parse_endpoint};
use daedalus_proto::{default_events_socket_path, default_state_file_path};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{error, info, warn};

const MAX_TCP_RPC_CLIENTS: usize = 32;
const MAX_RPC_CONNECTIONS: usize = 64;
const RPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(unix)]
fn same_file_identity(left: &std::path::Path, right: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let identity = |path| std::fs::metadata(path).map(|metadata| (metadata.dev(), metadata.ino()));
    identity(left).is_ok_and(|left| identity(right).is_ok_and(|right| left == right))
}

#[cfg(unix)]
fn distinct_state_paths_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "The state file and Unix sockets must have distinct paths.",
    )
}

/// Checks the bind arguments that need no filesystem work: the TCP token and the hook endpoint.
fn validate_bind_inputs(
    endpoint: &IpcEndpoint,
    auth_token: Option<&str>,
    events_socket_path: Option<&Path>,
) -> std::io::Result<()> {
    if matches!(endpoint, IpcEndpoint::Tcp(_))
        && auth_token.is_none_or(|token| token.trim().is_empty())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "TCP RPC listeners require a nonblank token (--auth-token or DAEDALUS_AUTH_TOKEN)",
        ));
    }
    if let Some(events_path) = events_socket_path {
        ExternalHookServer::validate_endpoint(events_path)?;
    }
    Ok(())
}

/// Rejects a state file whose path names one of the sockets, before anything is bound.
#[cfg(unix)]
fn reject_state_socket_paths(
    endpoint: &IpcEndpoint,
    events_socket_path: Option<&Path>,
    store: &StateStore,
) -> std::io::Result<()> {
    let rpc_path = match endpoint {
        IpcEndpoint::Local(path) => Some(path.as_path()),
        IpcEndpoint::Tcp(_) => None,
    };
    if rpc_path
        .into_iter()
        .chain(events_socket_path)
        .any(|path| same_file_destination(path, store.path(), cfg!(target_os = "macos")))
    {
        return Err(distinct_state_paths_error());
    }
    Ok(())
}

/// Rejects a state file that is the same file as a bound socket, removing the sockets first.
#[cfg(unix)]
fn reject_state_socket_identity(
    listener: &IpcListener,
    filesystem_rpc: bool,
    external_hook: Option<&ExternalHookServer>,
    state: &Path,
) -> std::io::Result<()> {
    if filesystem_rpc && same_file_identity(&listener.local_endpoint(), state)
        || external_hook.is_some_and(|hook| same_file_identity(&hook.socket_path(), state))
    {
        listener.cleanup();
        if let Some(hook) = external_hook {
            hook.cleanup();
        }
        return Err(distinct_state_paths_error());
    }
    Ok(())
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
        validate_bind_inputs(
            &endpoint,
            auth_token.as_deref(),
            events_socket_path.as_deref(),
        )?;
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
            reject_state_socket_paths(&endpoint, events_socket_path.as_deref(), store)?;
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
        let supervisor =
            supervisor.with_agent_key(AgentKey::from_daemon_token(auth_token.as_deref()));
        let registry = Arc::new(Registry::new_with_state_store(
            supervisor,
            shell_integration,
            event_tx,
            state_store,
        ));
        registry.start_automation();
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
        if let Some(state) = state_destination {
            reject_state_socket_identity(
                &listener,
                filesystem_rpc,
                external_hook.as_ref(),
                &state,
            )?;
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

    /// Enable explicit owner authentication only on the named IPC listener.
    pub fn configure_named_owner(
        &mut self,
        server: daedalus_proto::NamedServer,
    ) -> std::io::Result<()> {
        Arc::get_mut(&mut self.credentials)
            .ok_or_else(|| std::io::Error::other("configure named owner before serving"))?
            .configure_named(server)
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
        // Registration and any live attachments are complete. No client can
        // race the initial replacements through an RPC or web request yet.
        for outcome in self.registry.restore_shells().await {
            if let Some(error) = outcome.error {
                warn!(pane_id = %outcome.pane_id, %error, "shell left for manual recovery");
            }
        }
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let recovery = {
            let registry = self.registry.clone();
            let mut stop = shutdown_rx.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = wait_until_set(&mut stop) => break,
                        _ = tokio::time::sleep(Duration::from_secs(2)) => registry.refresh_recovery().await,
                    }
                }
            })
        };
        let mut monitor_handle = Some(runtime_monitor::spawn_runtime_monitor(
            Arc::clone(&self.registry),
            shutdown_rx.clone(),
        ));
        let mut widgets = Some(crate::workbench::scheduler::spawn(
            Arc::clone(&self.registry),
            shutdown_rx.clone(),
        ));
        let mut nudger = Some(crate::agent_nudge::runner::spawn(
            Arc::clone(&self.registry),
            shutdown_rx.clone(),
        ));
        let mut hook_handle = self.external_hook.map(|hook| {
            let mut hook_shutdown = shutdown_rx.clone();
            tokio::spawn(async move {
                if let Err(e) = hook
                    .serve(async move { wait_until_set(&mut hook_shutdown).await })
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
        let mut backoff = AcceptBackoff::new("rpc");
        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    info!("shutting down daedalusd");
                    break;
                }
                _ = local_expiry.tick() => self.registry.sweep_client_local(),
                Some(result) = client_tasks.join_next(), if !client_tasks.is_empty() => {
                    report_task_exit("rpc_client", TaskKind::Client, Phase::Running, result);
                }
                result = join_worker(&mut monitor_handle) => {
                    report_task_exit("runtime_monitor", TaskKind::Worker, Phase::Running, result);
                }
                result = join_worker(&mut widgets) => {
                    report_task_exit("widget_scheduler", TaskKind::Worker, Phase::Running, result);
                }
                result = join_worker(&mut nudger) => {
                    report_task_exit("agent_nudger", TaskKind::Worker, Phase::Running, result);
                }
                result = join_worker(&mut hook_handle) => {
                    report_task_exit("external_status_hook", TaskKind::Worker, Phase::Running, result);
                }
                result = join_worker(&mut web_handle) => {
                    report_task_exit("web_workbench", TaskKind::Worker, Phase::Running, result);
                }
                _ = backoff.wait(), if backoff.is_paused() => {}
                accept_res = self.listener.accept(),
                    if client_tasks.len() < connection_limit && !backoff.is_paused() =>
                {
                    match accept_res {
                        Ok(stream) => {
                            backoff.succeeded();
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
                        Err(e) => backoff.failed(&e),
                    }
                }
            }
        }

        let _ = shutdown_tx.send(true);
        // Settle admitted Git and Compose operations before closing the remaining workspaces.
        while let Some(result) = client_tasks.join_next().await {
            report_task_exit("rpc_client", TaskKind::Client, Phase::Shutdown, result);
        }
        for (name, handle) in [
            ("recovery", Some(recovery)),
            ("runtime_monitor", monitor_handle),
            ("widget_scheduler", widgets),
            ("agent_nudger", nudger),
            ("external_status_hook", hook_handle),
            ("web_workbench", web_handle),
        ] {
            if let Some(handle) = handle {
                report_task_exit(name, TaskKind::Worker, Phase::Shutdown, handle.await);
            }
        }
        self.registry.close_all().await;
        self.listener.cleanup();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::connection::{
        MIN_RPC_HANDSHAKE_FRAME_LIMIT, authenticate_connection, encode_rpc_response,
        must_finish_during_shutdown,
    };
    #[cfg(unix)]
    use super::subscription::tests::dummy_delta;
    use super::*;
    #[cfg(unix)]
    use crate::supervisor::IsolationMode;
    use action_auth::Grant;
    use action_auth::agent_scope_allows;
    #[cfg(unix)]
    use daedalus_proto::PaneId;
    use daedalus_proto::actions::ActionOrigin;
    #[cfg(unix)]
    use daedalus_proto::transport::IpcStream;
    use daedalus_proto::{
        ClientMessage, CodecError, MAX_FRAME_SIZE, ProtoError, Request, ResponsePayload,
        ServerMessage, read_frame, write_frame,
    };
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
            Some(Grant::full(ActionOrigin::DaemonRpc))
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
            Some(Grant::full(ActionOrigin::DaemonRpc))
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
        assert_eq!(origin.unwrap(), Some(Grant::full(ActionOrigin::DaemonRpc)));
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
        assert_eq!(
            origin.unwrap(),
            Some(Grant::full(ActionOrigin::HumanAuthenticated))
        );
        assert_eq!(
            reply,
            Some(ServerMessage::Response {
                id: 2,
                result: Ok(ResponsePayload::Ok)
            })
        );
    }

    #[tokio::test]
    async fn an_agent_pane_token_authenticates_as_automation_scoped_to_its_workspace() {
        let (mut client, mut server) = tokio::io::duplex(8192);
        let (_shutdown, mut shutdown_rx) = watch::channel(false);
        let credentials = Credentials::shared(Some("ordinary fixture token".into()));
        let workspace = daedalus_proto::WorkspaceId::new();
        let token = AgentKey::from_daemon_token(Some("ordinary fixture token"))
            .unwrap()
            .token(workspace);
        let response = async {
            write_frame(
                &mut client,
                &Request {
                    id: 3,
                    payload: ClientMessage::Authenticate { token },
                },
            )
            .await
            .unwrap();
            read_frame::<_, ServerMessage>(&mut client).await.unwrap()
        };
        let (grant, reply) = tokio::join!(
            authenticate_connection(
                &mut server,
                &credentials,
                &mut shutdown_rx,
                Instant::now() + Duration::from_secs(1)
            ),
            response,
        );
        assert_eq!(
            grant.unwrap().map(|grant| (grant.origin, grant.workspace)),
            Some((ActionOrigin::AutomationAuthenticated, Some(workspace)))
        );
        assert!(matches!(
            reply,
            Some(ServerMessage::Response { result: Ok(_), .. })
        ));

        let elsewhere = AgentKey::from_daemon_token(Some("another daemon"))
            .unwrap()
            .token(workspace);
        assert!(matches!(
            credentials.grant_ipc(&elsewhere),
            Err(ProtoError::Unauthorized(_))
        ));
        assert_eq!(
            credentials.grant_ipc("ordinary fixture token").unwrap(),
            Grant::full(ActionOrigin::DaemonRpc),
            "the daemon token keeps full access"
        );
    }

    #[test]
    fn an_agent_scope_reaches_only_agent_and_plan_actions_in_its_workspace() {
        use daedalus_proto::actions_v2::{ActionCall, ActionRequest};
        use daedalus_proto::agent_bus::{ApprovalMode, Request as Bus};

        let own = daedalus_proto::WorkspaceId::new();
        let other = daedalus_proto::WorkspaceId::new();
        let bus = |workspace_id, request| ClientMessage::AgentBus {
            workspace_id,
            request,
        };
        let action = |request| {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: None,
                session_id: None,
                request,
            }))
        };
        for allowed in [
            ClientMessage::Ping,
            bus(own, Bus::Board),
            bus(own, Bus::Claim { name: "a".into() }),
            action(ActionRequest::AutomationStatus { workspace_id: own }),
            action(ActionRequest::AgentPlanGet { workspace_id: own }),
            action(ActionRequest::AgentTimeline {
                workspace_id: own,
                after: 0,
            }),
        ] {
            assert!(agent_scope_allows(&allowed, own), "{allowed:?}");
        }
        for denied in [
            bus(other, Bus::Board),
            bus(
                own,
                Bus::Approve {
                    task: uuid::Uuid::new_v4(),
                },
            ),
            bus(
                own,
                Bus::Reject {
                    task: uuid::Uuid::new_v4(),
                },
            ),
            bus(
                own,
                Bus::SetApprovalMode {
                    mode: ApprovalMode::AutoStart,
                },
            ),
            action(ActionRequest::AutomationStatus {
                workspace_id: other,
            }),
            action(ActionRequest::AutomationLifetime {
                workspace_id: own,
                helper: daedalus_proto::PaneId::new(),
                stop_with_parent: true,
            }),
            action(ActionRequest::AgentPlanGet {
                workspace_id: other,
            }),
            action(ActionRequest::AgentApprove {
                workspace_id: own,
                task: uuid::Uuid::new_v4(),
            }),
            action(ActionRequest::AgentSetApprovalMode {
                workspace_id: own,
                mode: ApprovalMode::AutoStart,
            }),
            action(ActionRequest::StopWorkspace { workspace_id: own }),
            ClientMessage::ListWorkspaces,
        ] {
            assert!(!agent_scope_allows(&denied, own), "{denied:?}");
        }
    }

    #[test]
    fn an_agent_token_may_set_nudges_and_read_its_inbox_but_still_not_approve() {
        use daedalus_proto::actions_v2::{ActionCall, ActionRequest};
        use daedalus_proto::agent_bus::Request as Bus;

        let own = daedalus_proto::WorkspaceId::new();
        let other = daedalus_proto::WorkspaceId::new();
        let bus = |workspace_id, request| ClientMessage::AgentBus {
            workspace_id,
            request,
        };
        let action = |request| {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: None,
                session_id: None,
                request,
            }))
        };
        let set_nudges = || Bus::SetNudges {
            name: "worker".into(),
            enabled: false,
        };
        let read_inbox = || Bus::ReadInbox {
            name: "worker".into(),
        };
        for allowed in [
            bus(own, set_nudges()),
            bus(own, read_inbox()),
            action(ActionRequest::AgentSetNudges {
                workspace_id: own,
                name: "worker".into(),
                enabled: true,
            }),
            action(ActionRequest::AgentReadInbox {
                workspace_id: own,
                name: "worker".into(),
            }),
        ] {
            assert!(agent_scope_allows(&allowed, own), "{allowed:?}");
        }
        for denied in [
            bus(other, set_nudges()),
            bus(other, read_inbox()),
            action(ActionRequest::AgentReadInbox {
                workspace_id: other,
                name: "worker".into(),
            }),
            bus(
                own,
                Bus::Approve {
                    task: uuid::Uuid::new_v4(),
                },
            ),
        ] {
            assert!(!agent_scope_allows(&denied, own), "{denied:?}");
        }
    }

    #[test]
    fn an_agent_token_may_request_agents_but_not_start_approve_decline_or_stop_them() {
        use daedalus_proto::actions_v2::{ActionCall, ActionRequest};
        use daedalus_proto::agent_bus::Request as Bus;
        use daedalus_proto::agent_team::TeamShape;

        let own = daedalus_proto::WorkspaceId::new();
        let other = daedalus_proto::WorkspaceId::new();
        let bus = |workspace_id, request| ClientMessage::AgentBus {
            workspace_id,
            request,
        };
        let action = |request| {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: None,
                session_id: None,
                request,
            }))
        };
        let ask_bus = || Bus::RequestAgent {
            from: "lead".into(),
            role: "docs".into(),
            client: daedalus_proto::agent_team::AgentClient::Claude,
            model: None,
            reason: "Docs".into(),
        };
        let ask = |workspace_id| ActionRequest::AgentRequest {
            workspace_id,
            from: "lead".into(),
            role: "docs".into(),
            client: daedalus_proto::agent_team::AgentClient::Claude,
            model: None,
            reason: "Docs".into(),
        };
        for allowed in [bus(own, ask_bus()), action(ask(own))] {
            assert!(agent_scope_allows(&allowed, own), "{allowed:?}");
        }
        let request = uuid::Uuid::new_v4();
        let (cols, rows) = (80, 24);
        for denied in [
            bus(other, ask_bus()),
            action(ask(other)),
            action(ActionRequest::TeamStart {
                workspace_id: own,
                name: "Crew".into(),
                agents: Vec::new(),
                goal: None,
                extra_agents: 2,
                cols,
                rows,
            }),
            action(ActionRequest::AgentStart {
                workspace_id: own,
                agents: Vec::new(),
                cols,
                rows,
            }),
            action(ActionRequest::AgentRequestStart {
                workspace_id: own,
                request,
                agent: None,
                cols,
                rows,
            }),
            action(ActionRequest::AgentRequestDecline {
                workspace_id: own,
                request,
                reason: None,
            }),
            action(ActionRequest::TeamStop { workspace_id: own }),
            action(ActionRequest::TeamWorktrees { workspace_id: own }),
            action(ActionRequest::TeamWorktreeRemove {
                workspace_id: own,
                path: "/tmp/worktree".into(),
                reviewed_worktree: None,
                confirmed_changes: Vec::new(),
                close_agent: false,
                delete_branch: false,
                confirm_unmerged: false,
            }),
            action(ActionRequest::TeamWorktreeRemoveClean { workspace_id: own }),
            action(ActionRequest::TeamShapes {}),
            action(ActionRequest::TeamShapeSave {
                shape: TeamShape {
                    name: "Crew".into(),
                    rows: Vec::new(),
                },
            }),
            action(ActionRequest::TeamShapeDelete {
                name: "Crew".into(),
            }),
        ] {
            assert!(!agent_scope_allows(&denied, own), "{denied:?}");
        }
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
                remove_clean_team_worktrees: false,
            };
            let typed = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: None,
                session_id: None,
                request: ActionRequest::CloseWorkspace {
                    workspace_id: id,
                    compose_down,
                    remove_worktree,
                    force_remove_worktree: false,
                    remove_clean_team_worktrees: false,
                    reviewed_team_worktrees: None,
                },
            }));
            assert_eq!(must_finish_during_shutdown(&legacy), drain);
            assert_eq!(must_finish_during_shutdown(&typed), drain);
        }
        // Removing the team's clean worktrees is cleanup too.
        let typed = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
            request_id: None,
            session_id: None,
            request: ActionRequest::CloseWorkspace {
                workspace_id: id,
                compose_down: false,
                remove_worktree: false,
                force_remove_worktree: false,
                remove_clean_team_worktrees: true,
                reviewed_team_worktrees: None,
            },
        }));
        assert!(must_finish_during_shutdown(&typed));
        let legacy = ClientMessage::CloseWorkspace {
            id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: true,
        };
        assert!(must_finish_during_shutdown(&legacy));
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
}
