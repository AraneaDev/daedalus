use daedalus_proto::remote::{SshTarget, SshTunnel};
use daedalus_proto::transport::{IpcEndpoint, IpcStream, parse_endpoint};
use daedalus_proto::{
    ClientMessage, Request, ResponsePayload, ServerEvent, ServerMessage, read_frame, write_frame,
};
use std::collections::VecDeque;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::fd::AsFd as OutputHandle;
#[cfg(windows)]
use std::os::windows::io::AsHandle as OutputHandle;
use std::path::{Path, PathBuf};

pub type ClientError = Box<dyn std::error::Error>;
const MAX_EVENTS_BEFORE_SUBSCRIBE_REPLY: usize = 16;

#[derive(Clone, Copy)]
enum ConnectionKind {
    Local,
    Ssh,
    Tcp,
}

impl ConnectionKind {
    fn for_socket(socket: &Path) -> Self {
        if socket
            .to_str()
            .is_some_and(|path| path.starts_with("ssh://"))
        {
            Self::Ssh
        } else if matches!(parse_endpoint(socket), IpcEndpoint::Tcp(_)) {
            Self::Tcp
        } else {
            Self::Local
        }
    }

    fn resolve_directory(self, dir: Option<PathBuf>) -> io::Result<PathBuf> {
        match self {
            Self::Ssh => Ok(dir.unwrap_or_else(|| PathBuf::from("."))),
            // A loopback TCP endpoint can lead to another filesystem (WSL or a tunnel).
            Self::Tcp => dir
                .filter(|path| absolute_daemon_directory(path))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "A TCP connection needs an absolute directory on the daemon host or a target ID.",
                    )
                }),
            Self::Local => match dir {
                Some(dir) if dir.has_root() => Ok(dir),
                Some(dir) => {
                    let joined = std::env::current_dir()?.join(dir);
                    Ok(daedalus_proto::strip_windows_verbatim_prefix(
                        std::fs::canonicalize(&joined).unwrap_or(joined),
                    ))
                }
                None => std::env::current_dir(),
            },
        }
    }
}

fn absolute_daemon_directory(path: &Path) -> bool {
    // Determine the syntax of the supplied path without consulting the local filesystem.
    if path.is_absolute() {
        return true;
    }
    let path = path.as_os_str().as_encoded_bytes();
    let separator = |byte| matches!(byte, b'/' | b'\\');
    let drive_rooted = |path: &[u8]| matches!(path, [drive, b':', root, ..] if drive.is_ascii_alphabetic() && separator(*root));
    let unc_rooted = |path: &[u8]| {
        let mut parts = path.split(|&byte| separator(byte));
        matches!((parts.next(), parts.next()), (Some(server), Some(share)) if !server.is_empty() && !share.is_empty())
    };

    if let Some(path) = path.strip_prefix(br"\\?\") {
        return drive_rooted(path)
            || (path
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(br"UNC\"))
                && unc_rooted(&path[4..]));
    }
    !path.starts_with(br"\\.\")
        && (path.starts_with(b"/")
            || drive_rooted(path)
            || path.strip_prefix(br"\\").is_some_and(unc_rooted))
}

/// A selection guard, independent of display names and token values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Destination {
    host: Option<uuid::Uuid>,
    digest: [u8; 32],
}

impl Destination {
    pub(crate) fn new(
        host: Option<&daedalus_proto::hosts::SavedHost>,
        socket: &Path,
        server: Option<&str>,
        owner: bool,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let credential = host.and_then(|h| h.token_env.as_deref());
        let mut hash = Sha256::new();
        hash.update([u8::from(owner)]);
        for value in [
            server.unwrap_or_default().as_bytes(),
            credential.unwrap_or_default().as_bytes(),
            socket.as_os_str().as_encoded_bytes(),
        ] {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value);
        }
        Self {
            host: host.map(|h| h.id),
            digest: hash.finalize().into(),
        }
    }

    pub(crate) fn parse(host: &str, digest: &str) -> Option<Self> {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        Some(Self {
            host: if host == "local" {
                None
            } else {
                Some(host.parse().ok()?)
            },
            digest: URL_SAFE_NO_PAD.decode(digest).ok()?.try_into().ok()?,
        })
    }

    pub(crate) fn host(self) -> String {
        self.host
            .map_or_else(|| "local".into(), |id| id.to_string())
    }

    pub(crate) fn digest(self) -> String {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        URL_SAFE_NO_PAD.encode(self.digest)
    }
}

// A pipe reader may stop consuming at any time. A detached thread using a
// separate handle keeps both Tokio shutdown and Rust stdout cleanup independent
// of that reader. Await each write before reading more or removing a job.
type WriteRequest = (Vec<u8>, tokio::sync::oneshot::Sender<io::Result<()>>);
pub(crate) struct Output<T> {
    stream: T,
    writer: Option<std::sync::mpsc::SyncSender<WriteRequest>>,
}

impl<T: OutputHandle> Output<T> {
    pub(crate) fn new(stream: T) -> Self {
        Self {
            stream,
            writer: None,
        }
    }

    pub(crate) async fn write(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        if self.writer.is_none() {
            #[cfg(unix)]
            let handle = self.stream.as_fd().try_clone_to_owned()?;
            #[cfg(windows)]
            let handle = self.stream.as_handle().try_clone_to_owned()?;
            let mut file = std::fs::File::from(handle);
            let (tx, rx) = std::sync::mpsc::sync_channel::<WriteRequest>(1);
            std::thread::Builder::new().spawn(move || {
                for (bytes, done) in rx {
                    let result = file.write_all(&bytes).and_then(|_| file.flush());
                    if done.send(result).is_err() {
                        break;
                    }
                }
            })?;
            self.writer = Some(tx);
        }
        let (done, result) = tokio::sync::oneshot::channel();
        self.writer
            .as_ref()
            .unwrap()
            .try_send((bytes, done))
            .map_err(|_| io::Error::other("Output writer stopped."))?;
        result.await.map_err(io::Error::other)?
    }
}

pub struct DaemonClient {
    /// Shell-quoted, credential-free global flags for the connected target.
    pub(crate) reconnect_args: Option<String>,
    pub(crate) destination: Option<Destination>,
    pub(crate) expected_instance: Option<uuid::Uuid>,
    stream: IpcStream,
    connection_kind: ConnectionKind,
    next_id: u64,
    pending_events: VecDeque<ServerEvent>,
    _tunnel: Option<SshTunnel>,
}

impl DaemonClient {
    pub(crate) fn from_ssh_relay(child: tokio::process::Child) -> Self {
        Self {
            reconnect_args: None,
            destination: None,
            expected_instance: None,
            stream: IpcStream::from_process(child),
            connection_kind: ConnectionKind::Ssh,
            // The remote CLI used request 1 to authenticate this stream.
            next_id: 2,
            pending_events: VecDeque::new(),
            _tunnel: None,
        }
    }

    pub(crate) fn local_graphics_import(&self) -> bool {
        self.shares_local_filesystem()
    }

    pub(crate) fn shares_local_filesystem(&self) -> bool {
        matches!(self.connection_kind, ConnectionKind::Local)
            && !matches!(self.stream, IpcStream::Tcp(_) | IpcStream::Process(_))
    }

    pub(crate) fn into_stream(self) -> IpcStream {
        self.stream
    }

    #[allow(dead_code)]
    pub async fn connect(socket: &Path) -> Result<Self, ClientError> {
        Self::connect_with_auth(socket, None).await
    }

    pub(crate) async fn connect_owner(
        server: &daedalus_proto::NamedServer,
    ) -> Result<Self, ClientError> {
        let token = server.owner_token()?;
        let stream = IpcStream::connect(&server.socket_path()).await?;
        server.check_owner_peer(&stream)?;
        Self::authenticate(stream, ConnectionKind::Local, None, Some(&token)).await
    }

    pub async fn connect_with_auth(
        socket: &Path,
        auth_token: Option<&str>,
    ) -> Result<Self, ClientError> {
        let connection_kind = ConnectionKind::for_socket(socket);
        let (stream, tunnel) = if matches!(connection_kind, ConnectionKind::Ssh) {
            let target = SshTarget::parse(&socket.to_string_lossy())?;
            let tunnel = SshTunnel::start(target).await?;
            let stream = IpcStream::connect(tunnel.local_endpoint()).await?;
            (stream, Some(tunnel))
        } else {
            (IpcStream::connect(socket).await?, None)
        };

        Self::authenticate(stream, connection_kind, tunnel, auth_token).await
    }

    async fn authenticate(
        stream: IpcStream,
        connection_kind: ConnectionKind,
        tunnel: Option<SshTunnel>,
        auth_token: Option<&str>,
    ) -> Result<Self, ClientError> {
        let mut client = Self {
            reconnect_args: None,
            destination: None,
            expected_instance: None,
            stream,
            connection_kind,
            next_id: 1,
            pending_events: VecDeque::new(),
            _tunnel: tunnel,
        };

        if let Some(token) = auth_token.filter(|t| !t.is_empty()) {
            match client
                .request(ClientMessage::Authenticate {
                    token: token.to_string(),
                })
                .await
            {
                Ok(ResponsePayload::Ok) => {}
                // Even an unexpected payload or codec error may echo the secret.
                _ => return Err("daemon authentication failed".into()),
            }
        }

        Ok(client)
    }

    pub(crate) fn resolve_directory(&self, dir: Option<PathBuf>) -> io::Result<PathBuf> {
        self.connection_kind.resolve_directory(dir)
    }

    pub(crate) fn resolve_target_directory(
        &self,
        has_direct_id: bool,
        dir: Option<PathBuf>,
    ) -> io::Result<Option<PathBuf>> {
        if has_direct_id {
            Ok(None)
        } else {
            self.resolve_directory(dir).map(Some)
        }
    }

    /// Keep the tunnel guard alive for the lifetime of the exclusive protocol.
    pub(crate) async fn begin_stream(
        &mut self,
        confirm: ClientMessage,
    ) -> Result<&mut IpcStream, ClientError> {
        match self.request(confirm).await {
            Ok(ResponsePayload::Ok) => Ok(&mut self.stream),
            _ => {
                Err("Daemon declined the stream. Check owner permission and daemon support.".into())
            }
        }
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

    #[test]
    fn local_directory_resolution_keeps_the_client_working_directory() {
        let connection = ConnectionKind::for_socket(Path::new("daemon.sock"));
        let cwd = std::env::current_dir().unwrap();
        let canonical = daedalus_proto::strip_windows_verbatim_prefix(cwd.canonicalize().unwrap());
        assert_eq!(connection.resolve_directory(None).unwrap(), cwd);
        assert_eq!(
            connection.resolve_directory(Some(".".into())).unwrap(),
            canonical
        );
        let rooted = PathBuf::from("/home/developer/project");
        assert_eq!(
            connection.resolve_directory(Some(rooted.clone())).unwrap(),
            rooted
        );
    }

    #[test]
    fn ssh_directory_resolution_uses_the_daemon_working_directory() {
        let connection = ConnectionKind::for_socket(Path::new("ssh://devbox/run/daemon.sock"));
        assert_eq!(connection.resolve_directory(None).unwrap(), Path::new("."));
        for dir in [
            "relative/../project",
            "/home/developer/project",
            r"C:\dev\project",
        ] {
            assert_eq!(
                connection.resolve_directory(Some(dir.into())).unwrap(),
                Path::new(dir)
            );
        }
    }

    #[test]
    fn tcp_directory_resolution_requires_a_fully_qualified_daemon_path() {
        let connection = ConnectionKind::for_socket(Path::new("tcp://localhost:7777"));
        for dir in [
            "/home/developer/project",
            r"C:\dev\project",
            "C:/dev/project",
            r"\\server\share\project",
            r"\\?\C:\dev\project",
            r"\\?\UNC\server\share\project",
        ] {
            assert_eq!(
                connection.resolve_directory(Some(dir.into())).unwrap(),
                Path::new(dir)
            );
        }
        for dir in [
            None,
            Some("relative"),
            Some(r"C:relative"),
            Some(r"\drive-relative"),
        ] {
            assert_eq!(
                connection
                    .resolve_directory(dir.map(PathBuf::from))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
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
    async fn authentication_failures_never_display_the_peers_response() {
        let secret = "private-token";
        for result in [
            Err(daedalus_proto::ProtoError::Unauthorized(secret.into())),
            Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                version: secret.into(),
                ..Default::default()
            })),
        ] {
            let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
                .await
                .unwrap();
            let endpoint = listener.local_endpoint();
            let peer = async {
                let mut stream = listener.accept().await.unwrap();
                let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
                write_frame(&mut stream, &ServerMessage::Response { id: req.id, result })
                    .await
                    .unwrap();
            };
            let (response, ()) = tokio::join!(
                DaemonClient::connect_with_auth(&endpoint, Some(secret)),
                peer
            );
            let error = response.err().expect("expected authentication failure");
            assert_eq!(error.to_string(), "daemon authentication failed");
            assert!(!format!("{error:?}").contains(secret));
        }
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
