//! The supervisor retains the public pipe. Workers receive a private pipe
//! name and credentials over inherited stdio, never over the public listener.
use super::*;
use daedalus_proto::transport::IpcListener;
use std::os::windows::io::AsRawHandle;
use tokio::task::JoinSet;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

fn local(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && path.file_name().is_some()
}

pub(super) async fn bind(
    path: &Path,
    token: Option<&str>,
    jobs: &[Job],
) -> io::Result<IpcListener> {
    if !local(path)
        || token.is_none_or(|s| s.trim().is_empty())
        || jobs.iter().any(|j| {
            j.argv.first().is_none_or(|s| s.is_empty()) || j.argv.iter().any(|s| s.contains('\0'))
        })
    {
        return Err(io::Error::other(
            "Live Runner needs a local absolute socket path, shared token and valid commands",
        ));
    }
    IpcListener::bind(path).await
}

pub(super) fn check_server(stream: &IpcStream, expected: Option<u32>) -> io::Result<()> {
    let IpcStream::NamedPipeClient(pipe) = stream else {
        return Err(io::Error::other("Expected a worker pipe"));
    };
    let mut pid = 0;
    // SAFETY: the connected pipe outlives this call. pid is a writable DWORD.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0
        || pid == 0
        || Some(pid) != expected
    {
        return Err(io::Error::other("Worker pipe changed owner"));
    }
    Ok(())
}

pub(super) fn spawn_worker(binary: &Path) -> io::Result<(Child, impl live::Bridge)> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    if !local(binary)
        || !binary
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("daedalusd.exe"))
    {
        return Err(io::Error::other(
            "Select the full path of a trusted local daedalusd.exe",
        ));
    }
    let metadata = binary.symlink_metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("Expected a regular executable"));
    }
    let mut child = Command::new(binary)
        .arg("--live-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let reader = child.stdout.take().expect("piped output");
    let writer = child.stdin.take().expect("piped input");
    Ok((child, tokio::io::join(reader, writer)))
}

pub(super) fn runtime(init: &Init, parent: u32) -> io::Result<PathBuf> {
    if parent == 0
        || !local(&init.socket)
        || init.token.as_ref().is_none_or(|s| s.trim().is_empty())
    {
        return Err(io::Error::other("Invalid live worker endpoint"));
    }
    Ok(init.socket.parent().unwrap().to_owned())
}

impl Keeper {
    async fn publish(&self, binary: &Path) -> io::Result<Generation> {
        let path = staging(&self.socket);
        let mut next = timeout(Duration::from_secs(30), self.stage(&path, binary)).await??;
        let mut active = self.active.write().await;
        if next.child.try_wait()?.is_some() || next.relay.is_finished() {
            return Err(io::Error::other("Replacement exited before publication"));
        }
        *active = next.id;
        Ok(next)
    }
}

pub(super) async fn run(keeper: &Keeper, mut listener: IpcListener) -> io::Result<()> {
    let mut worker = keeper.publish(&keeper.binary).await?;
    let mut clients = JoinSet::new();
    let (send, mut input) = tokio::sync::mpsc::channel(1);
    // Only the owner at the supervisor's console may select a replacement.
    // Avoid a blocking Tokio stdin task during Ctrl+C shutdown.
    std::thread::Builder::new()
        .name("live-control".into())
        .spawn(move || {
            for line in io::stdin().lines() {
                let Ok(command) = line else { break };
                if send.blocking_send(command).is_err() {
                    break;
                }
            }
        })?;
    eprintln!(
        "Runner supervisor {} ready, daemon {}",
        std::process::id(),
        worker.child.id().unwrap_or_default()
    );
    let mut offline = false;
    let result = loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = worker.child.wait(), if !offline => {
                clients.abort_all();
                offline = true;
                eprintln!("Runner retained offline. Enter reload and the trusted daemon path.");
            }
            command = input.recv() => {
                let Some(command) = command else { break Ok(()) };
                if command == "stop" { break Ok(()) }
                let Some(binary) = command.strip_prefix("reload ") else {
                    eprintln!("Enter reload followed by a full daemon path, or stop.");
                    continue;
                };
                match keeper.publish(Path::new(binary)).await {
                    Ok(next) => {
                        clients.abort_all();
                        worker.stop().await;
                        worker = next;
                        offline = false;
                        eprintln!("Live daemon ready {}",worker.child.id().unwrap_or_default());
                    }
                    Err(error) if offline => eprintln!("Runner retained offline: {error}"),
                    Err(error) => eprintln!("Keeping active daemon: {error}"),
                }
            }
            _ = clients.join_next(), if !clients.is_empty() => {}
            incoming = listener.accept(), if !offline && clients.len() < 64 => {
                let mut client = match incoming { Ok(c) => c, Err(error) => break Err(error) };
                let Ok(mut endpoint) = worker.connect(&worker.path).await else {continue};
                clients.spawn(async move {tokio::io::copy_bidirectional(&mut client,&mut endpoint).await});
            }
        }
    };
    clients.abort_all();
    worker.stop().await;
    result
}
