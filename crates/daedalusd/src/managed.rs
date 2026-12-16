//! Live terminals whose PTYs and screens belong to a small, stable supervisor.
//! Daemon generations never inherit the PTY itself or replay a launch command.
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, PaneSummary, Request, ResponsePayload, ServerEvent,
    ServerMessage, WorkspaceId, read_frame, transport::IpcStream, write_frame,
};
use daedalusd::{
    pane_actor::{PaneHandle, live},
    server::DaemonServer,
    shell_integration::ShellLaunchSpec,
    supervisor::Supervisor,
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::{
        fd::{AsFd, OwnedFd},
        unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    net::UnixStream,
    process::{Child, Command},
    signal::unix::{SignalKind, signal},
    sync::broadcast,
    time::{sleep, timeout},
};
use uuid::Uuid;

const PROTOCOL: u32 = 2;
#[derive(Serialize, Deserialize)]
struct Init {
    protocol: u32,
    panes: Vec<(PaneSummary, u32)>,
    cwd: PathBuf,
    socket: PathBuf,
    token: Option<String>,
    parent: u32,
}

// An unguessable short name leaves room for Unix socket path limits.
fn staging(socket: &Path) -> PathBuf {
    socket.with_file_name(format!(
        ".dd-{}",
        &Uuid::new_v4().simple().to_string()[..16]
    ))
}

fn owned_socket(path: &Path) -> io::Result<(u64, u64)> {
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_socket() || meta.uid() != nix::unistd::Uid::effective().as_raw() {
        return Err(io::Error::other("Expected a private Daedalus Unix socket"));
    }
    Ok((meta.dev(), meta.ino()))
}

struct Generation {
    child: Child,
    relay: tokio::task::JoinHandle<io::Result<()>>,
    identity: (u64, u64),
}
impl Drop for Generation {
    fn drop(&mut self) {
        self.relay.abort();
    }
}
impl Generation {
    async fn stop(&mut self) {
        self.relay.abort();
        let _ = self.child.kill().await;
    }
}

struct Keeper {
    socket: PathBuf,
    binary: PathBuf,
    cwd: PathBuf,
    token: Option<String>,
    panes: Vec<(PaneHandle, u32)>,
    events: broadcast::Sender<ServerEvent>,
}

impl Keeper {
    async fn stage(&self, candidate: &Path) -> io::Result<Generation> {
        let meta = self.binary.metadata()?;
        if !meta.is_file()
            || meta.mode() & 0o022 != 0
            || ![0, nix::unistd::Uid::effective().as_raw()].contains(&meta.uid())
        {
            return Err(io::Error::other("Replacement must be a trusted executable"));
        }
        let mut panes = Vec::new();
        for (pane, pid) in &self.panes {
            panes.push((pane.summary().await.map_err(io::Error::other)?, *pid));
        }
        let init = Init {
            protocol: PROTOCOL,
            panes,
            cwd: self.cwd.clone(),
            socket: candidate.into(),
            token: self.token.clone(),
            parent: std::process::id(),
        };
        let (endpoint, peer) = std::os::unix::net::UnixStream::pair()?;
        endpoint.set_nonblocking(true)?;
        let mut endpoint = UnixStream::from_std(endpoint)?;
        let child = Command::new(&self.binary)
            .arg("--live-worker")
            .stdin(Stdio::from(OwnedFd::from(peer)))
            .kill_on_drop(true)
            .spawn()?;
        write_frame(&mut endpoint, &init)
            .await
            .map_err(io::Error::other)?;
        let ready = read_frame::<_, u32>(&mut endpoint)
            .await
            .map_err(io::Error::other)?;
        if ready != Some(PROTOCOL) {
            return Err(io::Error::other("Incompatible live handoff protocol"));
        }
        let identity = owned_socket(candidate)?;
        let relay = tokio::spawn(live::serve(
            endpoint,
            self.panes.iter().map(|(pane, _)| pane.clone()).collect(),
            self.events.subscribe(),
        ));
        let mut generation = Generation {
            child,
            relay,
            identity,
        };
        for (pane, _) in &self.panes {
            self.probe(candidate, pane).await?;
        }
        if generation.child.try_wait()?.is_some() || generation.relay.is_finished() {
            return Err(io::Error::other("Replacement exited during startup"));
        }
        Ok(generation)
    }
    async fn probe(&self, socket: &Path, pane: &PaneHandle) -> io::Result<()> {
        let before = pane.snapshot().await.map_err(io::Error::other)?;
        if self.token.is_some() {
            let mut anonymous = IpcStream::connect(socket).await?;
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
        let mut client = IpcStream::connect(socket).await?;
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
        if frame.pane_id != before.pane_id
            || frame.seq < before.seq
            || (frame.seq == before.seq && frame != before)
        {
            return Err(io::Error::other("Live screen continuity check failed"));
        }
        Ok(())
    }
    async fn launch(&self, old: Option<&Generation>) -> io::Result<Generation> {
        let path = staging(&self.socket);
        let result = timeout(Duration::from_secs(10), self.stage(&path))
            .await
            .map_err(io::Error::other)
            .and_then(|r| r)
            .and_then(|next| {
                if owned_socket(&path)? != next.identity {
                    return Err(io::Error::other("Candidate socket changed"));
                }
                if let Some(old) = old {
                    if owned_socket(&self.socket)? != old.identity {
                        return Err(io::Error::other("Active socket changed"));
                    }
                    fs::rename(&path, &self.socket)?;
                } else {
                    // No replacement of any existing entry on initial start.
                    fs::hard_link(&path, &self.socket)?;
                }
                Ok(next)
            });
        if owned_socket(&path).is_ok() {
            let _ = fs::remove_file(path);
        }
        result
    }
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
        || !(1..=16).contains(&jobs.len())
        || jobs.iter().any(|j| {
            j.argv.first().is_none_or(|s| s.is_empty())
                || j.argv.iter().any(|arg| arg.contains('\0'))
        })
    {
        return Err(io::Error::other(
            "Live Runner needs a command and an unused socket path",
        ));
    }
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
        socket,
        binary,
        cwd,
        token,
        panes,
        events,
    };
    let result = keeper.run().await;
    for (pane, _) in keeper.panes {
        pane.close().await;
    }
    result
}

pub async fn worker() -> io::Result<()> {
    let inherited = std::io::stdin().as_fd().try_clone_to_owned()?;
    let socket = std::os::unix::net::UnixStream::from(inherited);
    socket.set_nonblocking(true)?;
    let mut stream = UnixStream::from_std(socket)?;
    let init = read_frame::<_, Init>(&mut stream)
        .await
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("Missing handoff"))?;
    let parent = init.parent;
    if init.protocol != PROTOCOL || nix::unistd::getppid().as_raw() as u32 != parent {
        return Err(io::Error::other("Invalid live handoff"));
    }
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
    write_frame(&mut stream, &PROTOCOL)
        .await
        .map_err(io::Error::other)?;
    let (tx, mut rx) = broadcast::channel(1024);
    for pane in live::attach(stream, init.panes, tx) {
        server.attach_runner(init.cwd.clone(), pane).await?;
    }
    tokio::select! {
        result=server.serve_runner(&mut rx)=>result,
        _=async {while nix::unistd::getppid().as_raw() as u32==parent {sleep(Duration::from_secs(1)).await;}}=>Ok(()),
    }
}
