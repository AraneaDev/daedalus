use super::constant_time_eq;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::{
    ClientMessage, ProtoError, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
};
use std::io;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, sleep_until};
use tracing::{debug, warn};

#[derive(Default)]
pub(super) struct Credentials {
    shared: Option<String>,
    human: Option<String>,
    automation: Option<String>,
}

impl Credentials {
    pub(super) fn shared(shared: Option<String>) -> Self {
        Self {
            shared,
            ..Self::default()
        }
    }

    pub(super) fn configure_roles(
        &mut self,
        human: Option<String>,
        automation: Option<String>,
    ) -> io::Result<()> {
        let values = [
            self.shared.as_deref(),
            human.as_deref(),
            automation.as_deref(),
        ];
        if [human.as_deref(), automation.as_deref()]
            .into_iter()
            .flatten()
            .any(|token| token.trim().is_empty())
            || [(0, 1), (0, 2), (1, 2)].into_iter().any(|(left, right)| {
                values[left]
                    .zip(values[right])
                    .is_some_and(|(a, b)| constant_time_eq(a.as_bytes(), b.as_bytes()))
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Action credentials must be nonblank and distinct from each other and the shared token.",
            ));
        }
        self.human = human;
        self.automation = automation;
        Ok(())
    }

    pub(super) fn default_ipc_origin(&self) -> Option<ActionOrigin> {
        self.shared.is_none().then_some(ActionOrigin::DaemonRpc)
    }

    pub(super) fn authenticate_ipc(&self, token: &str) -> Result<ActionOrigin, ProtoError> {
        if self.shared.is_none() && self.human.is_none() && self.automation.is_none() {
            return Ok(ActionOrigin::DaemonRpc);
        }
        self.authenticate(token.as_bytes())
            .ok_or_else(|| ProtoError::Unauthorized("invalid authentication token".into()))
    }

    pub(super) async fn authenticate_connection(
        &self,
        stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
        deadline: Option<Instant>,
    ) -> Option<ActionOrigin> {
        if let Some(origin) = self.default_ipc_origin() {
            return Some(origin);
        }

        let handshake = async {
            loop {
                let request = match read_frame::<_, Request>(stream).await {
                    Ok(Some(request)) => request,
                    Ok(None) => return None,
                    Err(error) => {
                        warn!(kind = ?std::mem::discriminant(&error), "client protocol error; disconnecting");
                        return None;
                    }
                };
                let result = match request.payload {
                    ClientMessage::Authenticate { token } => self.authenticate_ipc(&token),
                    _ => Err(ProtoError::Unauthorized("authentication required".into())),
                };
                let origin = result.as_ref().ok().copied();
                let response = ServerMessage::Response {
                    id: request.id,
                    result: result.map(|_| ResponsePayload::Ok),
                };
                if let Err(error) = write_frame(stream, &response).await {
                    debug!(%error, "client write failed");
                    return None;
                }
                if origin.is_some() {
                    return origin;
                }
            }
        };
        let Some(deadline) = deadline else {
            return handshake.await;
        };
        tokio::select! {
            biased;
            _ = sleep_until(deadline) => {
                debug!("RPC authentication deadline elapsed");
                None
            }
            origin = handshake => origin,
        }
    }

    pub(super) fn authenticate(&self, token: &[u8]) -> Option<ActionOrigin> {
        let matches = |candidate: Option<&String>| {
            candidate.is_some_and(|candidate| constant_time_eq(token, candidate.as_bytes()))
        };
        let human = matches(self.human.as_ref());
        let automation = matches(self.automation.as_ref());
        let shared = matches(self.shared.as_ref());
        if human {
            Some(ActionOrigin::HumanAuthenticated)
        } else if automation {
            Some(ActionOrigin::AutomationAuthenticated)
        } else if shared {
            Some(ActionOrigin::DaemonRpc)
        } else {
            None
        }
    }
}

#[cfg(test)]
#[test]
fn distinct_credentials_resolve_roles_without_promoting_shared_tokens() {
    let mut credentials = Credentials::shared(Some("shared key".into()));
    assert!(
        credentials
            .configure_roles(Some("shared key".into()), None)
            .is_err()
    );
    assert!(
        credentials
            .configure_roles(Some("same".into()), Some("same".into()))
            .is_err()
    );
    credentials
        .configure_roles(Some("reader".into()), Some("runner".into()))
        .unwrap();
    assert_eq!(
        credentials.authenticate(b"reader"),
        Some(ActionOrigin::HumanAuthenticated)
    );
    assert_eq!(
        credentials.authenticate(b"runner"),
        Some(ActionOrigin::AutomationAuthenticated)
    );
    assert_eq!(
        credentials.authenticate(b"shared key"),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(credentials.authenticate(b"missing"), None);
}

#[cfg(test)]
#[test]
fn ipc_origin_and_explicit_authentication_follow_the_credential_configuration() {
    let mut credentials = Credentials::default();
    assert_eq!(
        credentials.default_ipc_origin(),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(
        credentials.authenticate_ipc("legacy").unwrap(),
        ActionOrigin::DaemonRpc
    );

    credentials
        .configure_roles(Some("reader".into()), None)
        .unwrap();
    assert_eq!(
        credentials.default_ipc_origin(),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(
        credentials.authenticate_ipc("reader").unwrap(),
        ActionOrigin::HumanAuthenticated
    );
    assert!(matches!(
        credentials.authenticate_ipc("unknown"),
        Err(ProtoError::Unauthorized(_))
    ));

    credentials
        .configure_roles(None, Some("runner".into()))
        .unwrap();
    assert_eq!(
        credentials.authenticate_ipc("runner").unwrap(),
        ActionOrigin::AutomationAuthenticated
    );
    assert!(matches!(
        credentials.authenticate_ipc("unknown"),
        Err(ProtoError::Unauthorized(_))
    ));

    let credentials = Credentials::shared(Some("shared key".into()));
    assert_eq!(credentials.default_ipc_origin(), None);
    assert_eq!(
        credentials.authenticate_ipc("shared key").unwrap(),
        ActionOrigin::DaemonRpc
    );
}

#[cfg(test)]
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
    assert_eq!(
        credentials
            .authenticate_connection(&mut server, Some(deadline))
            .await,
        None
    );
}

#[cfg(test)]
#[tokio::test]
async fn successful_handshake_leaves_the_following_request_for_dispatch() {
    let credentials = Credentials::shared(Some("shared key".into()));
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    for deadline in [None, Some(deadline)] {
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
            credentials
                .authenticate_connection(&mut server, deadline)
                .await,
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
}
