//! Live terminals whose PTYs and screens belong to a small, stable supervisor.
//! Daemon generations never inherit the PTY itself or replay a launch command.
use daedalus_proto::{
    ClientMessage, GridSnapshot, PaneId, PaneRole, PaneSummary, Request, ResponsePayload,
    ServerEvent, ServerMessage, WorkspaceId, read_frame, transport::IpcStream, write_frame,
};
use daedalusd::{
    pane_actor::{PaneHandle, live},
    server::DaemonServer,
    shell_integration::ShellLaunchSpec,
    supervisor::{LiveCapabilities, Supervisor},
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::{
    fd::{AsFd, OwnedFd},
    unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
#[cfg(unix)]
use tokio::{
    net::UnixStream,
    signal::unix::{SignalKind, signal},
    time::sleep,
};
use tokio::{
    process::{Child, Command},
    sync::broadcast,
    time::timeout,
};
use uuid::Uuid;
#[cfg(windows)]
mod windows;

#[derive(Serialize, Deserialize)]
struct Offer {
    limits: LiveCapabilities,
    count: usize,
    parent: u32,
}

async fn receive<T: serde::de::DeserializeOwned>(stream: &mut impl live::Bridge) -> io::Result<T> {
    match read_frame(stream).await {
        Ok(Some(value)) => Ok(value),
        Err(daedalus_proto::CodecError::Decode(_)) => Err(io::Error::other(
            "Incompatible live handoff protocol. Explicit restart required.",
        )),
        Ok(None) => Err(io::Error::other(
            "Live handoff interrupted. Incompatible peers require an explicit restart.",
        )),
        Err(error) => Err(io::Error::other(error)),
    }
}

async fn receive_batches(
    stream: &mut impl live::Bridge,
    count: usize,
    batch: usize,
) -> io::Result<Vec<(PaneSummary, u32)>> {
    let mut panes = Vec::with_capacity(count);
    let mut seen = std::collections::HashSet::new();
    while panes.len() < count {
        let (offset, chunk): (usize, Vec<(PaneSummary, u32)>) = receive(stream).await?;
        if offset != panes.len()
            || chunk.len() != batch.min(count - offset)
            || chunk
                .iter()
                .any(|(summary, pid)| *pid == 0 || !seen.insert(summary.id))
        {
            return Err(io::Error::other("Invalid live pane batch"));
        }
        panes.extend(chunk);
    }
    Ok(panes)
}

#[derive(Serialize, Deserialize)]
struct Init {
    cwd: PathBuf,
    socket: PathBuf,
    token: Option<String>,
}

// An unguessable short name leaves room for Unix socket path limits.
fn staging(socket: &Path) -> PathBuf {
    socket.with_file_name(format!(
        ".dd-{}",
        &Uuid::new_v4().simple().to_string()[..16]
    ))
}

#[cfg(unix)]
fn owned_socket(path: &Path) -> io::Result<(u64, u64)> {
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_socket() || meta.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err(io::Error::other("Expected a private Daedalus Unix socket"));
    }
    Ok((meta.dev(), meta.ino()))
}

struct Generation {
    id: Uuid,
    child: Child,
    relay: tokio::task::JoinHandle<io::Result<()>>,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    path: PathBuf,
}
impl Drop for Generation {
    fn drop(&mut self) {
        self.relay.abort();
    }
}
impl Generation {
    async fn connect(&self, path: &Path) -> io::Result<IpcStream> {
        let stream = IpcStream::connect(path).await?;
        #[cfg(windows)]
        windows::check_server(&stream, self.child.id())?;
        Ok(stream)
    }

    async fn stop(&mut self) {
        self.relay.abort();
        let _ = self.child.kill().await;
    }
}

struct Keeper {
    active: live::ActiveWorker,
    socket: PathBuf,
    binary: PathBuf,
    cwd: PathBuf,
    token: Option<String>,
    panes: Vec<(PaneHandle, u32)>,
    events: broadcast::Sender<ServerEvent>,
}

fn screen_continues(mut before: GridSnapshot, mut frame: GridSnapshot) -> bool {
    if frame.pane_id != before.pane_id {
        return false;
    }
    if frame.seq != before.seq {
        return frame.seq > before.seq;
    }
    // Playing images sample their clock at snapshot time without emitting output.
    for screen in [&mut before, &mut frame] {
        for image in screen.rows_data.iter_mut().flat_map(|row| &mut row.images) {
            if let Some(animation) = &mut image.animation
                && animation.playing
            {
                animation.elapsed_ms = 0;
            }
        }
    }
    frame == before
}

impl Keeper {
    async fn stage(&self, candidate: &Path, binary: &Path) -> io::Result<Generation> {
        #[cfg(unix)]
        let (child, mut endpoint) = {
            let meta = binary.metadata()?;
            if !meta.is_file()
                || meta.mode() & 0o022 != 0
                || ![0, nix::unistd::Uid::effective().as_raw()].contains(&meta.uid())
            {
                return Err(io::Error::other("Replacement must be a trusted executable"));
            }
            let (endpoint, peer) = std::os::unix::net::UnixStream::pair()?;
            endpoint.set_nonblocking(true)?;
            let endpoint = UnixStream::from_std(endpoint)?;
            let child = Command::new(binary)
                .arg("--live-worker")
                .stdin(Stdio::from(OwnedFd::from(peer)))
                .kill_on_drop(true)
                .spawn()?;
            (child, endpoint)
        };
        #[cfg(windows)]
        let (child, mut endpoint) = windows::spawn_worker(binary)?;
        let offer = Offer {
            limits: LiveCapabilities::probe(),
            count: self.panes.len(),
            parent: std::process::id(),
        };
        write_frame(&mut endpoint, &offer)
            .await
            .map_err(io::Error::other)?;
        let peer = receive(&mut endpoint).await?;
        let batch = offer.limits.negotiate(peer, offer.count)?;
        let init = Init {
            cwd: self.cwd.clone(),
            socket: candidate.into(),
            token: self.token.clone(),
        };
        write_frame(&mut endpoint, &init)
            .await
            .map_err(io::Error::other)?;
        // An exit after a pane's summary must reach the new monitor even if
        // later batches are still in flight.
        let events = self.events.subscribe();
        for (index, chunk) in self.panes.chunks(batch).enumerate() {
            let mut summaries = Vec::with_capacity(chunk.len());
            for (pane, pid) in chunk {
                summaries.push((pane.summary().await.map_err(io::Error::other)?, *pid));
            }
            write_frame(&mut endpoint, &(index * batch, summaries))
                .await
                .map_err(io::Error::other)?;
        }
        if receive::<usize>(&mut endpoint).await? != offer.count {
            return Err(io::Error::other("Incomplete live handoff"));
        }
        let id = Uuid::new_v4();
        #[cfg(unix)]
        let identity = owned_socket(candidate)?;
        let relay = tokio::spawn(live::serve(
            endpoint,
            self.panes.iter().map(|(pane, _)| pane.clone()).collect(),
            events,
            self.active.clone(),
            id,
        ));
        let generation = Generation {
            id,
            child,
            relay,
            #[cfg(unix)]
            identity,
            #[cfg(windows)]
            path: candidate.to_owned(),
        };
        for (pane, _) in &self.panes {
            self.probe(candidate, pane, &generation).await?;
        }
        Ok(generation)
    }
    async fn probe(&self, socket: &Path, pane: &PaneHandle, worker: &Generation) -> io::Result<()> {
        let before = pane.snapshot().await.map_err(io::Error::other)?;
        if self.token.is_some() {
            let mut anonymous = worker.connect(socket).await?;
            write_frame(
                &mut anonymous,
                &Request {
                    id: 1,
                    payload: ClientMessage::GetSnapshot {
                        pane_id: before.pane_id,
                    },
                },
            )
            .await
            .map_err(io::Error::other)?;
            if !matches!(
                read_frame::<_, ServerMessage>(&mut anonymous)
                    .await
                    .map_err(io::Error::other)?,
                Some(ServerMessage::Response {
                    id: 1,
                    result: Err(daedalus_proto::ProtoError::Unauthorized(_))
                })
            ) {
                return Err(io::Error::other(
                    "Replacement failed to enforce authentication",
                ));
            }
        }
        let mut client = worker.connect(socket).await?;
        if let Some(token) = &self.token
            && !matches!(
                call(
                    &mut client,
                    1,
                    ClientMessage::Authenticate {
                        token: token.clone()
                    }
                )
                .await?,
                ResponsePayload::Ok
            )
        {
            return Err(io::Error::other("Replacement rejected authentication"));
        }
        let ResponsePayload::Snapshot(frame) = call(
            &mut client,
            2,
            ClientMessage::GetSnapshot {
                pane_id: before.pane_id,
            },
        )
        .await?
        else {
            return Err(io::Error::other("Missing live screen"));
        };
        if !screen_continues(before, frame) {
            return Err(io::Error::other("Live screen continuity check failed"));
        }
        Ok(())
    }
    #[cfg(unix)]
    async fn launch(&self, old: Option<&Generation>) -> io::Result<Generation> {
        let path = staging(&self.socket);
        let result = timeout(Duration::from_secs(10), async {
            let mut next = self.stage(&path, &self.binary).await?;
            // Serialize publication with the last input enqueue of the old worker.
            let mut active = self.active.write().await;
            if next.child.try_wait()?.is_some() || next.relay.is_finished() {
                return Err(io::Error::other("Replacement exited before publication"));
            }
            if owned_socket(&path)? != next.identity {
                return Err(io::Error::other("Candidate socket changed"));
            }
            match old.map(|worker| (worker.identity, owned_socket(&self.socket))) {
                Some((expected, Ok(actual))) if expected == actual => {
                    fs::rename(&path, &self.socket)?;
                }
                Some((_, Err(error))) if error.kind() == io::ErrorKind::NotFound => {
                    // A later reload can republish a restored binary even when
                    // the failed generation left no socket. Never clobber a new entry.
                    fs::hard_link(&path, &self.socket)?;
                }
                None => fs::hard_link(&path, &self.socket)?,
                _ => return Err(io::Error::other("Active socket changed")),
            }
            *active = next.id;
            Ok(next)
        })
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e)));
        if owned_socket(&path).is_ok() {
            let _ = fs::remove_file(path);
        }
        result
    }
    #[cfg(unix)]
    async fn run(&self) -> io::Result<()> {
        let mut reload = signal(SignalKind::user_defined2())?;
        let mut term = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut active = self.launch(None).await?;
        eprintln!(
            "Runner supervisor {} ready, daemon {}",
            std::process::id(),
            active.child.id().unwrap_or_default()
        );
        let mut offline = false;
        let result = loop {
            tokio::select! {
                _=term.recv()=>break Ok(()),
                _=interrupt.recv()=>break Ok(()),
                _ = active.child.wait(), if !offline => {
                    offline = true;
                    eprintln!("Managed daemon exited. Runner retained. Send SIGUSR2 to reconnect.");
                }
                _=reload.recv()=>match self.launch(Some(&active)).await {
                    Ok(next)=>{
                        offline = false;
                        let mut old=std::mem::replace(&mut active,next);
                        old.stop().await;
                        eprintln!("Live daemon ready {}",active.child.id().unwrap_or_default());
                    }
                    Err(error) if offline => eprintln!("Runner retained offline: {error}"),
                    Err(error)=>eprintln!("Keeping active daemon: {error}"),
                }
            }
        };
        active.stop().await;
        if owned_socket(&self.socket).ok() == Some(active.identity) {
            let _ = fs::remove_file(&self.socket);
        }
        result
    }
}

async fn call(
    stream: &mut IpcStream,
    id: u64,
    payload: ClientMessage,
) -> io::Result<ResponsePayload> {
    write_frame(stream, &Request { id, payload })
        .await
        .map_err(io::Error::other)?;
    match read_frame::<_, ServerMessage>(stream)
        .await
        .map_err(io::Error::other)?
    {
        Some(ServerMessage::Response {
            id: reply,
            result: Ok(value),
        }) if reply == id => Ok(value),
        _ => Err(io::Error::other("Live daemon probe failed")),
    }
}

#[cfg(unix)]
fn check_directory(socket: &Path) -> io::Result<&Path> {
    let dir = socket
        .parent()
        .filter(|_| socket.is_absolute())
        .ok_or_else(|| io::Error::other("Use an absolute socket path"))?;
    if !dir.exists() {
        fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != nix::unistd::Uid::effective().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other(
            "Use a private directory owned by the current user (0700)",
        ));
    }
    Ok(dir)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub role: PaneRole,
    pub argv: Vec<String>,
}

pub async fn start(socket: PathBuf, token: Option<String>, jobs: Vec<Job>) -> io::Result<()> {
    let limits = LiveCapabilities::probe();
    limits.negotiate(limits, jobs.len())?;
    #[cfg(unix)]
    let _lock = {
        use std::os::unix::{fs::OpenOptionsExt, net::SocketAddr};
        SocketAddr::from_pathname(&socket)?;
        SocketAddr::from_pathname(staging(&socket))?;

        check_directory(&socket)?;
        let session_lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(socket.with_added_extension("lock"))?;
        session_lock.try_lock().map_err(io::Error::other)?;
        if socket.try_exists()?
            || socket.is_symlink()
            || jobs.iter().any(|j| {
                j.argv.first().is_none_or(|s| s.is_empty())
                    || j.argv.iter().any(|arg| arg.contains('\0'))
            })
        {
            return Err(io::Error::other(
                "Live Runner needs a command and an unused socket path",
            ));
        }
        session_lock
    };
    #[cfg(windows)]
    let listener = windows::bind(&socket, token.as_deref(), &jobs).await?;
    let binary = std::env::current_exe()?;
    let cwd = std::env::current_dir()?;
    let id = WorkspaceId::new();
    let (events, _) = broadcast::channel(1024);
    let supervisor = Supervisor::detect();
    let mut panes = Vec::new();
    let spawn = |Job { role, argv }: Job| -> io::Result<_> {
        let launch = ShellLaunchSpec {
            direct: true,
            program: argv[0].clone(),
            args: argv[1..].to_vec(),
            extra_env: Default::default(),
        };

        let pane_id = PaneId::new();
        let spawned = supervisor
            .spawn_pty(
                id,
                pane_id,
                role,
                &cwd,
                120,
                32,
                &launch,
                &Default::default(),
            )
            .map_err(io::Error::other)?;
        let pid = spawned
            .handle
            .root_pid()
            .ok_or_else(|| io::Error::other("Missing Runner PID"))?;

        let pane = PaneHandle::spawn(id, pane_id, role, 120, 32, spawned, events.clone());
        Ok((pane, pid))
    };
    for job in jobs {
        match spawn(job) {
            Ok(pane) => panes.push(pane),
            Err(error) => {
                for (pane, _) in panes {
                    pane.close().await;
                }
                return Err(error);
            }
        }
    }
    let keeper = Keeper {
        active: Default::default(),
        socket,
        binary,
        cwd,
        token,
        panes,
        events,
    };
    #[cfg(unix)]
    let result = keeper.run().await;
    #[cfg(windows)]
    let result = windows::run(&keeper, listener).await;
    for (pane, _) in keeper.panes {
        pane.close().await;
    }
    result
}

pub async fn worker() -> io::Result<()> {
    #[cfg(unix)]
    let mut stream = {
        let inherited = std::io::stdin().as_fd().try_clone_to_owned()?;
        let socket = std::os::unix::net::UnixStream::from(inherited);
        socket.set_nonblocking(true)?;
        UnixStream::from_std(socket)?
    };
    #[cfg(windows)]
    let mut stream = tokio::io::join(tokio::io::stdin(), tokio::io::stdout());
    let offer: Offer = receive(&mut stream).await?;
    let parent = offer.parent;
    #[cfg(unix)]
    if nix::unistd::getppid().as_raw() as u32 != parent {
        return Err(io::Error::other("Invalid live handoff"));
    }
    let limits = LiveCapabilities::probe();
    write_frame(&mut stream, &limits)
        .await
        .map_err(io::Error::other)?;
    let batch = limits.negotiate(offer.limits, offer.count)?;
    let init: Init = receive(&mut stream).await?;
    let panes = receive_batches(&mut stream, offer.count, batch).await?;
    #[cfg(windows)]
    let runtime = windows::runtime(&init, parent)?;
    #[cfg(unix)]
    let runtime = check_directory(&init.socket)?.to_owned();
    let server = DaemonServer::bind_with_auth(
        init.socket,
        runtime,
        None,
        None,
        Supervisor::detect(),
        init.token,
    )
    .await?;
    write_frame(&mut stream, &panes.len())
        .await
        .map_err(io::Error::other)?;
    let (tx, mut rx) = broadcast::channel(1024);
    for pane in live::attach(stream, panes, tx) {
        server.attach_runner(init.cwd.clone(), pane).await?;
    }
    #[cfg(windows)]
    return server.serve_runner(&mut rx).await;
    #[cfg(unix)]
    tokio::select! {
        result=server.serve_runner(&mut rx)=>result,
        _=async {while nix::unistd::getppid().as_raw() as u32==parent {sleep(Duration::from_secs(1)).await;}}=>Ok(()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn handoff_full_screen_ignores_only_playing_animation_time() {
        fn animation(
            screen: &mut GridSnapshot,
        ) -> &mut daedalus_proto::terminal_grid::ImageAnimation {
            screen.rows_data[0].images[0].animation.as_mut().unwrap()
        }
        let mut before: GridSnapshot = serde_json::from_value(serde_json::json!({
            "pane_id": PaneId::new(), "seq": 7, "cols": 1, "rows": 1,
            "cursor": {"col": 0, "row": 0, "visible": true},
            "rows_data": [{"row_index": 0, "abs_row": 0, "cells": [], "images": [{
                "id": 1, "col": 0, "cols": 1, "rows": 1, "row_offset": 0, "png": "a",
                "animation": {
                    "frames": [{"png": "a", "duration_ms": 50}, {"png": "b", "duration_ms": 50}],
                    "playing": true, "loops": 0, "current": 0, "revision": 3, "elapsed_ms": 40
                }
            }]}]
        }))
        .unwrap();
        let mut after = before.clone();
        animation(&mut after).elapsed_ms = 60;
        assert!(screen_continues(before.clone(), after.clone()));

        let mut changed = after.clone();
        animation(&mut changed).revision += 1;
        assert!(!screen_continues(before.clone(), changed));
        let mut changed = after.clone();
        changed.rows_data[0].images.clear();
        assert!(!screen_continues(before.clone(), changed));

        animation(&mut before).playing = false;
        animation(&mut after).playing = false;
        assert!(!screen_continues(before, after));
    }

    #[tokio::test]
    async fn handoff_full_screen_legacy_handshake_requests_restart() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        write_frame(&mut client, &serde_json::json!({"protocol":2,"panes":[]}))
            .await
            .unwrap();
        let error = receive::<Offer>(&mut server).await.err().unwrap();
        assert!(error.to_string().contains("Explicit restart"));
        write_frame(&mut client, &2u32).await.unwrap();
        let error = receive::<LiveCapabilities>(&mut server).await.unwrap_err();
        assert!(error.to_string().contains("Explicit restart"));
    }

    #[tokio::test]
    async fn handoff_full_screen_negotiates_and_discards_interrupted_batches() {
        let local = LiveCapabilities::probe();
        for count in [1, 16, 17, 64] {
            assert_eq!(local.negotiate(local, count).unwrap(), 16);
        }
        let peer = LiveCapabilities {
            batch_size: 1,
            max_sessions: 2,
            ..local
        };
        assert_eq!(local.negotiate(peer, 2).unwrap(), 1);
        assert!(local.negotiate(peer, 3).is_err());
        assert!(
            local
                .negotiate(
                    LiveCapabilities {
                        protocol: 2,
                        ..local
                    },
                    1
                )
                .is_err()
        );
        assert!(
            local
                .negotiate(
                    LiveCapabilities {
                        batch_size: 0,
                        ..local
                    },
                    1
                )
                .is_err()
        );
        let pane: PaneSummary = serde_json::from_value(serde_json::json!({
            "id": PaneId::new(), "workspace_id": WorkspaceId::new(),
            "role": PaneRole::Runner, "status": daedalus_proto::PaneStatus::Idle,
            "cols": 80, "rows": 24, "has_failure_trace": false
        }))
        .unwrap();
        for second in [None, Some(0usize), Some(1usize)] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            let chunk = vec![(pane.clone(), 42u32)];
            write_frame(&mut client, &(0usize, &chunk)).await.unwrap();
            if let Some(offset) = second {
                // Both a replayed offset and a duplicate pane in a later batch fail.
                write_frame(&mut client, &(offset, &chunk)).await.unwrap();
            }
            drop(client);
            assert!(receive_batches(&mut server, 2, 1).await.is_err());
        }
    }
}
