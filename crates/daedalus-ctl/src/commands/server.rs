use crate::client::{ClientError, DaemonClient};
use daedalus_proto::{ClientMessage, NamedServer, ResponsePayload, remote::SshTarget};
use std::fs::{self, File};
use std::path::Path;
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
    Relay { name: String },
}

fn remote_command(
    target: &SshTarget,
    action: &Action,
) -> Result<tokio::process::Command, ClientError> {
    let mut cmd = std::process::Command::new("ssh");
    daedalus_proto::hosts::scrub_credentials(&mut cmd);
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
        Action::Relay { name } => Some(("relay", name)),
    };
    if let Some((verb, name)) = pair {
        cmd.arg(verb).arg(NamedServer::new(name)?.name());
    } else {
        cmd.arg("list");
    }
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    Ok(cmd)
}

async fn local_client(server: &NamedServer) -> Result<DaemonClient, ClientError> {
    DaemonClient::connect_with_auth(&server.socket_path(), Some(&server.token()?)).await
}

pub(crate) async fn connect(
    name: &str,
    host: Option<&str>,
    profile: &Path,
) -> Result<DaemonClient, ClientError> {
    let server = NamedServer::new(name)?;
    timeout(Duration::from_secs(20), async {
        let Some(alias) = host else {
            return local_client(&server).await;
        };
        let target = SshTarget::parse(&super::host::lookup(profile, alias)?.endpoint)?;
        let mut command = remote_command(&target, &Action::Relay { name: name.into() })?;
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut client = DaemonClient::from_ssh_relay(child);
        // Verify the authenticated relay before sending the user's command.
        version(&mut client).await?;
        Ok(client)
    })
    .await?
}

async fn version(client: &mut DaemonClient) -> Result<String, ClientError> {
    match client.request(ClientMessage::Ping).await? {
        ResponsePayload::Pong(info) => Ok(info.version),
        _ => Err("expected a daemon pong".into()),
    }
}

async fn ping(server: &NamedServer) -> Result<String, ClientError> {
    timeout(Duration::from_secs(3), async {
        version(&mut local_client(server).await?).await
    })
    .await?
}

// Authenticate on the SSH host and relay the same open stream. A second SSH
// login could land on another machine even when the alias is unchanged.
async fn relay(server: &NamedServer) -> Result<(), ClientError> {
    use std::io::{IsTerminal, Read};
    use tokio::io::AsyncWriteExt;
    if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() {
        return Err("SSH pipes required".into());
    }
    let client = timeout(Duration::from_secs(10), local_client(server)).await??;
    let (mut reader, mut writer) = tokio::io::split(client.into_stream());
    // A blocked stdin read must not hold the Tokio runtime open on daemon EOF.
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    std::thread::Builder::new()
        .name("server-stdin".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut buf = [0; 16384];
            loop {
                let count = match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if tx.blocking_send(buf[..count].to_vec()).is_err() {
                    break;
                }
            }
        })?;
    let mut output = tokio::io::stdout();
    tokio::select! {
        result = tokio::io::copy(&mut reader, &mut output) => { result?; }
        result = async {
            while let Some(bytes) = rx.recv().await {
                writer.write_all(&bytes).await?;
            }
            writer.shutdown().await
        } => result?,
    }
    Ok(())
}

async fn create(server: &NamedServer) -> Result<(), ClientError> {
    if ping(server).await.is_ok() {
        return Err("server is already running".into());
    }
    let executable = std::env::current_exe()?
        .with_file_name(format!("daedalusd{}", std::env::consts::EXE_SUFFIX));
    let mut command = std::process::Command::new(if executable.is_file() {
        executable
    } else {
        "daedalusd".into()
    });
    daedalus_proto::hosts::scrub_credentials(&mut command);
    let mut command = tokio::process::Command::from(command);
    let launch = Uuid::new_v4().to_string();
    let instance = server.runtime_dir().join("instance");
    command
        .args(["--server", server.name(), "--server-instance", &launch])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "DAEDALUS_SOCKET",
        "DAEDALUS_EVENTS_SOCKET",
        "DAEDALUS_RUNTIME_DIR",
        "DAEDALUS_STATE_FILE",
        "DAEDALUS_PANE_ID",
        "DAEDALUS_WORKSPACE_ID",
        "DAEDALUS_PANE_ROLE",
    ] {
        command.env_remove(key);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    let startup = timeout(Duration::from_secs(15), async {
        loop {
            if child.try_wait()?.is_some() {
                return Err::<(), ClientError>(
                    "daemon exited during startup (already running or invalid runtime directory)"
                        .into(),
                );
            }
            if fs::read_to_string(&instance).is_ok_and(|id| id == launch)
                && ping(server).await.is_ok()
                && child.try_wait()?.is_none()
            {
                return Ok(());
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| Err("daemon startup timed out".into()));
    if let Err(error) = startup {
        if child.try_wait()?.is_none() {
            child.kill().await?;
        }
        return Err(error);
    }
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
        if matches!(action, Action::Relay { .. }) {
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
        Action::Relay { name } => relay(&NamedServer::new(&name)?).await?,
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
