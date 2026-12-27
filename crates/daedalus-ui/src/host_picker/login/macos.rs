//! Terminal opens executable .command files. Launch Services returns before
//! authentication, so wait for the SSH command's result in the private directory.
use super::{
    CANCELLED, Command, Duration, Instant, MANUAL, Path, SavedHost, Worker, configure, isolated,
};
use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};

// Terminal may still be resolving login.command after cancellation. Keep
// its parent owned by this user even after the session directory is gone.
// A sticky system directory prevents other users renaming that parent.
pub(super) fn private_parent(root: &Path, root_owner: u32) -> Result<std::path::PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    let metadata = root.symlink_metadata().map_err(|_| MANUAL)?;
    if !metadata.is_dir() || metadata.uid() != root_owner || metadata.mode() & 0o1000 == 0 {
        return Err(MANUAL.into());
    }
    let uid = nix::unistd::geteuid().as_raw();
    let path = root.join(format!(".daedalus-ssh-{uid}"));
    ensure_private(&path, uid)?;
    Ok(path)
}

fn ensure_private(path: &Path, uid: u32) -> Result<(), String> {
    use std::{
        fs::DirBuilder,
        io::ErrorKind,
        os::unix::fs::{DirBuilderExt, MetadataExt},
    };
    if let Err(error) = DirBuilder::new().mode(0o700).create(path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(MANUAL.into());
    }
    let metadata = path.symlink_metadata().map_err(|_| MANUAL)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
        return Err(MANUAL.into());
    }
    Ok(())
}

pub(super) fn terminal(host: &SavedHost, socket: &Path) -> Result<Command, String> {
    let mut args = Command::new("/usr/bin/open");
    configure(&mut args, host, socket)?;
    let argv = args
        .get_args()
        .map(|arg| arg.to_str().ok_or(MANUAL))
        .collect::<Result<Vec<_>, _>>()?;
    let ssh = shell_words::join(argv);
    let path = socket.with_file_name("login.command");
    let script = format!(
        r#"#!/bin/bash
set -u
cd -P -- "$(/usr/bin/dirname "$0")" || exit 1
/usr/bin/env -i HOME="$HOME" USER="$USER" LOGNAME="$USER" TERM="$TERM" \
    PATH=/usr/bin:/bin SSH_ASKPASS_REQUIRE=never SSH_AUTH_SOCK="${{SSH_AUTH_SOCK:-}}" \
    {ssh} </dev/tty &
child=$!
cancel() {{
    if [[ $(jobs -pr) == "$child" ]]; then
        kill "$child" 2>/dev/null
    fi
    wait "$child" 2>/dev/null
}}
trap cancel EXIT
trap 'exit 1' HUP INT TERM
while [[ $(jobs -pr) == "$child" ]]; do
    [ -f login.command ] || exit 1
    /bin/sleep 0.2
done
trap - EXIT
if wait "$child"; then
    : > ready
else
    : > failed
fi
"#
    );
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&path)
        .and_then(|mut file| file.write_all(script.as_bytes()))
        .map_err(|_| MANUAL)?;
    let mut open = Command::new("/usr/bin/open");
    isolated(&mut open);
    open.args(["-a", "/System/Applications/Utilities/Terminal.app"])
        .arg(path);
    Ok(open)
}

pub(super) fn wait_for_login(worker: &Worker, started: Instant) -> Result<(), String> {
    while started.elapsed() < Duration::from_secs(180) && worker.nonce.strong_count() > 0 {
        if worker.socket.with_file_name("ready").exists() && worker.socket.exists() {
            return Ok(());
        }
        if worker.socket.with_file_name("failed").exists() {
            return Err(
                "SSH sign-in failed. Check the host key and credentials in Terminal.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(CANCELLED.into())
}

#[cfg(test)]
mod tests {
    use super::super::{Session, Uuid};
    use super::*;

    #[test]
    fn ssh_login_reprobe_private_parent_survives_cancellation_and_rejects_replacement() {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let uid = nix::unistd::geteuid().as_raw();
        assert!(private_parent(root.path(), uid).is_err());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o1700)).unwrap();
        let parent = private_parent(root.path(), uid).unwrap();
        let session = tempfile::tempdir_in(&parent).unwrap();
        let launch = session.path().join("login.command");
        // Darwin sun_path is 104 bytes. The UUID probe name is longer
        // than both the control path and its temporary mux suffix.
        assert!(
            session
                .path()
                .join(Uuid::new_v4().to_string())
                .as_os_str()
                .len()
                < 104
        );
        fs::write(&launch, "").unwrap();
        drop(session);
        assert!(!launch.exists());
        assert!(parent.is_dir());
        assert_eq!(private_parent(root.path(), uid).unwrap(), parent);

        let candidate = root.path().join("parent");
        ensure_private(&candidate, uid).unwrap();
        assert!(ensure_private(&candidate, uid.wrapping_add(1)).is_err());
        let link = root.path().join("link");
        symlink(&candidate, &link).unwrap();
        assert!(ensure_private(&link, uid).is_err());
        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_private(&candidate, uid).is_err());
    }

    #[test]
    fn ssh_login_reprobe_platform_terminal_requires_a_live_master() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let host = SavedHost {
            id: Uuid::new_v4(),
            name: "test".into(),
            enabled: true,
            endpoint: "ssh://dev@build:2222/socket".into(),
            token_env: None,
        };
        let session = Session::new(&host).unwrap();
        let worker = session.worker();
        let cmd = terminal(&host, &worker.socket).unwrap();
        let path = worker.socket.with_file_name("login.command");
        assert_eq!(cmd.get_args().last(), Some(path.as_os_str()));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let script = fs::read_to_string(&path).unwrap();
        assert!(script.contains("-p 2222 -- dev@build true"));
        assert!(script.contains("StrictHostKeyChecking=ask"));
        assert!(!script.contains("sudo"));
        assert!(
            Command::new("/bin/bash")
                .arg("-n")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        fs::write(worker.socket.with_file_name("failed"), "").unwrap();
        assert!(
            wait_for_login(&worker, Instant::now())
                .unwrap_err()
                .contains("host key")
        );
        // Substitute a sleeping child for the terminal-owned login and
        // verify that deleting the private directory cancels and reaps it.
        let fixture = script
            .replace(
                "/usr/bin/ssh",
                "/bin/sh -c 'echo $$ > child; exec /bin/sleep 8'",
            )
            .replace("</dev/tty", "</dev/null");
        fs::write(&path, fixture).unwrap();
        let mut launcher = Command::new("/bin/bash")
            .arg(&path)
            .env("TERM", "xterm")
            .spawn()
            .unwrap();
        let child_path = path.with_file_name("child");
        let start = Instant::now();
        while fs::read_to_string(&child_path)
            .unwrap_or_default()
            .trim()
            .is_empty()
            && start.elapsed() < Duration::from_secs(3)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid = fs::read_to_string(child_path).unwrap();
        drop(session);
        assert!(!launcher.wait().unwrap().success());
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(
            !Command::new("/bin/kill")
                .arg("-0")
                .arg(pid.trim())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            wait_for_login(&worker, Instant::now()).unwrap_err(),
            CANCELLED
        );
        assert!(!path.exists());
    }
}
