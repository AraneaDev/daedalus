use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ClientMessage, ProtoError, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// An owned endpoint and token for one background read, so it can move into a spawned task.
pub(super) struct BackgroundRpc {
    endpoint: PathBuf,
    token: Option<String>,
}

impl BackgroundRpc {
    pub(super) fn new(endpoint: &Path, token: Option<&str>) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            token: token.map(str::to_owned),
        }
    }

    /// Sends `message` and waits at most `timeout` for a reply that `extract` accepts.
    ///
    /// Any other reply fails with `unexpected`, a late one with `timed_out`, and a transport
    /// error passes through. Nothing is sent until the future is polled.
    pub(super) async fn read<T>(
        self,
        label: &'static str,
        message: ClientMessage,
        timeout: Duration,
        extract: impl FnOnce(ResponsePayload) -> Option<T> + Send + 'static,
        unexpected: &'static str,
        timed_out: &'static str,
    ) -> Result<T, String> {
        self.read_if(
            label,
            message,
            timeout,
            extract,
            unexpected,
            timed_out,
            || true,
        )
        .await
    }

    /// [`Self::read`], but sends nothing and fails if `current` returns false once connected.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn read_if<T>(
        self,
        label: &'static str,
        message: ClientMessage,
        timeout: Duration,
        extract: impl FnOnce(ResponsePayload) -> Option<T> + Send + 'static,
        unexpected: &'static str,
        timed_out: &'static str,
        current: impl FnOnce() -> bool + Send,
    ) -> Result<T, String> {
        let operation = request_if(
            &self.endpoint,
            self.token.as_deref(),
            label,
            message,
            current,
        );
        match tokio::time::timeout(timeout, operation).await {
            Ok(Ok(reply)) => extract(reply).ok_or_else(|| unexpected.into()),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(timed_out.into()),
        }
    }
}

pub(super) async fn request(
    endpoint: &Path,
    auth_token: Option<&str>,
    connection: &str,
    message: ClientMessage,
) -> Result<ResponsePayload, String> {
    request_if(endpoint, auth_token, connection, message, || true).await
}

pub(super) async fn request_if(
    endpoint: &Path,
    auth_token: Option<&str>,
    connection: &str,
    message: ClientMessage,
    current: impl FnOnce() -> bool,
) -> Result<ResponsePayload, String> {
    let mut stream = connect(endpoint, auth_token, connection).await?;

    if !current() {
        return Err(format!(
            "The workspace changed before the {connection} operation was sent."
        ));
    }

    let typed = matches!(message, ClientMessage::ExecuteActionV2(_));
    let reply = call(&mut stream, connection, 2, message).await?;
    if typed {
        if let ResponsePayload::ActionV2(reply) = reply {
            return super::typed_actions::rpc_value(reply.result)
                .map_err(|error| format!("{error:?}"));
        }
        return Err(format!(
            "Unexpected typed reply on the {connection} connection."
        ));
    }
    Ok(reply)
}

pub(super) async fn connect(
    endpoint: &Path,
    auth_token: Option<&str>,
    connection: &str,
) -> Result<IpcStream, String> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut stream = IpcStream::connect(endpoint)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(token) = auth_token.filter(|token| !token.is_empty()) {
            let response = call(
                &mut stream,
                connection,
                1,
                ClientMessage::Authenticate {
                    token: token.to_owned(),
                },
            )
            .await
            .map_err(|_| format!("Authentication failed for the {connection} connection."))?;
            if response != ResponsePayload::Ok {
                return Err(format!(
                    "Unexpected authentication response for the {connection} connection."
                ));
            }
        }
        Ok::<_, String>(stream)
    })
    .await
    .map_err(|_| format!("The {connection} connection timed out."))?
}

pub(super) async fn call(
    stream: &mut IpcStream,
    connection: &str,
    id: u64,
    payload: ClientMessage,
) -> Result<ResponsePayload, String> {
    exchange(stream, connection, id, payload)
        .await?
        .map_err(|error| error.to_string())
}

pub(crate) async fn exchange(
    stream: &mut IpcStream,
    connection: &str,
    id: u64,
    payload: ClientMessage,
) -> Result<Result<ResponsePayload, ProtoError>, String> {
    write_frame(stream, &Request { id, payload })
        .await
        .map_err(|error| error.to_string())?;
    match read_frame::<_, ServerMessage>(stream)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(ServerMessage::Response {
            id: response_id,
            result,
        }) if response_id == id => Ok(result),
        Some(_) => Err(format!("Unexpected reply on the {connection} connection.")),
        None => Err(format!(
            "The {connection} connection closed before reporting a result."
        )),
    }
}
