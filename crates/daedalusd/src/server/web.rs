use super::{action_auth::Credentials, actions, constant_time_eq, report_task_exit};
use crate::registry::Registry;
use daedalus_proto::actions::{ActionOrigin, ActionRequest, VERSION, catalog, error_code};
use daedalus_proto::actions_v2::client_local::{self, ClientCommand};
use daedalus_proto::actions_v2::{ActionCall, ActionRequest as V2Request, EventCursor};
use daedalus_proto::{ProtoError, WorkspaceId};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes};
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::error::Error;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use uuid::Uuid;

const MAX_CONNECTIONS: usize = 32;
const MAX_ACTIONS: u32 = 8;
const MAX_V1_ACTION_BYTES: usize = 32 * 1024;
const MAX_V2_ACTION_BYTES: usize = 2 * 1024 * 1024;

pub(super) struct WebListener {
    listener: TcpListener,
    routes: Arc<Routes>,
}

impl WebListener {
    pub(super) async fn bind(
        port: u16,
        registry: Arc<Registry>,
        credentials: Arc<Credentials>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let host = listener.local_addr()?.to_string();
        let routes = Arc::new(Routes {
            origin: format!("http://{host}"),
            host,
            token: Uuid::new_v4().simple().to_string(),
            registry,
            credentials,
            actions: Arc::new(Semaphore::new(MAX_ACTIONS as usize)),
        });
        Ok(Self { listener, routes })
    }

    pub(super) fn launch_url(&self) -> String {
        format!("{}/#{}", self.routes.origin, self.routes.token)
    }

    pub(super) async fn serve(self, mut shutdown: watch::Receiver<bool>) -> std::io::Result<()> {
        let mut connections = JoinSet::new();
        let result = loop {
            tokio::select! {
                _ = super::wait_for_done(&mut shutdown) => break Ok(()),
                Some(result) = connections.join_next(), if !connections.is_empty() => {
                    report_task_exit("web_connection", false, false, result);
                }
                incoming = self.listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    let (stream, _) = match incoming {
                        Ok(connection) => connection,
                        Err(failure) => break Err(failure),
                    };
                    let router = Arc::clone(&self.routes);
                    connections.spawn(async move {
                        let service = hyper::service::service_fn(move |request| {
                            let router = Arc::clone(&router);
                            async move { Ok::<_, Infallible>(router.handle(request).await) }
                        });
                        let _ = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(5))
                            .keep_alive(false)
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
            }
        };
        connections.abort_all();
        while let Some(result) = connections.join_next().await {
            report_task_exit("web_connection", false, true, result);
        }
        // Each accepted mutation owns a permit until its state change and event are settled.
        let _completed = self.routes.actions.acquire_many(MAX_ACTIONS).await;
        result
    }
}

struct Routes {
    registry: Arc<Registry>,
    host: String,
    origin: String,
    token: String,
    credentials: Arc<Credentials>,
    actions: Arc<Semaphore>,
}

impl Routes {
    async fn handle<B>(&self, request: Request<B>) -> Response<Full<Bytes>>
    where
        B: Body<Data = Bytes>,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
    {
        let headers = request.headers();
        if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(self.host.as_str()) {
            return error(
                StatusCode::MISDIRECTED_REQUEST,
                "bad_host",
                "Use the workbench's local address.",
            );
        }
        if headers
            .get(header::ORIGIN)
            .is_some_and(|origin| origin != self.origin.as_str())
        {
            return error(
                StatusCode::FORBIDDEN,
                "bad_origin",
                "Requests must come from the workbench.",
            );
        }
        let path = request.uri().path();
        if request.method() == Method::GET {
            let asset: Option<(&str, &'static [u8])> = match path {
                "/" => Some(("text/html; charset=utf-8", include_bytes!("web/index.html"))),
                "/workbench.css" => Some((
                    "text/css; charset=utf-8",
                    include_bytes!("web/workbench.css"),
                )),
                "/workbench-agent-board.css" => Some((
                    "text/css; charset=utf-8",
                    include_bytes!("web/workbench-agent-board.css"),
                )),
                "/workbench-entry.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-entry.js"),
                )),
                "/workbench-ui.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-ui.js"),
                )),
                "/workbench.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench.js"),
                )),
                "/workbench-dialogs.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-dialogs.js"),
                )),
                "/workbench-diagnostics.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-diagnostics.js"),
                )),
                "/workbench-diagnostics-report.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-diagnostics-report.js"),
                )),
                "/workbench-json.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-json.js"),
                )),
                "/workbench-terminal-links.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-terminal-links.js"),
                )),
                "/workbench-terminal-render.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-terminal-render.js"),
                )),
                "/workbench-terminal-state.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-terminal-state.js"),
                )),
                "/workbench-terminal-input.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-terminal-input.js"),
                )),
                "/workbench-setup.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-setup.js"),
                )),
                "/workbench-split-layout.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-split-layout.js"),
                )),
                "/workbench-widget-surfaces.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-widget-surfaces.js"),
                )),
                "/workbench-browser-preferences.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-browser-preferences.js"),
                )),
                "/workbench-widget-editor.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-widget-editor.js"),
                )),
                "/workbench-widget-template-library.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-widget-template-library.js"),
                )),
                "/workbench-settings.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-settings.js"),
                )),
                "/workbench-client-local.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-client-local.js"),
                )),
                "/workbench-coordination.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-coordination.js"),
                )),
                "/daedalus.png" => Some((
                    "image/png",
                    include_bytes!("../../../../packaging/daedalus.png"),
                )),
                "/favicon.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../packaging/daedalus.svg"),
                )),
                "/workbench-icons/tasks.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/tasks.svg"),
                )),
                "/workbench-icons/participants.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/participants.svg"),
                )),
                "/workbench-icons/inbox.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/inbox.svg"),
                )),
                "/workbench-icons/history.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/history.svg"),
                )),
                "/workbench-icons/live-output.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/live-output.svg"),
                )),
                "/workbench-icons/terminal-actions.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/terminal-actions.svg"),
                )),
                "/workbench-icons/take-size.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/take-size.svg"),
                )),
                "/workbench-icons/activity.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/activity.svg"),
                )),
                "/workbench-icons/sharing.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/sharing.svg"),
                )),
                "/workbench-icons/command-search.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/command-search.svg"),
                )),
                "/workbench-icons/split.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/split.svg"),
                )),
                "/workbench-icons/focus.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/focus.svg"),
                )),
                "/workbench-icons/board.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/board.svg"),
                )),
                "/workbench-icons/sun.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/sun.svg"),
                )),
                "/workbench-icons/moon.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/moon.svg"),
                )),
                "/workbench-icons/settings.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/settings.svg"),
                )),
                "/workbench-icons/folder.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/folder.svg"),
                )),
                "/workbench-icons/branch.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/branch.svg"),
                )),
                "/workbench-icons/add.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/add.svg"),
                )),
                "/workbench-icons/launch.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/launch.svg"),
                )),
                "/workbench-icons/close.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/close.svg"),
                )),
                "/workbench-icons/check.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/check.svg"),
                )),
                "/workbench-icons/save.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/save.svg"),
                )),
                "/workbench-icons/refresh.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/refresh.svg"),
                )),
                "/workbench-icons/agent-claude.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/agent-claude.svg"),
                )),
                "/workbench-icons/agent-codex.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/agent-codex.svg"),
                )),
                "/workbench-icons/agent-agy.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/agent-agy.svg"),
                )),
                "/workbench-icons/agent-shell.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/agent-shell.svg"),
                )),
                "/workbench-icons/search.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/search.svg"),
                )),
                "/workbench-icons/chevron-up.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/chevron-up.svg"),
                )),
                "/workbench-icons/chevron-down.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/chevron-down.svg"),
                )),
                "/workbench-icons/chevron-left.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/chevron-left.svg"),
                )),
                "/workbench-icons/chevron-right.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/chevron-right.svg"),
                )),
                "/workbench-icons/warning.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/warning.svg"),
                )),
                "/workbench-icons/output.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/output.svg"),
                )),
                "/workbench-icons/interrupt.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/interrupt.svg"),
                )),
                "/workbench-icons/copy.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/copy.svg"),
                )),
                "/workbench-icons/edit.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/edit.svg"),
                )),
                "/workbench-icons/pin.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/pin.svg"),
                )),
                "/workbench-icons/clipboard.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/clipboard.svg"),
                )),
                "/workbench-icons/image.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/image.svg"),
                )),
                "/workbench-icons/forward.svg" => Some((
                    "image/svg+xml; charset=utf-8",
                    include_bytes!("../../../../assets/workbench-icons/forward.svg"),
                )),
                "/workbench-agent-board.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-agent-board.js"),
                )),
                "/workbench-agent-plans.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_bytes!("web/workbench-agent-plans.js"),
                )),
                _ => None,
            };
            if let Some((kind, content)) = asset {
                return response(StatusCode::OK, kind, Bytes::from_static(content));
            }
        }
        if path.starts_with("/api/v2/client/") {
            if request.method() != Method::POST
                || headers
                    .get(header::ORIGIN)
                    .is_none_or(|value| value != self.origin.as_str())
                || headers
                    .get(header::CONTENT_TYPE)
                    .is_none_or(|value| value != "application/json")
            {
                return error(
                    StatusCode::FORBIDDEN,
                    "unauthorized",
                    "Use the same-origin workbench.",
                );
            }
            let credential = headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "));
            return match path {
                "/api/v2/client/register"
                    if credential
                        .is_some_and(|token| constant_time_eq(token, self.token.as_bytes())) =>
                {
                    self.register_browser(request).await
                }
                "/api/v2/client/command" => {
                    let key = credential.and_then(|key| Uuid::try_parse_ascii(key).ok());
                    match key {
                        Some(key) => self.browser_command(request, key).await,
                        None => browser_unauthorized(),
                    }
                }
                _ => browser_unauthorized(),
            };
        }
        let authorized = headers
            .get(header::AUTHORIZATION)
            .and_then(|header| header.as_bytes().strip_prefix(b"Bearer "))
            .and_then(|token| {
                if constant_time_eq(token, self.token.as_bytes()) {
                    Some(ActionOrigin::Http)
                } else {
                    self.credentials.authenticate(token)
                }
            });
        let Some(origin) = authorized else {
            return error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Open the workbench URL printed by the daemon.",
            );
        };

        match (request.method(), path) {
            (&Method::GET, "/api/v2/actions") => match CatalogScope::parse(request.uri().query()) {
                Ok(scope) => self.catalog(scope).await,
                Err(()) => invalid_action(),
            },
            (&Method::GET, "/api/v2/events") => match parse_event_cursor(request.uri().query()) {
                Ok(after) => json_response(
                    StatusCode::OK,
                    json!(self.registry.action_events_v2(after).await),
                ),
                Err(()) => error(
                    StatusCode::BAD_REQUEST,
                    "invalid_cursor",
                    "Use a daemon epoch and a nonnegative event sequence.",
                ),
            },
            (&Method::GET, "/api/v2/workspaces") => {
                self.execute_v2(read_call(V2Request::WorkspaceList {}), origin)
                    .await
            }
            (&Method::GET, path) if path.starts_with("/api/v2/workspaces/") => {
                match workspace_state_path(path, "/api/v2/workspaces/") {
                    Some(workspace_id) => {
                        self.execute_v2(
                            read_call(V2Request::WorkspaceState { workspace_id }),
                            origin,
                        )
                        .await
                    }
                    None => error(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "This route does not exist.",
                    ),
                }
            }
            (&Method::GET, "/api/v1/actions") => json_response(
                StatusCode::OK,
                json!({"version": VERSION, "actions": catalog()}),
            ),
            (&Method::GET, "/api/v1/events") => {
                let after = match request.uri().query() {
                    None => Some(0),
                    Some(query) => query
                        .strip_prefix("after=")
                        .and_then(|value| value.parse::<u64>().ok()),
                };
                match after {
                    Some(after) => json_response(
                        StatusCode::OK,
                        json!(self.registry.action_events(after).await),
                    ),
                    None => error(
                        StatusCode::BAD_REQUEST,
                        "invalid_cursor",
                        "Use a nonnegative event cursor.",
                    ),
                }
            }
            (&Method::GET, "/api/v1/workspaces") => json_response(
                StatusCode::OK,
                json!({"workspaces": self.registry.workspace_action_index().await}),
            ),
            (&Method::POST, path)
                if path.starts_with("/api/v1/actions/") || path.starts_with("/api/v2/actions/") =>
            {
                let v2 = path.starts_with("/api/v2/");
                let prefix = if v2 {
                    "/api/v2/actions/"
                } else {
                    "/api/v1/actions/"
                };
                let action_id = path.trim_start_matches(prefix).to_owned();
                if headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    != Some("application/json")
                {
                    return error(
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "invalid_content_type",
                        "Send application/json.",
                    );
                }
                let body_limit = if v2 {
                    MAX_V2_ACTION_BYTES
                } else {
                    MAX_V1_ACTION_BYTES
                };
                let read_body = Limited::new(request.into_body(), body_limit).collect();
                let Ok(Ok(body)) = tokio::time::timeout(Duration::from_secs(5), read_body).await
                else {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "invalid_body",
                        if v2 {
                            "Send a complete JSON body of at most 2 MiB."
                        } else {
                            "Send a complete JSON body of at most 32 KiB."
                        },
                    );
                };
                let body = body.to_bytes();
                if v2 {
                    return match ActionCall::from_json(&body) {
                        Ok(call) if call.request.id() == action_id => {
                            self.execute_v2(call, origin).await
                        }
                        _ => invalid_action(),
                    };
                }
                match serde_json::from_slice::<ActionRequest>(&body) {
                    Ok(action) if action.id() == action_id => self.execute(action, origin).await,
                    _ => error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "Input does not match the action schema.",
                    ),
                }
            }
            (&Method::GET, path) => {
                let workspace = workspace_state_path(path, "/api/v1/workspaces/");
                match workspace {
                    Some(id) => {
                        self.execute(ActionRequest::WorkspaceState { workspace_id: id }, origin)
                            .await
                    }
                    None => error(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "This route does not exist.",
                    ),
                }
            }
            _ => error(
                StatusCode::NOT_FOUND,
                "not_found",
                "This route does not exist.",
            ),
        }
    }

    async fn register_browser<B>(&self, request: Request<B>) -> Response<Full<Bytes>>
    where
        B: Body<Data = Bytes>,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
    {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Registration {
            session_id: Uuid,
            clipboard: bool,
        }
        let Some(registration): Option<Registration> = read_client_body(request, 1024).await else {
            return invalid_action();
        };
        match self
            .registry
            .client_local
            .register_browser(registration.session_id, registration.clipboard)
        {
            Ok(credential) => json_response(StatusCode::OK, json!({"credential": credential})),
            Err(_) => invalid_action(),
        }
    }

    async fn browser_command<B>(&self, request: Request<B>, key: Uuid) -> Response<Full<Bytes>>
    where
        B: Body<Data = Bytes>,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
    {
        let Some(command): Option<ClientCommand> =
            read_client_body(request, MAX_V2_ACTION_BYTES).await
        else {
            return invalid_action();
        };
        match self.registry.client_local_command(key, true, command).await {
            Ok(reply) => json_response(StatusCode::OK, json!(reply)),
            Err(ProtoError::Unauthorized(_)) => browser_unauthorized(),
            Err(_) => invalid_action(),
        }
    }

    async fn catalog(&self, scope: CatalogScope) -> Response<Full<Bytes>> {
        let pane = match scope.pane {
            Some(id) => self.registry.get_pane(id).await.ok(),
            None => None,
        };
        let workspace = match scope.workspace {
            Some(id) => self
                .registry
                .workspace_action_index()
                .await
                .into_iter()
                .any(|(workspace, _)| workspace == id),
            None => false,
        };
        let actions = daedalus_proto::actions_v2::catalog()
            .into_iter()
            .map(|definition| {
                let properties = &definition.input_schema["properties"]["request"]["properties"];
                let required = &definition.input_schema["properties"]["request"]["required"];
                let requires_workspace = required
                    .as_array()
                    .is_some_and(|required| required.iter().any(|item| item == "workspace_id"));
                let requires_pane = ["pane_id", "runner_pane_id", "pane"]
                    .into_iter()
                    .any(|field| properties.get(field).is_some());
                let reason = if scope.query && client_local::is_operation(&definition.id) {
                    scope
                        .session
                        .map_or(Some("Select a connected client window or tab."), |id| {
                            self.registry.client_local.unavailable(id, &definition.id)
                        })
                } else if definition.id == "terminal.preview_image" && !cfg!(unix) {
                    Some("Image previews are unavailable on this daemon host.")
                } else if scope.query && requires_workspace && !workspace {
                    Some("Select an available workspace.")
                } else if scope.query
                    && requires_pane
                    && pane.as_ref().is_none_or(|pane| {
                        scope.workspace.is_some_and(|id| pane.workspace_id() != id)
                    })
                {
                    Some("Select an available terminal in this workspace.")
                } else if scope.query
                    && definition.id == "agent.join"
                    && pane
                        .as_ref()
                        .is_some_and(|pane| pane.role() != daedalus_proto::PaneRole::Agent)
                {
                    Some("Choose an Agent terminal to join the board.")
                } else if scope.query
                    && matches!(
                        definition.id.as_str(),
                        "session.inspect" | "terminal.take_resize_ownership"
                    )
                    && scope.session.is_none()
                {
                    Some("Identify the UI session.")
                } else {
                    None
                };
                let mut entry = json!(definition);
                if scope.query || reason.is_some() {
                    entry["available"] = json!(reason.is_none());
                    entry["disabled_reason"] = json!(reason);
                }
                entry
            })
            .collect::<Vec<_>>();
        json_response(
            StatusCode::OK,
            json!({"version":daedalus_proto::actions_v2::VERSION, "actions": actions}),
        )
    }

    async fn execute_v2(&self, call: ActionCall, origin: ActionOrigin) -> Response<Full<Bytes>> {
        let mutates = call.request.mutates();
        let registry = Arc::clone(&self.registry);
        self.action_response(
            mutates,
            async move { actions::execute(&registry, call, origin).await },
            |reply| json!(reply),
        )
        .await
    }

    async fn execute(&self, action: ActionRequest, origin: ActionOrigin) -> Response<Full<Bytes>> {
        let mutates = action.mutates();
        let registry = Arc::clone(&self.registry);
        self.action_response(
            mutates,
            async move { registry.execute_action_from(action, origin).await },
            |reply| json!({"result": reply}),
        )
        .await
    }

    async fn action_response<T: Send + 'static>(
        &self,
        mutates: bool,
        execute: impl Future<Output = Result<T, ProtoError>> + Send + 'static,
        encode: impl FnOnce(T) -> Value,
    ) -> Response<Full<Bytes>> {
        let result = if mutates {
            let Ok(permit) = Arc::clone(&self.actions).try_acquire_owned() else {
                return error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "The daemon is running other actions. Try again shortly.",
                );
            };
            match tokio::spawn(async move {
                let _permit = permit;
                execute.await
            })
            .await
            {
                Ok(result) => result,
                Err(_) => Err(ProtoError::Internal("HTTP action task failed".into())),
            }
        } else {
            execute.await
        };
        match result {
            Ok(result) => json_response(StatusCode::OK, encode(result)),
            Err(failure) => {
                let status = match failure {
                    ProtoError::PaneNotFound(_) | ProtoError::WorkspaceNotFound(_) => {
                        StatusCode::NOT_FOUND
                    }
                    ProtoError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
                    ProtoError::Unauthorized(_) => StatusCode::FORBIDDEN,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                error(
                    status,
                    error_code(&failure),
                    "The daemon could not execute the action. Refresh the workspace and retry.",
                )
            }
        }
    }
}

#[derive(Default)]
struct CatalogScope {
    query: bool,
    workspace: Option<WorkspaceId>,
    pane: Option<daedalus_proto::PaneId>,
    session: Option<Uuid>,
}

impl CatalogScope {
    fn parse(query: Option<&str>) -> Result<Self, ()> {
        let mut scope = Self::default();
        if let Some(query) = query {
            scope.query = true;
            for field in query.split('&') {
                match field.split_once('=') {
                    Some(("workspace_id", value)) if scope.workspace.is_none() => {
                        scope.workspace = Some(WorkspaceId(Uuid::parse_str(value).map_err(|_| ())?))
                    }
                    Some(("pane_id", value)) if scope.pane.is_none() => {
                        scope.pane = Some(daedalus_proto::PaneId(
                            Uuid::parse_str(value).map_err(|_| ())?,
                        ))
                    }
                    Some(("session_id", value)) if scope.session.is_none() => {
                        scope.session = Some(Uuid::parse_str(value).map_err(|_| ())?)
                    }
                    _ => return Err(()),
                }
            }
        }
        Ok(scope)
    }
}

async fn read_client_body<B, T>(request: Request<B>, limit: usize) -> Option<T>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn Error + Send + Sync>>,
    T: serde::de::DeserializeOwned,
{
    let body = Limited::new(request.into_body(), limit).collect();
    let body = tokio::time::timeout(Duration::from_secs(5), body)
        .await
        .ok()?
        .ok()?;
    serde_json::from_slice(&body.to_bytes()).ok()
}

fn browser_unauthorized() -> Response<Full<Bytes>> {
    error(
        StatusCode::FORBIDDEN,
        "unauthorized",
        "This browser registration is unavailable.",
    )
}

fn read_call(request: V2Request) -> ActionCall {
    ActionCall {
        request_id: None,
        session_id: None,
        request,
    }
}

fn workspace_state_path(path: &str, prefix: &str) -> Option<WorkspaceId> {
    let target = path.strip_prefix(prefix)?.strip_suffix("/state")?;
    Uuid::parse_str(target).ok().map(WorkspaceId)
}

fn parse_event_cursor(query: Option<&str>) -> Result<Option<EventCursor>, ()> {
    let Some(query) = query else {
        return Ok(None);
    };
    let (mut epoch, mut sequence) = (None, None);
    for field in query.split('&') {
        match field.split_once('=') {
            Some(("epoch", value)) if epoch.is_none() => {
                epoch = Some(Uuid::parse_str(value).map_err(|_| ())?)
            }
            Some(("after", value)) if sequence.is_none() => {
                sequence = Some(value.parse::<u64>().map_err(|_| ())?)
            }
            _ => return Err(()),
        }
    }
    Ok(Some(EventCursor {
        epoch: epoch.ok_or(())?,
        sequence: sequence.ok_or(())?,
    }))
}

fn invalid_action() -> Response<Full<Bytes>> {
    error(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "Input does not match the action schema.",
    )
}

fn error(status: StatusCode, code: &str, message: &str) -> Response<Full<Bytes>> {
    json_response(status, json!({"error": {"code": code, "message": message}}))
}

fn json_response(status: StatusCode, value: Value) -> Response<Full<Bytes>> {
    response(status, "application/json", Bytes::from(value.to_string()))
}

fn response(status: StatusCode, kind: &str, bytes: Bytes) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", "default-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'")
        .body(Full::new(bytes))
        .expect("static HTTP response headers are valid")
}

#[cfg(test)]
mod tests;
