use daedalus_proto::remote::{SshTarget, SshTunnel};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ClientMessage, Request, ResponsePayload, ServerEvent, ServerMessage, read_frame, write_frame,
};
use std::collections::VecDeque;
use std::path::Path;

pub type ClientError = Box<dyn std::error::Error>;
const MAX_EVENTS_BEFORE_SUBSCRIBE_REPLY: usize = 16;

pub struct DaemonClient {
    stream: IpcStream,
    next_id: u64,
    pending_events: VecDeque<ServerEvent>,
    _tunnel: Option<SshTunnel>,
}

impl DaemonClient {
    #[allow(dead_code)]
    pub async fn connect(socket: &Path) -> Result<Self, ClientError> {
        Self::connect_with_auth(socket, None).await
    }

    pub async fn connect_with_auth(
        socket: &Path,
        auth_token: Option<&str>,
    ) -> Result<Self, ClientError> {
        let socket_str = socket.to_string_lossy();
        let (stream, tunnel) = if socket_str.starts_with("ssh://") {
            let target = SshTarget::parse(&socket_str)?;
            let tunnel = SshTunnel::start(target).await?;
            let stream = IpcStream::connect(tunnel.local_endpoint()).await?;
            (stream, Some(tunnel))
        } else {
            (IpcStream::connect(socket).await?, None)
        };

        let mut client = Self {
            stream,
            next_id: 1,
            pending_events: VecDeque::new(),
            _tunnel: tunnel,
        };

        if let Some(token) = auth_token.filter(|t| !t.is_empty()) {
            match client
                .request(ClientMessage::Authenticate {
                    token: token.to_string(),
                })
                .await?
            {
                ResponsePayload::Ok => {}
                other => return Err(format!("unexpected authenticate response: {other:?}").into()),
            }
        }

        Ok(client)
    }

    pub async fn request(
        &mut self,
        payload: ClientMessage,
    ) -> Result<ResponsePayload, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let subscribing = matches!(payload, ClientMessage::Subscribe { .. });
        let mut early_events = VecDeque::new();
        write_frame(&mut self.stream, &Request { id, payload }).await?;
        loop {
            match read_frame::<_, ServerMessage>(&mut self.stream).await? {
                Some(ServerMessage::Response { id: rid, result }) if rid == id => {
                    let reply = result?;
                    if subscribing && reply == ResponsePayload::Ok {
                        self.pending_events = early_events;
                    }
                    return Ok(reply);
                }
                Some(ServerMessage::Event(event)) if subscribing => {
                    if early_events.len() == MAX_EVENTS_BEFORE_SUBSCRIBE_REPLY {
                        return Err(
                            "too many events before the daemon acknowledged subscription".into(),
                        );
                    }
                    early_events.push_back(event);
                }
                Some(ServerMessage::Event(_)) => continue,
                Some(other) => return Err(format!("unexpected message: {other:?}").into()),
                None => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "daemon closed connection",
                    )
                    .into());
                }
            }
        }
    }

    pub async fn next_event(&mut self) -> Result<Option<ServerEvent>, Box<dyn std::error::Error>> {
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(Some(event));
        }
        loop {
            match read_frame::<_, ServerMessage>(&mut self.stream).await? {
                Some(ServerMessage::Event(evt)) => return Ok(Some(evt)),
                Some(ServerMessage::Response { .. }) => continue,
                None => return Ok(None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{PaneId, transport::IpcListener};

    async fn connection() -> (DaemonClient, IpcStream) {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let (client, stream) = tokio::join!(DaemonClient::connect(&endpoint), listener.accept());
        (client.unwrap(), stream.unwrap())
    }

    #[tokio::test]
    async fn request_matches_its_response_after_an_event_and_event_reader_skips_replies() {
        let (mut client, mut peer) = connection().await;
        let pane_id = PaneId::new();
        let server = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            assert!(matches!(request.payload, ClientMessage::Ping));
            let event = ServerMessage::Event(ServerEvent::ResyncRequired { pane_id });
            write_frame(&mut peer, &event).await.unwrap();
            let reply = ServerMessage::Response {
                id: request.id,
                result: Ok(ResponsePayload::Ok),
            };
            write_frame(&mut peer, &reply).await.unwrap();
            write_frame(&mut peer, &reply).await.unwrap();
            write_frame(&mut peer, &event).await.unwrap();
            drop(peer);
        };
        let consumer = async {
            assert_eq!(
                client.request(ClientMessage::Ping).await.unwrap(),
                ResponsePayload::Ok
            );
            assert!(
                matches!(client.next_event().await.unwrap(), Some(ServerEvent::ResyncRequired { pane_id: id }) if id == pane_id)
            );
            assert!(client.next_event().await.unwrap().is_none());
        };
        tokio::join!(server, consumer);
    }

    #[tokio::test]
    async fn subscribe_delivers_early_events_before_later_events() {
        let (mut client, mut peer) = connection().await;
        let panes = [PaneId::new(), PaneId::new(), PaneId::new()];
        let server = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            assert!(matches!(request.payload, ClientMessage::Subscribe { .. }));
            for pane_id in &panes[..2] {
                write_frame(
                    &mut peer,
                    &ServerMessage::Event(ServerEvent::ResyncRequired { pane_id: *pane_id }),
                )
                .await
                .unwrap();
            }
            write_frame(
                &mut peer,
                &ServerMessage::Response {
                    id: request.id,
                    result: Ok(ResponsePayload::Ok),
                },
            )
            .await
            .unwrap();
            write_frame(
                &mut peer,
                &ServerMessage::Event(ServerEvent::ResyncRequired { pane_id: panes[2] }),
            )
            .await
            .unwrap();
            drop(peer);
        };
        let consumer = async {
            assert_eq!(
                client
                    .request(ClientMessage::Subscribe {
                        pane_ids: None,
                        project_setup_events: false,
                    })
                    .await
                    .unwrap(),
                ResponsePayload::Ok
            );
            for pane_id in panes {
                assert!(matches!(client.next_event().await.unwrap(),
                    Some(ServerEvent::ResyncRequired { pane_id: id }) if id == pane_id));
            }
            assert!(client.next_event().await.unwrap().is_none());
        };
        tokio::join!(server, consumer);
    }

    #[tokio::test]
    async fn subscribe_bounds_the_unacknowledged_event_prefix() {
        let (mut client, mut peer) = connection().await;
        let server = async {
            let _: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let event = ServerMessage::Event(ServerEvent::ResyncRequired {
                pane_id: PaneId::new(),
            });
            for _ in 0..=MAX_EVENTS_BEFORE_SUBSCRIBE_REPLY {
                write_frame(&mut peer, &event).await.unwrap();
            }
            drop(peer);
        };
        let consumer = async {
            let error = client
                .request(ClientMessage::Subscribe {
                    pane_ids: None,
                    project_setup_events: false,
                })
                .await
                .unwrap_err();
            assert!(error.to_string().contains("too many events"));
            assert!(client.next_event().await.unwrap().is_none());
        };
        tokio::join!(server, consumer);
    }

    #[tokio::test]
    async fn request_rejects_mismatched_response_ids_and_premature_eof() {
        for mismatch in [true, false] {
            let (mut client, mut peer) = connection().await;
            let server = async {
                let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
                if mismatch {
                    write_frame(
                        &mut peer,
                        &ServerMessage::Response {
                            id: request.id + 1,
                            result: Ok(ResponsePayload::Ok),
                        },
                    )
                    .await
                    .unwrap();
                }
                drop(peer);
            };
            let (_, response) = tokio::join!(server, client.request(ClientMessage::Ping));
            let err = response.unwrap_err();
            if mismatch {
                assert!(err.to_string().contains("unexpected message"));
            } else {
                assert_eq!(
                    err.downcast_ref::<std::io::Error>().unwrap().kind(),
                    std::io::ErrorKind::UnexpectedEof
                );
            }
        }
    }
}
