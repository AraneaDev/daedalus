//! Only a same-user managed worker on the selected Unix socket can identify
//! the supervisor. Never accept a PID from the network or a user-entered PID.
use daedalus_proto::{
    hosts::{MachineEndpoint, monitor_host},
    transport::IpcStream,
};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf};

fn unsupported() -> io::Error {
    io::Error::other("Requires an active local Linux live session")
}

fn daemon(pid: i32) -> io::Result<PathBuf> {
    let path = fs::read_link(format!("/proc/{pid}/exe"))?;
    let path = path.to_str().ok_or_else(unsupported)?;
    let path = PathBuf::from(path.strip_suffix(" (deleted)").unwrap_or(path));
    if path.file_name().is_none_or(|name| name != "daedalusd") {
        return Err(unsupported());
    }
    Ok(path)
}

fn managed(args: &[u8]) -> bool {
    args.split(|&v| v == 0)
        .skip(1)
        .any(|arg| matches!(arg, b"--live-runner" | b"--live-panes"))
}

fn field<'a>(status: &'a str, key: &str) -> io::Result<&'a str> {
    status
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .map(str::trim)
        .ok_or_else(unsupported)
}

fn inspect(host: &MachineEndpoint) -> io::Result<Session> {
    if !host.endpoint.is_absolute() {
        return Err(unsupported());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let server = runtime
        .block_on(monitor_host(host))
        .map_err(io::Error::other)?;
    let IpcStream::Unix(stream) = &server.stream else {
        return Err(unsupported());
    };
    let peer = stream.peer_cred()?;
    let uid = nix::unistd::Uid::effective().as_raw();
    if peer.uid() != uid {
        return Err(unsupported());
    }
    let worker = peer.pid().filter(|pid| *pid > 1).ok_or_else(unsupported)?;
    let worker_status = || fs::read_to_string(format!("/proc/{worker}/status"));
    let parent = field(&worker_status()?, "PPid:")?
        .parse::<i32>()
        .map_err(|_| unsupported())?;
    if parent <= 1 {
        return Err(unsupported());
    }
    // Pin before validation. A PID reused after validation must never receive SIGUSR2.
    let fd = pidfd_open(
        Pid::from_raw(parent).ok_or_else(unsupported)?,
        PidfdFlags::empty(),
    )?;
    let supervisor = fs::File::open(format!("/proc/{parent}/exe"))?;
    let status = fs::read_to_string(format!("/proc/{parent}/status"))?;
    let signals = u64::from_str_radix(field(&status, "SigCgt:")?, 16).map_err(|_| unsupported())?;
    if signals & (1 << (nix::libc::SIGUSR2 - 1)) == 0
        || fs::metadata(format!("/proc/{parent}"))?.uid() != uid
        || daemon(parent)? != daemon(worker)?
        || !fs::read(format!("/proc/{worker}/cmdline"))?.ends_with(b"\0--live-worker\0")
        || !managed(&fs::read(format!("/proc/{parent}/cmdline"))?)
        || field(&worker_status()?, "PPid:")? != parent.to_string()
    {
        return Err(unsupported());
    }
    let version = server.version;
    let mut stream = server.stream;
    let panes = runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            use daedalus_proto::{
                ClientMessage, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
            };
            write_frame(
                &mut stream,
                &Request {
                    id: 901,
                    payload: ClientMessage::ListWorkspaces,
                },
            )
            .await
            .map_err(io::Error::other)?;
            match read_frame::<_, ServerMessage>(&mut stream)
                .await
                .map_err(io::Error::other)?
            {
                Some(ServerMessage::Response {
                    id: 901,
                    result: Ok(ResponsePayload::Workspaces(workspaces)),
                }) => {
                    let mut ids: Vec<_> = workspaces
                        .into_iter()
                        .flat_map(|w| w.panes.into_iter().map(|p| p.id.0))
                        .collect();
                    ids.sort_unstable();
                    Ok(ids)
                }
                _ => Err(unsupported()),
            }
        })
        .await
        .map_err(io::Error::other)?
    })?;
    Ok(Session {
        fd,
        parent,
        worker,
        version,
        panes,
        exe: daemon(parent)?,
        supervisor,
    })
}

struct Session {
    supervisor: fs::File,
    fd: std::os::fd::OwnedFd,
    parent: i32,
    worker: i32,
    version: String,
    panes: Vec<uuid::Uuid>,
    exe: PathBuf,
}

pub(super) fn handoff(host: &MachineEndpoint) -> io::Result<String> {
    pidfd_send_signal(inspect(host)?.fd, Signal::USR2)?;
    Ok("Handoff requested · Check the supervisor log for Live daemon ready".into())
}

#[derive(serde::Deserialize)]
struct Capabilities {
    version: String,
    protocol: u32,
    max_sessions: usize,
    batch_size: usize,
}

fn capabilities(path: &std::path::Path) -> io::Result<Capabilities> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut child = Command::new(path)
        .arg("--live-capabilities")
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(unsupported());
            }
            let mut data = Vec::new();
            child
                .stdout
                .take()
                .ok_or_else(unsupported)?
                .take(4097)
                .read_to_end(&mut data)?;
            if data.len() > 4096 {
                return Err(unsupported());
            }
            return Ok(serde_json::from_slice(&data)?);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(unsupported());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn compatible(old: &Capabilities, new: &Capabilities, count: usize) -> bool {
    old.protocol == 3
        && new.protocol == old.protocol
        && old.batch_size.min(new.batch_size) > 0
        && (1..=old.max_sessions.min(new.max_sessions)).contains(&count)
}

pub(crate) struct Review {
    pub(super) generation: uuid::Uuid,
    session: Session,
    staged: super::daemon_stage::Staged,
    channel: super::Channel,
    old: Capabilities,
}

pub(super) fn stage(host: &MachineEndpoint) -> io::Result<super::Outcome> {
    stage_with(host, &super::data_dir()?, super::daemon_stage::prepare)
}

fn stage_with(
    host: &MachineEndpoint,
    dir: &std::path::Path,
    prepare: impl FnOnce(
        &std::path::Path,
        &std::path::Path,
        &str,
        super::Policy,
    ) -> io::Result<Option<super::daemon_stage::Staged>>,
) -> io::Result<super::Outcome> {
    use super::{Channel, Mode, Outcome, Policy, Request};
    let session = inspect(host)?;
    let policy = Policy {
        mode: Mode::load(dir)?,
        channel: Channel::load(dir)?,
        request: Request::Download,
    };
    use std::os::fd::AsRawFd;
    super::daemon_stage::eligible(dir, &session.exe, policy)?;
    session.check_disk()?;
    let old = capabilities(std::path::Path::new(&format!(
        "/proc/self/fd/{}",
        session.supervisor.as_raw_fd()
    )))?;
    if !compatible(&old, &old, session.panes.len()) {
        return Err(io::Error::other(
            "Live transfer unavailable. Save your work and restart the daemon explicitly.",
        ));
    }
    let Some(staged) = prepare(dir, &session.exe, &session.version, policy)? else {
        return Ok(Outcome::Message(
            "No newer compatible daemon release".into(),
        ));
    };
    Ok(Outcome::ReviewDaemon(Box::new(Review {
        generation: host.id,
        session,
        staged,
        channel: policy.channel,
        old,
    })))
}

impl Session {
    fn check_disk(&self) -> io::Result<()> {
        let running = fs::metadata(format!("/proc/{}/exe", self.worker))?;
        let installed = fs::metadata(&self.exe)?;
        if (running.dev(), running.ino()) != (installed.dev(), installed.ino()) {
            return Err(io::Error::other(
                "Installed daemon differs from this worker. Review the installed version and use the update from disk command.",
            ));
        }
        Ok(())
    }

    fn wait_for_worker(
        &self,
        host: &MachineEndpoint,
        version: &str,
        allow_original: bool,
    ) -> io::Result<()> {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(250));
            if let Ok(after) = inspect(host)
                && (allow_original || after.worker != self.worker)
                && after.parent == self.parent
                && after.exe == self.exe
                && after.panes == self.panes
                && after.check_disk().is_ok()
                && after.version.trim_start_matches('v') == version.trim_start_matches('v')
            {
                return Ok(());
            }
        }
        Err(io::Error::other(
            "Cannot verify worker and transferred terminals. Check the supervisor before retrying.",
        ))
    }
}

impl Review {
    pub(super) fn message(&self) -> String {
        format!(
            "Replace local daemon {:?} ({:?}, {} → {})?\n\n{} live terminals will transfer and the desktop will reconnect. Check pending input before retrying commands.",
            self.staged.exe,
            self.channel,
            self.session.version,
            self.staged.version,
            self.session.panes.len()
        )
    }

    pub(super) fn apply(self, host: &MachineEndpoint) -> io::Result<String> {
        let now = inspect(host)?;
        let prior = self.session;
        if self.generation != host.id
            || prior.parent != now.parent
            || prior.worker != now.worker
            || prior.version != now.version
            || prior.panes != now.panes
            || prior.exe != now.exe
        {
            return Err(io::Error::other(
                "Daemon or terminals changed. Review the update again.",
            ));
        }
        self.staged.apply_checked(
            |path, version| {
                let new = capabilities(path)?;
                if new.version != version.to_string()
                    || !compatible(&self.old, &new, prior.panes.len())
                {
                    return Err(io::Error::other(
                        "Incompatible daemon release. Save your work and restart explicitly.",
                    ));
                }
                now.check_disk()
            },
            |_, version| {
                pidfd_send_signal(&prior.fd, Signal::USR2)?;
                prior.wait_for_worker(host, &version.to_string(), false)
            },
            || {
                if !inspect(host)
                    .is_ok_and(|s| s.worker == prior.worker && s.parent == prior.parent)
                {
                    pidfd_send_signal(&prior.fd, Signal::USR2)?;
                }
                prior.wait_for_worker(host, &prior.version, true)
            },
        )?;
        Ok("Updated local daemon and verified transferred terminals".into())
    }
}

#[test]
fn verified_daemon_stage_checks_both_peers_and_capacity() {
    let caps = |protocol, max_sessions, batch_size| Capabilities {
        version: "1.2.3".into(),
        protocol,
        max_sessions,
        batch_size,
    };
    let old = caps(3, 64, 16);
    assert!(compatible(&old, &caps(3, 32, 8), 17));
    assert!(!compatible(&old, &caps(2, 64, 16), 1));
    assert!(!compatible(&old, &caps(3, 16, 16), 17));
    assert!(!compatible(&old, &caps(3, 64, 0), 1));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_daemons_and_substrings_are_never_supervisors() {
        assert!(!managed(b"daedalusd\0--socket\0/tmp/--live-runner\0"));
        assert!(!managed(b"daedalusd\0--live-worker\0"));
        assert!(managed(b"daedalusd\0--live-panes\0"));
        assert!(managed(b"daedalusd\0--live-runner\0sh\0"));
    }
}

#[cfg(test)]
mod session_tests;
