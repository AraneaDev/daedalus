//! One exclusive IPC connection carries up to sixteen independent TCP streams.
use crate::{
    CodecError, read_frame_with_limit,
    rpc::{ForwardFrame as Frame, STREAM_CHUNK, STREAM_FRAME_LIMIT},
    write_frame,
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    net::Ipv4Addr,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
};

const MAX_CONNECTIONS: usize = 16;
const QUEUE: usize = 8;

enum Side<'a> {
    Local(TcpListener, watch::Sender<usize>),
    Target(u16, &'a (dyn Fn() -> bool + Sync)),
}

impl Side<'_> {
    async fn accept(&self) -> io::Result<TcpStream> {
        match self {
            Self::Local(listener, _) => Ok(listener.accept().await?.0),
            Self::Target(..) => std::future::pending().await,
        }
    }

    fn status(&self, count: usize) {
        if let Self::Local(_, status) = self {
            status.send_replace(count);
        }
    }
}

pub async fn listen(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    listener: TcpListener,
    status: watch::Sender<usize>,
) -> Result<(), CodecError> {
    if listener.local_addr()?.ip() != Ipv4Addr::LOCALHOST {
        return Err(invalid());
    }
    run(socket, Side::Local(listener, status)).await
}

pub async fn serve(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    port: u16,
    allowed: impl Fn() -> bool + Sync,
) -> Result<(), CodecError> {
    if port == 0 {
        return Err(invalid());
    }
    run(socket, Side::Target(port, &allowed)).await
}

fn invalid() -> CodecError {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid forward").into()
}

struct Peer {
    input: mpsc::Sender<Frame>,
    ready: mpsc::Sender<()>,
    cancel: oneshot::Sender<()>,
    eof: bool,
}

enum Endpoint {
    Accepted(TcpStream),
    Connect(u16),
}

async fn run(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    side: Side<'_>,
) -> Result<(), CodecError> {
    let (mut reader, mut writer) = tokio::io::split(socket);
    let (tx, mut outgoing) = mpsc::channel::<Frame>(QUEUE);
    // Keep probes independent of traffic. A silent relay can accept small
    // writes forever, and one-way traffic does not prove a working return path.
    let (ping, mut requests) = mpsc::channel(1);
    let (pong, mut replies) = mpsc::channel(1);
    let probe = async {
        for sequence in 1..=u64::MAX {
            tokio::time::sleep(Duration::from_secs(2)).await;
            tokio::time::timeout(Duration::from_secs(8), async {
                tx.send(Frame::Ping(sequence))
                    .await
                    .map_err(|_| CodecError::Eof)?;
                if replies.recv().await != Some(sequence) {
                    return Err(invalid());
                }
                Ok(())
            })
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        }
        Err(invalid())
    };
    // Never block the frame reader on outgoing capacity. Each side
    // waits for a matching reply before sending its next probe.
    let respond = async {
        while let Some(sequence) = requests.recv().await {
            tx.send(Frame::Pong(sequence))
                .await
                .map_err(|_| CodecError::Eof)?;
        }
        Err(CodecError::Eof)
    };
    let write = async {
        while let Some(frame) = outgoing.recv().await {
            tokio::time::timeout(Duration::from_secs(10), write_frame(&mut writer, &frame))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        }
        Ok(())
    };
    let route = async {
        let mut tasks = JoinSet::<(u32, bool)>::new();
        let mut peers = HashMap::<u32, Peer>::new();
        let mut last = 0u32;
        // Never await outgoing capacity inside an event handler. Both peers
        // need to keep reading even when both IPC writers are blocked.
        let mut accepted = None;
        let mut closing = VecDeque::new();
        loop {
            // Keep the frame reader pinned across accept and completion events.
            let incoming = read_frame_with_limit::<_, Frame>(&mut reader, STREAM_FRAME_LIMIT);
            tokio::pin!(incoming);
            loop {
                let (id, endpoint) = tokio::select! {
                    socket = side.accept(), if accepted.is_none() => {
                        let socket = socket?;
                        if tasks.len() < MAX_CONNECTIONS {
                            accepted = Some(socket);
                        }
                        continue;
                    }
                    slot = tx.reserve(), if accepted.is_some() || !closing.is_empty() => {
                        let slot = slot.map_err(|_| CodecError::Eof)?;
                        if let Some(id) = closing.pop_front() {
                            slot.send(Frame::Close(id));
                            continue;
                        }
                        let socket = accepted.take().ok_or_else(invalid)?;
                        let id = last.checked_add(1).ok_or_else(invalid)?;
                        // Publish Open before the worker can enqueue any payload.
                        slot.send(Frame::Open(id));
                        (id, Endpoint::Accepted(socket))
                    }
                    Some(done) = tasks.join_next(), if !tasks.is_empty() && closing.len() < MAX_CONNECTIONS => {
                        let (id, failed) = done.map_err(io::Error::other)?;
                        peers.remove(&id);
                        side.status(tasks.len());
                        if failed {
                            closing.push_back(id);
                        }
                        continue;
                    }
                    frame = &mut incoming => match frame?.ok_or(CodecError::Eof)? {
                        Frame::Stop => return Ok(()),
                        Frame::Ping(sequence) => {
                            ping.try_send(sequence).map_err(|_| invalid())?;
                            break;
                        }
                        Frame::Pong(sequence) => {
                            pong.try_send(sequence).map_err(|_| invalid())?;
                            break;
                        }
                        Frame::Open(id) => {
                            let Side::Target(port, allowed) = side else {
                                return Err(invalid());
                            };
                            if id <= last || !allowed() {
                                return Err(invalid());
                            }
                            if tasks.len() >= MAX_CONNECTIONS {
                                // A peer that opens indefinitely without reading
                                // rejections must not grow the backlog.
                                if closing.len() >= MAX_CONNECTIONS {
                                    return Err(invalid());
                                }
                                last = id;
                                closing.push_back(id);
                                break;
                            }
                            (id, Endpoint::Connect(port))
                        }
                        Frame::Ready(id) => {
                            if id == 0 || id > last {
                                return Err(invalid());
                            }
                            // The reader can have sent its FIN before a late acknowledgment.
                            if let Some(peer) = peers.get(&id)
                                && let Err(mpsc::error::TrySendError::Full(())) = peer.ready.try_send(())
                            {
                                return Err(invalid());
                            }
                            break;
                        }
                        Frame::Close(id) => {
                            if id == 0 || id > last {
                                return Err(invalid());
                            }
                            if let Some(peer) = peers.remove(&id) {
                                let _ = peer.cancel.send(());
                            }
                            break;
                        }
                        data @ (Frame::Data(id, _) | Frame::Eof(id)) => {
                            // Late frames can cross a Close on the wire. Never reuse IDs.
                            if id == 0 || id > last {
                                return Err(invalid());
                            }
                            if let Some(peer) = peers.get_mut(&id) {
                                if peer.eof {
                                    return Err(invalid());
                                }
                                peer.eof = matches!(data, Frame::Eof(_));
                                if peer.input.try_send(data).is_err() {
                                    // Dropping cancel signals a local failure to this worker only.
                                    peers.remove(&id);
                                }
                            }
                            break;
                        }
                    }
                };
                last = id;
                let (input, rx) = mpsc::channel(QUEUE);
                let (ready, credits) = mpsc::channel(QUEUE);
                let (cancel, stop) = oneshot::channel();
                peers.insert(
                    id,
                    Peer {
                        input,
                        ready,
                        cancel,
                        eof: false,
                    },
                );
                let output = tx.clone();
                tasks.spawn(async move {
                    let failed = tokio::select! {
                        biased;
                        result = stop => result.is_err(),
                        result = transfer(id, endpoint, rx, credits, output) => result.is_err(),
                    };
                    (id, failed)
                });
                side.status(tasks.len());
                if matches!(side, Side::Target(..)) {
                    break;
                }
            }
        }
    };
    tokio::select! {
        result = probe => result,
        result = respond => result,
        result = write => result,
        result = route => result,
    }
}

async fn transfer(
    id: u32,
    endpoint: Endpoint,
    mut input: mpsc::Receiver<Frame>,
    mut credits: mpsc::Receiver<()>,
    output: mpsc::Sender<Frame>,
) -> io::Result<()> {
    let mut socket = match endpoint {
        Endpoint::Accepted(socket) => socket,
        Endpoint::Connect(port) => TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?,
    };
    let (mut reader, mut writer) = socket.split();
    let send = async {
        let mut buf = vec![0; STREAM_CHUNK];
        // Each sender starts with eight credits. Once spent, a TCP write at
        // the far end must complete before we take another chunk from TCP.
        let mut initial = QUEUE;
        loop {
            if initial > 0 {
                initial -= 1;
            } else {
                tokio::time::timeout(Duration::from_secs(5), credits.recv())
                    .await
                    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
                    .ok_or(io::ErrorKind::BrokenPipe)?;
            }
            let n = reader.read(&mut buf).await?;
            let frame = if n == 0 {
                Frame::Eof(id)
            } else {
                Frame::Data(id, buf[..n].to_vec())
            };
            output
                .send(frame)
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            if n == 0 {
                return Ok(());
            }
        }
    };
    let receive = async {
        while let Some(Frame::Data(_, bytes)) = input.recv().await {
            writer.write_all(&bytes).await?;
            output
                .send(Frame::Ready(id))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        }
        writer.shutdown().await
    };
    // A FIN only ends one direction. The response can arrive after request EOF.
    tokio::try_join!(send, receive)?;
    Ok(())
}
