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

pub(super) fn handoff(host: &MachineEndpoint) -> io::Result<String> {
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
    pidfd_send_signal(fd, Signal::USR2)?;
    Ok("Handoff requested · Check the supervisor log for Live daemon ready".into())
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
