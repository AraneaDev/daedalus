use super::constant_time_eq;
use crate::registry::Registry;
use daedalus_proto::ProtoError;
use daedalus_proto::actions::{ActionOrigin, ActionRequest, VERSION, catalog, error_code};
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
const MAX_ACTION_BYTES: usize = 32 * 1024;

pub(super) struct WebListener {
    listener: TcpListener,
    routes: Arc<Routes>,
}

impl WebListener {
    pub(super) async fn bind(port: u16, registry: Arc<Registry>) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let host = listener.local_addr()?.to_string();
        let routes = Arc::new(Routes {
            origin: format!("http://{host}"),
            host,
            token: Uuid::new_v4().simple().to_string(),
            registry,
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
                Some(_) = connections.join_next(), if !connections.is_empty() => {},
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
        connections.shutdown().await;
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
            let asset = match path {
                "/" => Some(("text/html; charset=utf-8", include_str!("web/index.html"))),
                "/workbench.css" => {
                    Some(("text/css; charset=utf-8", include_str!("web/workbench.css")))
                }
                "/workbench.js" => Some((
                    "text/javascript; charset=utf-8",
                    include_str!("web/workbench.js"),
                )),
                _ => None,
            };
            if let Some((kind, content)) = asset {
                return response(StatusCode::OK, kind, Bytes::from_static(content.as_bytes()));
            }
        }
        let authorized = headers
            .get(header::AUTHORIZATION)
            .and_then(|header| header.as_bytes().strip_prefix(b"Bearer "))
            .is_some_and(|actual| constant_time_eq(actual, self.token.as_bytes()));
        if !authorized {
            return error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Open the workbench URL printed by the daemon.",
            );
        }

        match (request.method(), path) {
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
            (&Method::POST, path) if path.starts_with("/api/v1/actions/") => {
                let action_id = path.trim_start_matches("/api/v1/actions/").to_owned();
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
                let read_body = Limited::new(request.into_body(), MAX_ACTION_BYTES).collect();
                let Ok(Ok(body)) = tokio::time::timeout(Duration::from_secs(5), read_body).await
                else {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "invalid_body",
                        "Send a complete JSON body of at most 32 KiB.",
                    );
                };
                match serde_json::from_slice::<ActionRequest>(&body.to_bytes()) {
                    Ok(action) if action.id() == action_id => self.execute(action).await,
                    _ => error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "Input does not match the action schema.",
                    ),
                }
            }
            (&Method::GET, path) => {
                let workspace = path
                    .strip_prefix("/api/v1/workspaces/")
                    .and_then(|target| target.strip_suffix("/state"))
                    .and_then(|id| Uuid::parse_str(id).ok());
                match workspace {
                    Some(id) => {
                        self.execute(ActionRequest::WorkspaceState {
                            workspace_id: daedalus_proto::WorkspaceId(id),
                        })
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

    async fn execute(&self, action: ActionRequest) -> Response<Full<Bytes>> {
        let result = if action.mutates() {
            let Ok(permit) = Arc::clone(&self.actions).try_acquire_owned() else {
                return error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "The daemon is running other actions. Try again shortly.",
                );
            };
            let registry = Arc::clone(&self.registry);
            match tokio::spawn(async move {
                let _permit = permit;
                registry
                    .execute_action_from(action, ActionOrigin::Http)
                    .await
            })
            .await
            {
                Ok(result) => result,
                Err(_) => Err(ProtoError::Internal("HTTP action task failed".into())),
            }
        } else {
            self.registry
                .execute_action_from(action, ActionOrigin::Http)
                .await
        };
        match result {
            Ok(result) => json_response(StatusCode::OK, json!({"result": result})),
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
