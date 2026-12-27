//! The terminal and OpenSSH own the entire conversation. The picker holds
//! a private connection and a nonce binding its package review.
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod macos;
#[cfg(target_os = "macos")]
use macos::terminal;
#[cfg(any(windows, all(test, target_os = "linux")))]
mod windows;
#[cfg(windows)]
use windows::terminal;
#[cfg(not(windows))]
mod probe;
use super::ssh_package;
use daedalus_proto::{
    hosts::{SavedHost, login_command, scrub_credentials},
    remote::SshTarget,
};
#[cfg(not(windows))]
use std::time::Instant;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Weak},
    time::Duration,
};
use uuid::Uuid;

const CHANGED: &str = "SSH target or login changed. Sign in and review again.";
const CANCELLED: &str = "SSH sign-in cancelled or timed out.";
const MANUAL: &str = "Sign in manually in a trusted terminal, then test the connection.";

pub(crate) struct Session {
    #[cfg(not(windows))]
    directory: tempfile::TempDir,
    #[cfg(windows)]
    connection: windows::Connection,
    host: SavedHost,
    nonce: Arc<Uuid>,
}

pub(crate) struct Worker {
    socket: PathBuf,
    #[cfg(windows)]
    connection: windows::Connection,
    host: SavedHost,
    nonce: Weak<Uuid>,
}

impl Session {
    pub(crate) fn new(host: &SavedHost) -> Result<Self, String> {
        if !host.enabled || login_command(&host.endpoint).is_none() {
            return Err(CHANGED.into());
        }
        if !SshTarget::parse(&host.endpoint)?.forwards_to_ssh_host() {
            return Err(ssh_package::GATEWAY.into());
        }
        if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            return Err(MANUAL.into());
        }
        #[cfg(not(windows))]
        let builder = &mut tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(target_os = "macos")]
        let parent = macos::private_parent(Path::new("/private/tmp"), 0)?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let parent = Path::new("/tmp");
        Ok(Self {
            #[cfg(windows)]
            connection: Default::default(),
            #[cfg(not(windows))]
            directory: builder.tempdir_in(parent).map_err(|_| MANUAL)?,
            host: host.clone(),
            nonce: Arc::new(Uuid::new_v4()),
        })
    }

    pub(crate) fn worker(&self) -> Worker {
        Worker {
            #[cfg(windows)]
            connection: self.connection.clone(),
            #[cfg(windows)]
            socket: PathBuf::new(),
            #[cfg(not(windows))]
            socket: self.directory.path().join("master"),
            host: self.host.clone(),
            nonce: Arc::downgrade(&self.nonce),
        }
    }
}

fn isolated(cmd: &mut Command) {
    scrub_credentials(cmd);
    cmd.env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

#[cfg(not(windows))]
impl Drop for Session {
    fn drop(&mut self) {
        let socket = self.directory.path().join("master");
        if socket.exists() {
            // -O exit can only address this session's local control socket.
            let mut ssh = Command::new("/usr/bin/ssh");
            isolated(&mut ssh);
            ssh.args(["-F", "/dev/null", "-S"])
                .arg(socket)
                .args(["-O", "exit", "--", "localhost"]);
            let _ = ssh.status();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn terminal(host: &SavedHost, socket: &Path) -> Result<Command, String> {
    let (program, flags) = [
        ("/usr/bin/xterm", &["-e"][..]),
        ("/usr/bin/gnome-terminal", &["--wait", "--"][..]),
        ("/usr/bin/konsole", &["--nofork", "-e"][..]),
    ]
    .into_iter()
    .find(|(path, _)| Path::new(path).is_file())
    .ok_or(MANUAL)?;
    let mut cmd = Command::new(program);
    cmd.args(flags);
    configure(&mut cmd, host, socket)?;
    Ok(cmd)
}

#[cfg(not(windows))]
fn configure(cmd: &mut Command, host: &SavedHost, socket: &Path) -> Result<(), String> {
    login_command(&host.endpoint).ok_or(CHANGED)?;
    let target = SshTarget::parse(&host.endpoint)?;
    isolated(cmd);
    cmd.args(["/usr/bin/ssh", "-T", "-M", "-S"])
        .arg(socket)
        .args([
            "-o",
            "ControlPersist=120",
            "-o",
            "BatchMode=no",
            "-o",
            "StrictHostKeyChecking=ask",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
        ]);
    if let Some(port) = target.port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.arg("--").arg(target.display_label()).arg("true");
    Ok(())
}

impl Worker {
    fn binding(&self, host: &SavedHost) -> Result<String, String> {
        if &self.host != host {
            return Err(CHANGED.into());
        }
        Ok(self.nonce.upgrade().ok_or(CANCELLED)?.to_string())
    }

    #[cfg(not(windows))]
    fn wait(&self, mut cmd: Command) -> Result<(), String> {
        let mut child = cmd.spawn().map_err(|_| MANUAL)?;
        let started = Instant::now();
        loop {
            if self.nonce.strong_count() == 0 || started.elapsed() > Duration::from_secs(180) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            if let Some(status) = child.try_wait().map_err(|_| MANUAL)? {
                #[cfg(target_os = "macos")]
                if status.success() {
                    return macos::wait_for_login(self, started);
                }
                return if status.success() && self.socket.exists() {
                    Ok(())
                } else {
                    Err(
                        "SSH sign-in cancelled or failed. Check the host key and credentials."
                            .into(),
                    )
                };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub(super) fn fields(package: &str) -> Result<[&str; 3], String> {
    let (package, binding) = package.rsplit_once(' ').ok_or(CHANGED)?;
    if binding != "batch" && Uuid::parse_str(binding).is_err() {
        return Err(CHANGED.into());
    }
    let [old, arch, digest, _] = ssh_package::fields(package)?;
    Ok([old, arch, digest])
}

pub(super) fn run(
    host: &SavedHost,
    proposal: Option<&str>,
    worker: Option<&Worker>,
    token: Option<String>,
    daemon: &mut Option<Result<String, String>>,
) -> Result<String, String> {
    let binding = match worker {
        Some(w) => w.binding(host)?,
        None => "batch".into(),
    };
    let package_check = |proposal: Option<&str>| {
        #[cfg(windows)]
        if let Some(w) = worker {
            return w.connection.package(&w.nonce, proposal);
        }
        ssh_package::run(&host.endpoint, proposal, worker.map(|w| w.socket.as_path()))
    };
    if let Some(review) = proposal {
        let (package, expected) = review.rsplit_once(' ').ok_or(CHANGED)?;
        if binding != expected {
            return Err(CHANGED.into());
        }
        let installed = package_check(Some(package))?;
        if let Some(w) = worker {
            *daemon = Some(w.probe(token));
        }
        return Ok(installed);
    }
    if let Some(w) = worker {
        w.wait(terminal(host, &w.socket)?)?;
        w.binding(host)?;
        // Probe independently. An up-to-date or unsupported package still
        // needs to report the daemon's authentication and protocol status.
        *daemon = Some(w.probe(token));
        w.binding(host)?;
    }
    let package = package_check(None)?;
    Ok(format!("{package} {binding}"))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[test]
fn ssh_login_reprobe_platform_rejects_another_port_or_session() {
    let host = SavedHost {
        id: Uuid::new_v4(),
        name: "build".into(),
        endpoint: "ssh://dev@build:2222/socket".into(),
        enabled: true,
        token_env: None,
    };
    let session = Session::new(&host).unwrap();
    let worker = session.worker();
    let review = format!(
        "absent amd64 {} {} {}",
        "a".repeat(64),
        "b".repeat(64),
        worker.binding(&host).unwrap()
    );
    for destination in ["ssh://dev@other:2222/socket", "ssh://dev@build:22/socket"] {
        let changed = SavedHost {
            endpoint: destination.into(),
            ..host.clone()
        };
        assert_eq!(
            run(&changed, Some(&review), Some(&worker), None, &mut None).unwrap_err(),
            CHANGED
        );
    }
    let fresh = Session::new(&host).unwrap();
    assert_eq!(
        run(&host, Some(&review), Some(&fresh.worker()), None, &mut None).unwrap_err(),
        CHANGED
    );
    drop(session);
    assert_eq!(
        run(&host, Some(&review), Some(&worker), None, &mut None).unwrap_err(),
        CANCELLED
    );
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn ssh_login_reprobe_isolates_terminal_and_binds_the_review() {
        let host = SavedHost {
            id: Uuid::new_v4(),
            name: "build".into(),
            enabled: true,
            endpoint: "ssh://dev@build:2222/socket".into(),
            token_env: None,
        };
        let session = Session::new(&host).unwrap();
        let worker = session.worker();
        let mut cmd = Command::new("xterm");
        configure(&mut cmd, &host, &worker.socket).unwrap();
        let args = cmd
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.ends_with(&["-p", "2222", "--", "dev@build", "true"]));
        assert!(args.contains(&"StrictHostKeyChecking=ask"));
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("sudo") || arg.contains("apt"))
        );
        assert!(
            cmd.get_envs()
                .any(|(key, value)| key == "DAEDALUS_AUTH_TOKEN" && value.is_none())
        );

        // A stand-in terminal handles both prompts locally. Even if it prints
        // sensitive diagnostics they cannot reach the picker.
        let fixture = session.directory.path().join("terminal");
        fs::write(
            &fixture,
            r#"
            printf 'password: fixture-password\ncode: 123456\n' >&2
            if [ "$1" = fail ]; then echo "host key verification failed" >&2; exit 255; fi
            touch "$2"
        "#,
        )
        .unwrap();
        let terminal = |mode: &str| {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg(&fixture).arg(mode).arg(&worker.socket);
            isolated(&mut cmd);
            cmd
        };
        let failure = worker.wait(terminal("fail")).unwrap_err();
        assert!(failure.contains("host key"));
        assert!(!failure.contains("fixture-password") && !failure.contains("123456"));
        assert!(!worker.socket.exists());
        worker.wait(terminal("success")).unwrap();
        fs::remove_file(&worker.socket).unwrap();
        let plan = format!(
            "absent amd64 {} {} {}",
            "a".repeat(64),
            "b".repeat(64),
            worker.binding(&host).unwrap()
        );
        assert_eq!(fields(&plan).unwrap()[1], "amd64");
        let other = SavedHost {
            endpoint: "ssh://dev@other:2222/socket".into(),
            ..host.clone()
        };
        assert_eq!(
            run(&other, Some(&plan), Some(&worker), None, &mut None).unwrap_err(),
            CHANGED
        );
        assert_eq!(
            run(&host, Some(&plan), None, None, &mut None).unwrap_err(),
            CHANGED
        );
        let fresh = Session::new(&host).unwrap();
        assert_eq!(
            run(&host, Some(&plan), Some(&fresh.worker()), None, &mut None).unwrap_err(),
            CHANGED
        );
        drop(session);
        assert_eq!(worker.binding(&host).unwrap_err(), CANCELLED);
        assert!(!worker.socket.parent().unwrap().exists());
    }
}
