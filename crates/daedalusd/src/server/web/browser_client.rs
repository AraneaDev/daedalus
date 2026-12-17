//! Browser client routes under `/api/v2/client/`: registration with the launch
//! token, then client-local commands authenticated by the issued browser key.

use super::{MAX_V2_ACTION_BYTES, Routes, error, invalid_action, json_response};
use crate::credential_bytes::constant_time_eq;
use daedalus_proto::ProtoError;
use daedalus_proto::actions_v2::client_local::{ClientCommand, ClientType};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes};
use hyper::{Method, Request, Response, StatusCode, header};
use serde_json::json;
use std::error::Error;
use std::time::Duration;
use uuid::Uuid;

impl Routes {
    /// Routes `/api/v2/client/*`, which authenticates with the launch token or a
    /// browser client key rather than the main credentials.
    pub(super) async fn route_browser_client<B>(&self, request: Request<B>) -> Response<Full<Bytes>>
    where
        B: Body<Data = Bytes>,
        B::Error: Into<Box<dyn Error + Send + Sync>>,
    {
        let headers = request.headers();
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
        match request.uri().path() {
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
            .register_browser(registration.session_id, registration.clipboard)
        {
            Ok(credential) => json_response(
                StatusCode::OK,
                json!({"credential": credential, "poll_viewer": true, "poll_interactive": true}),
            ),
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
        match self
            .registry
            .client_local_command(key, ClientType::Browser, command)
            .await
        {
            Ok(reply) => json_response(StatusCode::OK, json!(reply)),
            Err(ProtoError::Unauthorized(_)) => browser_unauthorized(),
            Err(_) => invalid_action(),
        }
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
