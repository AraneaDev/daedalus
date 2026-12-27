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
    /// List running and stopped named daemons.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Preview deletion. Supply both reviewed values to delete stopped state.
    Delete {
        name: String,
        #[arg(long, requires = "confirm")]
        machine: Option<String>,
        #[arg(long, requires = "machine")]
        confirm: Option<String>,
    },
    /// Start a daemon, reusing any saved state for this name.
    Create { name: String },
    /// Create a private owner credential for an existing named server.
    ProvisionOwner { name: String },
    /// Replace the private owner credential and invalidate current owner sessions.
    RotateOwner { name: String },
    /// Authenticate and show the selected daemon version.
    Connect { name: String },
    /// Ask just this daemon instance to shut down gracefully.
    Stop { name: String },
    /// Internal SSH handoff. Never include a credential in command arguments.
    #[command(hide = true)]
    Relay { name: String },
    #[command(hide = true)]
    RelayOwner { name: String },
}

fn named_target(profile: &Path, alias: &str) -> Result<SshTarget, ClientError> {
    saved_target(&super::host::lookup(profile, alias)?)
}

fn saved_target(host: &daedalus_proto::hosts::SavedHost) -> Result<SshTarget, ClientError> {
    if !host.enabled {
        return Err("enable the saved SSH host before using named servers".into());
    }
    Ok(SshTarget::parse(&host.endpoint)?)
}

fn remote_command(
    target: &SshTarget,
    action: &Action,
) -> Result<tokio::process::Command, ClientError> {
    if !target.forwards_to_ssh_host() {
        return Err(
            "named servers require a socket or loopback destination on the SSH host".into(),
        );
    }
    let mut cmd = std::process::Command::new("ssh");
    daedalus_proto::hosts::scrub_credentials(&mut cmd);
    cmd.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
    if matches!(
        action,
        Action::List { .. }
            | Action::Delete { .. }
            | Action::RelayOwner { .. }
            | Action::ProvisionOwner { .. }
            | Action::RotateOwner { .. }
    ) {
        cmd.args([
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ClearAllForwardings=yes",
        ]);
    }
    if let Some(port) = target.port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.arg("--")
        .arg(target.display_label())
        .args(["daedalus-ctl", "server"]);
    // OpenSSH joins command arguments for the remote shell. Only send fixed verbs
    // and validated, single-word names. Never forward a local path or token.
    let pair = match action {
        Action::List { .. } => None,
        Action::Delete { name, .. } => Some(("delete", name)),
        Action::Create { name } => Some(("create", name)),
        Action::Connect { name } => Some(("connect", name)),
        Action::Stop { name } => Some(("stop", name)),
        Action::Relay { name } => Some(("relay", name)),
        Action::RelayOwner { name } => Some(("relay-owner", name)),
        Action::ProvisionOwner { name } => Some(("provision-owner", name)),
        Action::RotateOwner { name } => Some(("rotate-owner", name)),
    };
    if let Some((verb, name)) = pair {
        cmd.arg(verb).arg(NamedServer::new(name)?.name());
    } else {
        cmd.arg("list");
    }
    match action {
        Action::List { json: true } => {
            cmd.arg("--json");
        }
        Action::Delete {
            machine: Some(machine),
            confirm: Some(confirm),
            ..
        } => {
            for value in [machine, confirm] {
                if value.len() != 64 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err("invalid server review".into());
                }
            }
            cmd.args(["--machine", machine, "--confirm", confirm]);
        }
        _ => {}
    }
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    Ok(cmd)
}

async fn local_client(server: &NamedServer, owner: bool) -> Result<DaemonClient, ClientError> {
    if owner {
        return DaemonClient::connect_owner(server).await;
    }
    DaemonClient::connect_with_auth(&server.socket_path(), Some(&server.token()?)).await
}

pub(crate) async fn connect(
    name: &str,
    host: Option<&daedalus_proto::hosts::SavedHost>,
    owner: bool,
    binary_stream: bool,
) -> Result<DaemonClient, ClientError> {
    let server = NamedServer::new(name)?;
    timeout(Duration::from_secs(20), async {
        let Some(host) = host else {
            return local_client(&server, owner).await;
        };
        let target = saved_target(host)?;
        let action = if owner {
            Action::RelayOwner { name: name.into() }
        } else {
            Action::Relay { name: name.into() }
        };
        let mut command = remote_command(&target, &action)?;
        if binary_stream {
            command.stderr(Stdio::null());
        }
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
        version(&mut local_client(server, false).await?).await
    })
    .await?
}

// Authenticate on the SSH host and relay the same open stream. A second SSH
// login could land on another machine even when the alias is unchanged.
async fn relay(server: &NamedServer, owner: bool) -> Result<(), ClientError> {
    use std::io::{IsTerminal, Read};
    use tokio::io::AsyncWriteExt;
    if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() {
        return Err("SSH pipes required".into());
    }
    let client = timeout(Duration::from_secs(10), local_client(server, owner)).await??;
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
    let mut output = crate::client::Output::new(std::io::stdout());
    tokio::select! {
        result = async {
            use tokio::io::AsyncReadExt;
            let mut buffer = vec![0; 16384];
            loop {
                let n = reader.read(&mut buffer).await?;
                if n == 0 { return Ok::<(), std::io::Error>(()); }
                output.write(buffer[..n].to_vec()).await?;
            }
        } => result?,
        result = async {
            while let Some(bytes) = rx.recv().await {
                if let Err(error) = writer.write_all(&bytes).await {
                    // A final response may still be buffered after daemon
                    // shutdown. Allow it to drain while watching for SSH EOF.
                    let _ = timeout(Duration::from_secs(2), async {
                        while rx.recv().await.is_some() {}
                    }).await;
                    return Err(error);
                }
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
        if matches!(action, Action::Relay { .. } | Action::RelayOwner { .. }) {
            return Err("local operation required".into());
        }
        let target = named_target(profile, alias)?;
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
        Action::List { json } => {
            let entries = NamedServer::inventory()?;
            if json {
                println!("{}", serde_json::to_string(&entries)?);
            } else {
                for entry in entries {
                    let status = if entry.running { "running" } else { "stopped" };
                    println!(
                        "{}\t{status}\t{}\t{:?}",
                        entry.name, entry.machine, entry.state_path
                    );
                }
            }
        }
        Action::Delete {
            name,
            machine,
            confirm,
        } => {
            let server = NamedServer::new(&name)?;
            match (machine, confirm) {
                (Some(machine), Some(digest)) => {
                    server.delete_stopped(&machine, &digest)?;
                    println!("{name} deleted");
                }
                (None, None) => {
                    let preview = server.preview()?;
                    if preview.running {
                        return Err("stop the server before deleting it".into());
                    }
                    println!(
                        "Stopped server {name} on machine {}\nState {:?} and named credentials will be removed.\nRepeat with --machine {} --confirm {}",
                        preview.machine, preview.state_path, preview.machine, preview.digest
                    );
                }
                _ => return Err("supply both --machine and --confirm".into()),
            }
        }
        Action::Create { name } => create(&NamedServer::new(&name)?).await?,
        Action::Stop { name } => stop(&NamedServer::new(&name)?).await?,
        Action::Connect { name } => {
            let version = ping(&NamedServer::new(&name)?).await?;
            println!("{name} daedalusd v{version}");
        }
        Action::ProvisionOwner { name } => {
            NamedServer::new(&name)?.provision_owner(false)?;
            println!("Owner credential provisioned for {name}");
        }
        Action::RotateOwner { name } => {
            NamedServer::new(&name)?.provision_owner(true)?;
            println!("Owner credential rotated for {name}");
        }
        Action::Relay { name } => relay(&NamedServer::new(&name)?, false).await?,
        Action::RelayOwner { name } => relay(&NamedServer::new(&name)?, true).await?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_file_platform_remote_uses_only_validated_names_and_fixed_verbs() {
        let target = SshTarget::parse("ssh://user@box:2222").unwrap();
        for (verb, action) in [
            (
                "provision-owner",
                Action::ProvisionOwner {
                    name: "blue".into(),
                },
            ),
            (
                "rotate-owner",
                Action::RotateOwner {
                    name: "blue".into(),
                },
            ),
            (
                "relay-owner",
                Action::RelayOwner {
                    name: "blue".into(),
                },
            ),
        ] {
            let cmd = remote_command(&target, &action).unwrap();
            let args = cmd
                .as_std()
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.contains(&"StrictHostKeyChecking=yes"));
            assert!(args.ends_with(&["daedalus-ctl", "server", verb, "blue"]));
        }
        assert!(
            remote_command(
                &target,
                &Action::RelayOwner {
                    name: "blue; id".into()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn stopped_server_delete_only_forwards_reviewed_shell_safe_values() {
        let target = SshTarget::parse("ssh://user@box:2222").unwrap();
        let action = |digest: String| Action::Delete {
            name: "blue".into(),
            machine: Some("a".repeat(64)),
            confirm: Some(digest),
        };
        assert!(remote_command(&target, &action("a".repeat(60) + "; id")).is_err());
        let command = remote_command(&target, &action("b".repeat(64))).unwrap();
        let args = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.ends_with(&[
            "server",
            "delete",
            "blue",
            "--machine",
            &"a".repeat(64),
            "--confirm",
            &"b".repeat(64)
        ]));
    }

    #[test]
    fn stopped_server_delete_rejects_disabled_hosts_and_gateway_forwards() {
        use daedalus_proto::hosts::{HostBook, HostEdit};
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("config.toml");
        let book = HostBook::edit(
            &profile,
            HostEdit::Add {
                name: "lab".into(),
                endpoint: "ssh://box".into(),
                token_env: None,
            },
        )
        .unwrap();
        assert!(named_target(&profile, "lab").is_ok());
        HostBook::edit(
            &profile,
            HostEdit::Enable {
                id: book.hosts[0].id,
                enabled: false,
            },
        )
        .unwrap();
        assert!(named_target(&profile, "lab").is_err());
        let target = SshTarget::parse("ssh://gateway?tcp=destination:7777").unwrap();
        assert!(SshTarget::parse("ssh://gateway?tcp=/destination:7777").is_err());
        for action in [
            Action::List { json: true },
            Action::Delete {
                name: "blue".into(),
                machine: Some("a".repeat(64)),
                confirm: Some("b".repeat(64)),
            },
        ] {
            assert!(remote_command(&target, &action).is_err());
            for endpoint in [
                "ssh://box",
                "ssh://box/tmp/daemon.sock",
                "ssh://box?tcp=127.0.0.1:7777",
                "ssh://box?tcp=localhost:8888",
            ] {
                assert!(remote_command(&SshTarget::parse(endpoint).unwrap(), &action).is_ok());
            }
        }
    }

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
