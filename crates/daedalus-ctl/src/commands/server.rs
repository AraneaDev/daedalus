use crate::client::{ClientError, DaemonClient};
use daedalus_proto::{ClientMessage, NamedServer, ResponsePayload, remote::SshTarget};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Action {
    /// List running named daemons.
    List,
    /// Start a daemon, reusing any saved state for this name.
    Create { name: String },
    /// Authenticate and show the selected daemon version.
    Connect { name: String },
    /// Ask just this daemon instance to shut down gracefully.
    Stop { name: String },
    /// Internal SSH handoff. Never include a credential in command arguments.
    #[command(hide = true)]
    Resolve { name: String },
}

fn remote_command(
    target: &SshTarget,
    action: &Action,
) -> Result<tokio::process::Command, ClientError> {
    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
    if let Some(port) = target.port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.arg("--")
        .arg(target.display_label())
        .args(["daedalus-ctl", "server"]);
    // OpenSSH joins command arguments for the remote shell. Only send fixed verbs
    // and validated, single-word names. Never forward a local path or token.
    let pair = match action {
        Action::List => None,
        Action::Create { name } => Some(("create", name)),
        Action::Connect { name } => Some(("connect", name)),
        Action::Stop { name } => Some(("stop", name)),
        Action::Resolve { name } => Some(("resolve", name)),
    };
    if let Some((verb, name)) = pair {
        cmd.arg(verb).arg(NamedServer::new(name)?.name());
    } else {
        cmd.arg("list");
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    Ok(cmd)
}

pub(crate) async fn resolve(
    name: &str,
    host: Option<&str>,
    profile: &Path,
) -> Result<(PathBuf, Option<String>), ClientError> {
    let server = NamedServer::new(name)?;
    let Some(alias) = host else {
        return Ok((server.socket_path(), Some(server.token()?)));
    };
    let endpoint = super::host::lookup(profile, alias)?.endpoint;
    let target = SshTarget::parse(&endpoint)?;
    let mut command = remote_command(&target, &Action::Resolve { name: name.into() })?;
    let result = timeout(Duration::from_secs(20), command.output()).await??;
    if !result.status.success() {
        return Err("cannot resolve named server over SSH".into());
    }
    let (path, token): (String, Uuid) =
        serde_json::from_slice(&result.stdout).map_err(|_| "invalid SSH server response")?;
    if !path.starts_with('/')
        || path.contains(['?', ':', '%'])
        || !path.ends_with(&format!("/server-{name}/rpc.sock"))
    {
        return Err("invalid remote server socket".into());
    }
    let authority = endpoint["ssh://".len()..]
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    let socket = format!("ssh://{authority}{path}");
    SshTarget::parse(&socket)?;
    Ok((socket.into(), Some(token.to_string())))
}

async fn ping(server: &NamedServer) -> Result<String, ClientError> {
    check_endpoint(
        &server.socket_path(),
        Some(&server.token()?),
        Duration::from_secs(3),
    )
    .await
}

async fn check_endpoint(
    socket: &Path,
    token: Option<&str>,
    deadline: Duration,
) -> Result<String, ClientError> {
    timeout(deadline, async {
        let mut client = DaemonClient::connect_with_auth(socket, token).await?;
        match client.request(ClientMessage::Ping).await? {
            ResponsePayload::Pong(info) => Ok(info.version),
            _ => Err("expected a daemon pong".into()),
        }
    })
    .await?
}

async fn create(server: &NamedServer) -> Result<(), ClientError> {
    if ping(server).await.is_ok() {
        return Err("server is already running".into());
    }
    let executable = std::env::current_exe()?
        .with_file_name(format!("daedalusd{}", std::env::consts::EXE_SUFFIX));
    let mut command = tokio::process::Command::new(if executable.is_file() {
        executable
    } else {
        "daedalusd".into()
    });
    command
        .args(["--server", server.name()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "DAEDALUS_SOCKET",
        "DAEDALUS_EVENTS_SOCKET",
        "DAEDALUS_RUNTIME_DIR",
        "DAEDALUS_STATE_FILE",
        "DAEDALUS_AUTH_TOKEN",
        "DAEDALUS_HUMAN_TOKEN",
        "DAEDALUS_AUTOMATION_TOKEN",
        "DAEDALUS_PANE_ID",
        "DAEDALUS_WORKSPACE_ID",
        "DAEDALUS_PANE_ROLE",
    ] {
        command.env_remove(key);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    timeout(Duration::from_secs(15), async {
        loop {
            if child.try_wait()?.is_some() {
                return Err::<(), ClientError>(
                    "daemon exited during startup (already running or invalid runtime directory)"
                        .into(),
                );
            }
            if ping(server).await.is_ok() && child.try_wait()?.is_none() {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| "daemon startup timed out, check server list")??;
    println!("{} started", server.name());
    Ok(())
}

async fn stop(server: &NamedServer) -> Result<(), ClientError> {
    server.check_runtime()?;
    let path = server.runtime_dir().join("instance");
    let id: Uuid = fs::read_to_string(&path)?.parse()?;
    ping(server).await?;
    let marker = server.stop_path(id);
    File::create_new(&marker)?;
    let lock = File::open(server.runtime_dir().join("instance.lock"))?;
    timeout(Duration::from_secs(15), async {
        while lock.try_lock().is_err() && fs::read_to_string(&path)? == id.to_string() {
            sleep(Duration::from_millis(100)).await;
        }
        Ok::<(), ClientError>(())
    })
    .await
    .map_err(|_| "daemon shutdown timed out")??;
    println!("{} stopped", server.name());
    Ok(())
}

pub(crate) async fn execute(
    action: Action,
    host: Option<&str>,
    profile: &Path,
) -> Result<(), ClientError> {
    if let Some(alias) = host {
        if let Action::Connect { name } = &action {
            let (socket, token) = resolve(name, host, profile).await?;
            let version =
                check_endpoint(&socket, token.as_deref(), Duration::from_secs(15)).await?;
            println!("{name} daedalusd v{version}");
            return Ok(());
        }
        if matches!(action, Action::Resolve { .. }) {
            return Err("local operation required".into());
        }
        let target = SshTarget::parse(&super::host::lookup(profile, alias)?.endpoint)?;
        let mut cmd = remote_command(&target, &action)?;
        if !timeout(Duration::from_secs(40), cmd.status())
            .await??
            .success()
        {
            return Err("remote server command failed".into());
        }
        return Ok(());
    }
    match action {
        Action::List => {
            let root = daedalus_proto::default_runtime_dir();
            if !root.try_exists()? {
                return Ok(());
            }
            let mut names = Vec::new();
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.strip_prefix("server-"))
                    && let Ok(server) = NamedServer::new(name)
                    && ping(&server).await.is_ok()
                {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            for name in names {
                println!("{name}");
            }
        }
        Action::Create { name } => create(&NamedServer::new(&name)?).await?,
        Action::Stop { name } => stop(&NamedServer::new(&name)?).await?,
        Action::Connect { name } => {
            let version = ping(&NamedServer::new(&name)?).await?;
            println!("{name} daedalusd v{version}");
        }
        Action::Resolve { name } => {
            use std::io::IsTerminal;
            if std::io::stdout().is_terminal() {
                return Err("SSH pipe required".into());
            }
            let server = NamedServer::new(&name)?;
            ping(&server).await?;
            println!(
                "{}",
                serde_json::to_string(&(server.socket_path(), server.token()?))?
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_uses_only_the_saved_authority_and_validated_names() {
        let target = SshTarget::parse("ssh://user@box:2222/tmp/other.sock").unwrap();
        assert!(
            remote_command(
                &target,
                &Action::Stop {
                    name: "x;echo".into()
                }
            )
            .is_err()
        );
        let command = remote_command(
            &target,
            &Action::Create {
                name: "blue".into(),
            },
        )
        .unwrap();
        let args = command.as_std().get_args().collect::<Vec<_>>();
        assert!(
            args.ends_with(
                &[
                    "-p",
                    "2222",
                    "--",
                    "user@box",
                    "daedalus-ctl",
                    "server",
                    "create",
                    "blue"
                ]
                .map(std::ffi::OsStr::new)
            )
        );
    }
}
