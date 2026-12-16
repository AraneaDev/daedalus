use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::task::JoinHandle;

const DEFAULT_REMOTE_TCP_TARGET: &str = "127.0.0.1:7777";
const TUNNEL_READY_TIMEOUT: Duration = Duration::from_secs(10);
const TUNNEL_POLL_INTERVAL: Duration = Duration::from_millis(50);
const DIAGNOSTIC_FLUSH_TIMEOUT: Duration = Duration::from_millis(150);
const DIAGNOSTIC_TAIL_LIMIT: usize = 16 * 1024;

type DiagnosticTail = Arc<Mutex<VecDeque<u8>>>;

/// Parsed `ssh://[user@]host[:port][/remote/socket/path]` or `ssh://[user@]host[:port][?tcp=host:port]` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub remote_target: Option<String>,
}

impl SshTarget {
    /// Parses an `ssh://` target URI, validating against empty hosts, invalid ports,
    /// control/whitespace characters, and leading-dash SSH option injection.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let rest = raw
            .strip_prefix("ssh://")
            .ok_or_else(|| "SSH target must start with 'ssh://'".to_string())?;
        if rest.is_empty() {
            return Err("SSH target cannot be empty".to_string());
        }
        if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("SSH target cannot contain whitespace or control characters".to_string());
        }

        let (authority, suffix) = match rest.find(['/', '?']) {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };

        let (user, host, port) = parse_authority(authority)?;
        let remote_target = parse_remote_suffix(suffix)?;

        Ok(Self {
            user,
            host,
            port,
            remote_target,
        })
    }

    /// Returns the remote forwarding destination for `ssh -L 127.0.0.1:<local_port>:<spec>`.
    ///
    /// Uses the explicit remote Unix socket path or `?tcp=...` target when provided,
    /// otherwise defaults to `127.0.0.1:7777` (matching `daedalusd --socket tcp://127.0.0.1:7777`).
    pub fn remote_forward_spec(&self) -> String {
        self.remote_target
            .clone()
            .unwrap_or_else(|| DEFAULT_REMOTE_TCP_TARGET.to_string())
    }

    /// Maintenance via SSH must run on the machine serving the selected endpoint.
    pub fn forwards_to_ssh_host(&self) -> bool {
        let forward = self.remote_forward_spec();
        forward.starts_with('/')
            || forward.rsplit_once(':').is_some_and(|(address, _)| {
                matches!(address, "127.0.0.1" | "localhost" | "[::1]" | "::1")
            })
    }

    /// Returns `user@host` if a user is set, otherwise `host`.
    pub fn display_label(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }
}

fn validate_ssh_token(value: &str, kind: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("SSH {kind} cannot be empty"));
    }
    if value.starts_with('-') {
        return Err(format!("SSH {kind} cannot start with '-'"));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "SSH {kind} cannot contain whitespace or control characters"
        ));
    }
    Ok(())
}

fn parse_port(raw: &str, context: &str) -> Result<u16, String> {
    if raw.is_empty() {
        return Err(format!("{context} port cannot be empty after ':'"));
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("invalid {context} port '{raw}'"))?;
    if port == 0 {
        return Err(format!("{context} port must be between 1 and 65535"));
    }
    Ok(port)
}

fn parse_authority(authority: &str) -> Result<(Option<String>, String, Option<u16>), String> {
    if authority.is_empty() {
        return Err("SSH host cannot be empty".to_string());
    }
    if authority.matches('@').count() > 1 {
        return Err("SSH target cannot contain multiple '@' characters".to_string());
    }

    let (user, host_port) = match authority.split_once('@') {
        Some((u, hp)) => {
            validate_ssh_token(u, "user")?;
            if u.contains(':') || u.contains('\\') {
                return Err("SSH user contains invalid characters".to_string());
            }
            (Some(u.to_string()), hp)
        }
        None => (None, authority),
    };

    let (host, port) = if let Some(after_open) = host_port.strip_prefix('[') {
        let close_idx = after_open
            .find(']')
            .ok_or_else(|| "unclosed '[' in IPv6 SSH host".to_string())?;
        let inner_host = &after_open[..close_idx];
        let trailing = &after_open[close_idx + 1..];
        let port = if trailing.is_empty() {
            None
        } else if let Some(port_str) = trailing.strip_prefix(':') {
            Some(parse_port(port_str, "SSH")?)
        } else {
            return Err("unexpected characters after ']' in SSH host".to_string());
        };
        (inner_host, port)
    } else if let Some((h, port_str)) = host_port.rsplit_once(':') {
        if h.contains(':') {
            return Err("IPv6 SSH hosts must be enclosed in brackets '[...]'".to_string());
        }
        (h, Some(parse_port(port_str, "SSH")?))
    } else {
        (host_port, None)
    };

    validate_ssh_token(host, "host")?;
    if host.contains('\\') {
        return Err("SSH host contains invalid characters".to_string());
    }

    Ok((user, host.to_string(), port))
}

fn parse_remote_suffix(suffix: &str) -> Result<Option<String>, String> {
    if suffix.is_empty() {
        return Ok(None);
    }

    if let Some(query) = suffix.strip_prefix('?') {
        return parse_tcp_query(query).map(Some);
    }

    if let Some((path, query)) = suffix.split_once('?') {
        if path == "/" {
            return parse_tcp_query(query).map(Some);
        }
        return Err("cannot specify both a remote socket path and query parameters".to_string());
    }

    if suffix == "/" {
        return Err("remote socket path cannot be empty '/'".to_string());
    }

    Ok(Some(suffix.to_string()))
}

fn parse_tcp_query(query: &str) -> Result<String, String> {
    let tcp_addr = query.strip_prefix("tcp=").ok_or_else(|| {
        format!("unsupported SSH query parameter '{query}' (expected tcp=host:port)")
    })?;
    let (host, port_str) = tcp_addr
        .rsplit_once(':')
        .ok_or_else(|| "tcp query target must be in host:port form".to_string())?;
    let host_unbracketed = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    validate_ssh_token(host_unbracketed, "remote tcp host")?;
    if host.contains('/') {
        return Err("invalid remote TCP host".into());
    }
    let port = parse_port(port_str, "remote tcp")?;
    Ok(format!("{host}:{port}"))
}

/// Builds OpenSSH CLI arguments for a background port-forwarding tunnel.
pub fn build_ssh_forward_args(target: &SshTarget, local_port: u16) -> Vec<String> {
    let mut args = vec![
        "-N".to_string(),
        "-T".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
        "-L".to_string(),
        format!("127.0.0.1:{local_port}:{}", target.remote_forward_spec()),
    ];
    if let Some(port) = target.port {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    args.push("--".to_string());
    args.push(target.display_label());
    args
}

/// Active OpenSSH local port-forwarding tunnel backed by a child `ssh` process.
pub struct SshTunnel {
    child: tokio::process::Child,
    diagnostics: DiagnosticTail,
    stderr_task: JoinHandle<()>,
    local_endpoint: PathBuf,
    target: SshTarget,
}

impl SshTunnel {
    /// Reserves an ephemeral localhost TCP port, spawns `ssh -N -T -L ...`,
    /// and waits up to 10 seconds for the forwarded local port to accept connections.
    pub async fn start(target: SshTarget) -> std::io::Result<Self> {
        Self::start_with_command(target, TUNNEL_READY_TIMEOUT, |target, port| {
            let mut cmd = Command::new("ssh");
            cmd.args(build_ssh_forward_args(target, port));
            cmd
        })
        .await
    }

    /// Background observers must never prompt for passwords or host keys.
    pub async fn start_background(target: SshTarget) -> std::io::Result<Self> {
        Self::start_batch(target, false).await
    }

    pub(crate) async fn start_batch(target: SshTarget, fresh_login: bool) -> std::io::Result<Self> {
        Self::start_with_command(target, TUNNEL_READY_TIMEOUT, |target, port| {
            let mut cmd = Command::new("ssh");
            cmd.args(["-o", "BatchMode=yes"]);
            if fresh_login {
                // A ControlMaster session could outlive a removed or rotated key.
                cmd.args(["-S", "none"]);
            }
            cmd.args(build_ssh_forward_args(target, port));
            cmd
        })
        .await
    }

    async fn start_with_command(
        target: SshTarget,
        timeout: Duration,
        command: impl FnOnce(&SshTarget, u16) -> Command,
    ) -> std::io::Result<Self> {
        let reservation = reserve_local_port()?;
        let local_port = reservation.local_addr()?.port();

        let mut child_command = command(&target, local_port);
        crate::hosts::scrub_credentials(&mut child_command);
        let mut cmd = tokio::process::Command::from(child_command);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true);

        #[cfg(windows)]
        let stderr = {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let (reader, writer) = diagnostic_pipe().await?;
            cmd.creation_flags(CREATE_NO_WINDOW);
            cmd.stderr(Stdio::from(writer));
            reader
        };
        #[cfg(not(windows))]
        cmd.stderr(Stdio::piped());

        drop(reservation);
        let child = cmd.spawn()?;
        #[cfg(not(windows))]
        let mut child = child;
        // The Windows command owns the parent's copy of the writer.
        drop(cmd);
        #[cfg(not(windows))]
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| std::io::Error::other("ssh tunnel stderr was not captured"))?;
        let (diagnostics, stderr_task) = drain_stderr(stderr);
        let mut tunnel = Self {
            child,
            diagnostics,
            stderr_task,
            local_endpoint: PathBuf::from(format!("tcp://127.0.0.1:{local_port}")),
            target,
        };

        let readiness = async {
            loop {
                if let Ok(probe) = tokio::net::TcpStream::connect(("127.0.0.1", local_port)).await
                    && confirms_listener(&probe)?
                {
                    return Ok::<(), std::io::Error>(());
                }
                tokio::time::sleep(TUNNEL_POLL_INTERVAL).await;
            }
        };

        tokio::select! {
            biased;
            // A refused loopback connection can remain pending on Windows.
            status = tunnel.child.wait() => {
                let status = status?;
                let detail = tunnel.startup_diagnostic().await;
                Err(std::io::Error::other(format!(
                    "ssh tunnel to {} exited early ({status}){detail}",
                    tunnel.target.display_label()
                )))
            }
            result = tokio::time::timeout(timeout, readiness) => {
                if let Ok(result) = result {
                    result?;
                    return Ok(tunnel);
                }
                let _ = tunnel.child.start_kill();
                let detail = tunnel.startup_diagnostic().await;
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "timed out waiting for ssh tunnel to {}{detail}",
                        tunnel.target.display_label()
                    ),
                ))
            }
        }
    }

    async fn startup_diagnostic(&mut self) -> String {
        // Gather any bytes already in the pipe. A child or proxy can leave a
        // descendant holding stderr open, so EOF is never required.
        let _ = tokio::time::timeout(DIAGNOSTIC_FLUSH_TIMEOUT, &mut self.stderr_task).await;
        let bytes: Vec<_> = self
            .diagnostics
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .iter()
            .copied()
            .collect();
        let text = String::from_utf8_lossy(&bytes);
        if text.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", text.trim())
        }
    }

    /// Returns the local `tcp://127.0.0.1:<port>` endpoint that forwards to the remote daemon.
    pub fn local_endpoint(&self) -> &Path {
        &self.local_endpoint
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        self.stderr_task.abort();
        // Tokio reaps the killed child without waiting in the caller's thread.
        let _ = self.child.start_kill();
    }
}

fn confirms_listener(probe: &tokio::net::TcpStream) -> std::io::Result<bool> {
    // A loopback socket can connect to itself before SSH binds the forward.
    Ok(probe.local_addr()? != probe.peer_addr()?)
}

fn reserve_local_port() -> std::io::Result<tokio::net::TcpSocket> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    // A concurrent fork can retain this descriptor until exec. Reserve the
    // port without listening so the readiness probe cannot reach that copy.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))?;
    Ok(socket)
}

fn drain_stderr(
    mut stderr: impl AsyncRead + Send + Unpin + 'static,
) -> (DiagnosticTail, JoinHandle<()>) {
    let tail = Arc::new(Mutex::new(VecDeque::with_capacity(DIAGNOSTIC_TAIL_LIMIT)));
    let shared = tail.clone();
    let task = tokio::spawn(async move {
        let mut chunk = [0; 4096];
        loop {
            let received = match stderr.read(&mut chunk).await {
                Ok(0) => break,
                Ok(received) => received,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let mut tail = shared.lock().unwrap_or_else(|err| err.into_inner());
            let discard = (tail.len() + received).saturating_sub(DIAGNOSTIC_TAIL_LIMIT);
            tail.drain(..discard);
            tail.extend(&chunk[..received]);
        }
    });
    (tail, task)
}

#[cfg(windows)]
async fn diagnostic_pipe() -> std::io::Result<(
    tokio::net::windows::named_pipe::NamedPipeServer,
    std::fs::File,
)> {
    use tokio::net::windows::named_pipe::ServerOptions;

    // A standard Windows child pipe uses a blocking Tokio read that cannot be
    // canceled while a descendant keeps a writer. An overlapped named pipe
    // lets aborting the drain release the reader without a waiting thread.
    let name = format!(r"\\.\pipe\daedalus-ssh-stderr-{}", uuid::Uuid::new_v4());
    let reader = ServerOptions::new()
        .access_inbound(true)
        .access_outbound(false)
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(&name)?;
    let writer = std::fs::OpenOptions::new().write(true).open(&name)?;
    reader.connect().await?;
    Ok((reader, writer))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE_MODE: &str = "DAEDALUS_TEST_SSH_MODE";
    const FIXTURE_PORT: &str = "DAEDALUS_TEST_SSH_PORT";

    fn fake_ssh(mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "remote::tests::fake_ssh_subprocess",
            "--nocapture",
        ])
        .env(FIXTURE_MODE, mode);
        cmd
    }

    #[test]
    fn fake_ssh_subprocess() {
        use std::io::{Read, Write};
        let Ok(mode) = std::env::var(FIXTURE_MODE) else {
            return;
        };
        let mut stderr = std::io::stderr().lock();
        match mode.as_str() {
            "forward" => {
                assert!(std::env::var_os("DAEDALUS_AUTH_TOKEN").is_none());
                let port: u16 = std::env::var(FIXTURE_PORT).unwrap().parse().unwrap();
                let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
                drop(listener.accept().unwrap());
                let (mut forwarded, _) = listener.accept().unwrap();
                stderr.write_all(&[b'x'; 256 * 1024]).unwrap();
                forwarded.write_all(b"forwarded").unwrap();
                // Keep the child alive for the tunnel owner to stop.
                let _ = forwarded.read(&mut [0]);
            }
            "failure" => {
                stderr.write_all(b"obsolete diagnostic\n").unwrap();
                stderr.write_all(&[b'x'; 256 * 1024]).unwrap();
                stderr.write_all(b"\nfixture startup failure\n").unwrap();
                std::process::exit(17);
            }
            "failure-with-helper" => {
                let _helper = fake_ssh("hold-pipe").spawn().unwrap();
                stderr
                    .write_all(b"fixture failure with inherited stderr\n")
                    .unwrap();
                std::process::exit(17);
            }
            "hold-pipe" => std::thread::sleep(Duration::from_secs(2)),
            other => panic!("unexpected fixture mode {other:?}"),
        }
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn connecting_to_the_same_loopback_socket_does_not_confirm_a_listener() {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap();
        let connection = tokio::time::timeout(Duration::from_secs(1), socket.connect(address))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(connection.local_addr().unwrap(), address);
        assert_eq!(connection.peer_addr().unwrap(), address);
        assert!(!confirms_listener(&connection).unwrap());
    }

    #[tokio::test]
    async fn ssh_port_reservation_does_not_accept_connections() {
        let reservation = reserve_local_port().unwrap();
        let address = reservation.local_addr().unwrap();
        let connection = tokio::time::timeout(
            Duration::from_secs(1),
            tokio::net::TcpStream::connect(address),
        )
        .await;
        assert!(
            !matches!(connection, Ok(Ok(_))),
            "readiness cannot succeed while the reservation is still open"
        );
    }

    #[tokio::test]
    async fn verbose_ssh_continues_forwarding_after_readiness() {
        use tokio::io::AsyncReadExt;
        let tunnel = SshTunnel::start_with_command(
            SshTarget::parse("ssh://fixture").unwrap(),
            Duration::from_secs(3),
            |_, port| {
                let mut cmd = fake_ssh("forward");
                cmd.env(FIXTURE_PORT, port.to_string())
                    .env("DAEDALUS_AUTH_TOKEN", "fixture-auth");
                cmd
            },
        )
        .await
        .unwrap();
        let addr = tunnel
            .local_endpoint()
            .to_str()
            .unwrap()
            .strip_prefix("tcp://")
            .unwrap();
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut reply = [0; 9];
        tokio::time::timeout(Duration::from_secs(1), stream.read_exact(&mut reply))
            .await
            .expect("verbose SSH must keep forwarding")
            .unwrap();
        assert_eq!(&reply, b"forwarded");
        drop(tunnel);
        match tokio::time::timeout(Duration::from_secs(2), stream.read(&mut [0]))
            .await
            .expect("the local tunnel child must stop after drop")
        {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            result => panic!("expected a closed forward after drop, got {result:?}"),
        }
    }

    #[tokio::test]
    async fn ssh_startup_failure_keeps_only_a_bounded_diagnostic_tail() {
        let error = SshTunnel::start_with_command(
            SshTarget::parse("ssh://fixture").unwrap(),
            Duration::from_secs(1),
            |_, _| fake_ssh("failure"),
        )
        .await
        .err()
        .expect("the fixture exits with an error");
        let message = error.to_string();
        assert!(
            message.contains("exited early") && message.contains("fixture startup failure"),
            "{message}"
        );
        assert!(!message.contains("obsolete diagnostic"));
        assert!(message.len() <= 20 * 1024);
    }

    #[tokio::test]
    async fn ssh_startup_error_does_not_wait_for_inherited_stderr_eof() {
        let start = std::time::Instant::now();
        let error = SshTunnel::start_with_command(
            SshTarget::parse("ssh://fixture").unwrap(),
            Duration::from_secs(2),
            |_, _| fake_ssh("failure-with-helper"),
        )
        .await
        .err()
        .expect("the fixture exits with an error");
        let message = error.to_string();
        assert!(
            message.contains("exited early")
                && message.contains("fixture failure with inherited stderr"),
            "{message}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "elapsed={:?}",
            start.elapsed()
        );
    }

    #[test]
    fn parses_valid_ssh_targets() {
        let basic = SshTarget::parse("ssh://devbox").unwrap();
        assert_eq!(
            basic,
            SshTarget {
                user: None,
                host: "devbox".to_string(),
                port: None,
                remote_target: None,
            }
        );
        assert_eq!(basic.display_label(), "devbox");
        assert_eq!(basic.remote_forward_spec(), "127.0.0.1:7777");

        let full =
            SshTarget::parse("ssh://tim@10.0.0.5:2222/run/user/1000/daedalus/daedalusd.sock")
                .unwrap();
        assert_eq!(
            full,
            SshTarget {
                user: Some("tim".to_string()),
                host: "10.0.0.5".to_string(),
                port: Some(2222),
                remote_target: Some("/run/user/1000/daedalus/daedalusd.sock".to_string()),
            }
        );
        assert_eq!(full.display_label(), "tim@10.0.0.5");
        assert_eq!(
            full.remote_forward_spec(),
            "/run/user/1000/daedalus/daedalusd.sock"
        );

        let ipv6 = SshTarget::parse("ssh://alice@[::1]:2200/tmp/daedalusd.sock").unwrap();
        assert_eq!(
            ipv6,
            SshTarget {
                user: Some("alice".to_string()),
                host: "::1".to_string(),
                port: Some(2200),
                remote_target: Some("/tmp/daedalusd.sock".to_string()),
            }
        );
        assert_eq!(ipv6.display_label(), "alice@::1");

        let tcp_query = SshTarget::parse("ssh://alice@host.example?tcp=127.0.0.1:8888").unwrap();
        assert_eq!(tcp_query.remote_forward_spec(), "127.0.0.1:8888");
    }

    #[test]
    fn rejects_invalid_and_option_injection_ssh_targets() {
        for bad in [
            "tcp://127.0.0.1:7777",
            "/run/user/1000/daedalus/daedalusd.sock",
            "ssh://",
            "ssh://:22",
            "ssh://@host",
            "ssh://user@",
            "ssh://-oProxyCommand=bad",
            "ssh://alice@-evilhost",
            "ssh://-baduser@host",
            "ssh://user@host:0",
            "ssh://user@host:70000",
            "ssh://user@host:",
            "ssh://user@host/run/sock with space",
            "ssh://user@host\n-oEvil",
            "ssh://user@host/",
            "ssh://user@host?unknown=1",
            "ssh://user@::1:22",
            "ssh://user@[::1",
        ] {
            assert!(
                SshTarget::parse(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn builds_ssh_forward_args_with_port_and_double_dash() {
        let target_default = SshTarget::parse("ssh://devbox").unwrap();
        assert_eq!(
            build_ssh_forward_args(&target_default, 54321),
            vec![
                "-N",
                "-T",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-L",
                "127.0.0.1:54321:127.0.0.1:7777",
                "--",
                "devbox",
            ]
        );

        let target_full = SshTarget::parse(
            "ssh://tim@remote.internal:2222/run/user/1000/daedalus/daedalusd.sock",
        )
        .unwrap();
        assert_eq!(
            build_ssh_forward_args(&target_full, 49152),
            vec![
                "-N",
                "-T",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-L",
                "127.0.0.1:49152:/run/user/1000/daedalus/daedalusd.sock",
                "-p",
                "2222",
                "--",
                "tim@remote.internal",
            ]
        );
    }
}
