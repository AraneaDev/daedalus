//! A single console owns authentication. Anonymous child pipes are private
//! to this process, so no local TCP listener, socket path or script is needed.
use super::{
    Arc, CANCELLED, CHANGED, Command, Duration, MANUAL, Path, SavedHost, SshTarget, Stdio, Uuid,
    Weak, isolated, login_command, ssh_package,
};
use base64::prelude::*;
use daedalus_proto::hosts::{HostDiagnostic, diagnose_stream};
use std::sync::Mutex;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Child,
    runtime::Runtime,
};

const UNAVAILABLE: &str = "Check the host key and credentials in the system console. This setup needs Python 3 and bash on the destination. Sign in and install manually if unavailable.";

pub(super) fn terminal(host: &SavedHost, _socket: &Path) -> Result<Command, String> {
    login_command(&host.endpoint).ok_or(CHANGED)?;
    let target = SshTarget::parse(&host.endpoint)?;
    if !target.forwards_to_ssh_host() {
        return Err(ssh_package::GATEWAY.into());
    }
    #[cfg(windows)]
    let system = {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut path = [0u16; 32768];
        // SAFETY: path is a writable buffer of exactly the supplied UTF-16 capacity.
        let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
        if len == 0 || len >= path.len() {
            return Err(MANUAL.into());
        }
        OsString::from_wide(&path[..len])
    };
    #[cfg(not(windows))]
    let system = "/fixture";
    let program = Path::new(&system).join(r"OpenSSH\ssh.exe");
    let mut command = Command::new(program);
    isolated(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE);
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).args([
        "-T",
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
        "-o",
        "ControlPath=none",
    ]);
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    command
        .arg("--")
        .arg(target.display_label())
        .arg(remote_command());
    Ok(command)
}

fn remote_command() -> String {
    let code = BASE64_STANDARD.encode(include_bytes!("relay.py"));
    format!(r#"python3 -I -u -c 'import base64;exec(base64.b64decode("{code}"))'"#)
}

type LiveSession = (Child, Runtime);

#[derive(Default, Clone)]
pub(super) struct Connection(Arc<Mutex<Option<LiveSession>>>);

enum Operation<'a> {
    Login,
    Probe(&'a str, Option<&'a str>),
    Package(Option<&'a str>, &'a str),
}

#[cfg(windows)]
impl super::Worker {
    pub(super) fn wait(&self, command: Command) -> Result<(), String> {
        self.connection.start(&self.nonce, command)
    }

    pub(super) fn probe(&self, token: Option<String>) -> Result<String, String> {
        let target = SshTarget::parse(&self.host.endpoint)?;
        self.connection.exchange(
            &self.nonce,
            Operation::Probe(&target.remote_forward_spec(), token.as_deref()),
        )
    }
}

impl Connection {
    fn start(&self, nonce: &Weak<Uuid>, cmd: Command) -> Result<(), String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| MANUAL)?;
        {
            let mut slot = self.0.lock().map_err(|_| CANCELLED)?;
            if slot.is_some() || nonce.strong_count() == 0 {
                return Err(CANCELLED.into());
            }
            let child = rt
                .block_on(async {
                    tokio::process::Command::from(cmd)
                        .kill_on_drop(true)
                        .spawn()
                })
                .map_err(|_| MANUAL)?;
            *slot = Some((child, rt));
        }
        self.exchange(nonce, Operation::Login).map(|_| ())
    }

    pub(super) fn package(
        &self,
        nonce: &Weak<Uuid>,
        proposal: Option<&str>,
    ) -> Result<String, String> {
        self.exchange(nonce, Operation::Package(proposal, &ssh_package::script()))
    }

    fn exchange(&self, nonce: &Weak<Uuid>, operation: Operation<'_>) -> Result<String, String> {
        let mut slot = self.0.lock().map_err(|_| CANCELLED)?;
        let (child, rt) = slot.as_mut().ok_or(CANCELLED)?;
        let limit = match operation {
            Operation::Login => 180,
            Operation::Probe(..) => 6,
            Operation::Package(None, _) => 110,
            Operation::Package(Some(_), _) => 300,
        };
        let result = rt.block_on(async {
            let cancelled = async {
                while nonce.strong_count() > 0 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            tokio::select! {
                biased;
                _ = cancelled => Err(CANCELLED.into()),
                _ = tokio::time::sleep(Duration::from_secs(limit)) => Err(CANCELLED.into()),
                result = exchange(child,operation) => result,
            }
        });
        if result.is_err() {
            slot.take();
        }
        result?
    }
}

// A daemon status (including a missing daemon) is a complete reply. Any
// transport failure instead destroys the connection and the pending review.
async fn exchange(
    child: &mut Child,
    operation: Operation<'_>,
) -> Result<Result<String, String>, String> {
    let input = child.stdin.as_mut().ok_or(CANCELLED)?;
    let output = child.stdout.as_mut().ok_or(CANCELLED)?;
    let io = |_| CANCELLED;
    match operation {
        Operation::Login => {
            let mut greeting = [0; 6];
            output
                .read_exact(&mut greeting)
                .await
                .map_err(|_| UNAVAILABLE)?;
            if &greeting != b"ready\n" {
                return Err(UNAVAILABLE.into());
            }
            Ok(Ok(String::new()))
        }
        Operation::Probe(destination, token) => {
            send(input, &destination).await?;
            match output.read_u8().await.map_err(io)? {
                b'N' => return Ok(Err(HostDiagnostic::MissingDaemon.to_string())),
                b'Y' => {}
                _ => return Err(CANCELLED.into()),
            }
            let status = diagnose_stream(output, &mut *input, token).await;
            input.write_u32(0).await.map_err(io)?;
            Ok(status.map(|peer| peer.version).map_err(|e| e.to_string()))
        }
        Operation::Package(proposal, script) => {
            ssh_package::validate_release()?;
            let mut args = vec![ssh_package::VERSION];
            if let Some(package) = proposal {
                args.extend(ssh_package::fields(package)?);
            }
            send(input, &(args, script)).await?;
            let status = output.read_u8().await.map_err(io)?;
            let len = output.read_u16().await.map_err(io)?;
            if len >= 512 {
                return Err(CANCELLED.into());
            }
            let mut bytes = vec![0; len.into()];
            output.read_exact(&mut bytes).await.map_err(io)?;
            Ok(ssh_package::response(
                Some(status.into()),
                bytes,
                proposal.is_some(),
            ))
        }
    }
}

async fn send(
    input: &mut tokio::process::ChildStdin,
    value: &impl serde::Serialize,
) -> Result<(), String> {
    let mut line = serde_json::to_vec(value).map_err(|_| CHANGED)?;
    if line.len() >= 16384 {
        return Err(MANUAL.into());
    }
    line.push(b'\n');
    input.write_all(&line).await.map_err(|_| CANCELLED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_login_reprobe_platform_console_uses_only_validated_arguments() {
        let host = SavedHost {
            id: Uuid::new_v4(),
            name: "build".into(),
            endpoint: "ssh://dev@build:2222/socket".into(),
            enabled: true,
            token_env: None,
        };
        let cmd = terminal(&host, Path::new("")).unwrap();
        let args = cmd
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.contains(&"StrictHostKeyChecking=ask"));
        assert!(args.contains(&"ControlPath=none"));
        assert!(args.ends_with(&["-p", "2222", "--", "dev@build", &remote_command()]));
        assert!(
            cmd.get_envs()
                .any(|(key, value)| key == "DAEDALUS_AUTH_TOKEN" && value.is_none())
        );
    }

    #[cfg(target_os = "linux")]
    fn fixture() -> Command {
        let mut command = Command::new("/bin/sh");
        isolated(&mut command);
        command
            .arg("-c")
            .arg(format!("exec {}", remote_command()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        command
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ssh_login_reprobe_platform_single_connection_runs_only_an_approved_package() {
        use daedalus_proto::{
            ClientMessage, PongInfo, Request, ResponsePayload, ServerMessage, read_frame,
            write_frame,
        };
        let root = tempfile::tempdir().unwrap();
        let endpoint = root.path().join("daemon");
        let listener = std::os::unix::net::UnixListener::bind(&endpoint).unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
                    let (mut client, _) =
                        tokio::time::timeout(Duration::from_secs(8), listener.accept())
                            .await
                            .unwrap()
                            .unwrap();
                    for expected in [
                        ClientMessage::Authenticate {
                            token: "fixture-token".into(),
                        },
                        ClientMessage::Ping,
                    ] {
                        let req: Request = read_frame(&mut client).await.unwrap().unwrap();
                        assert_eq!(req.payload, expected);
                        let result = if expected == ClientMessage::Ping {
                            ResponsePayload::Pong(PongInfo {
                                version: "1.2.3".into(),
                                ..Default::default()
                            })
                        } else {
                            ResponsePayload::Ok
                        };
                        write_frame(
                            &mut client,
                            &ServerMessage::Response {
                                id: req.id,
                                result: Ok(result),
                            },
                        )
                        .await
                        .unwrap();
                    }
                });
        });
        let owner = Arc::new(Uuid::new_v4());
        let nonce = Arc::downgrade(&owner);
        let connection = Connection::default();
        let mut cmd = fixture();
        cmd.current_dir(root.path());
        connection.start(&nonce, cmd).unwrap();
        assert_eq!(
            connection
                .exchange(
                    &nonce,
                    Operation::Probe(endpoint.to_str().unwrap(), Some("fixture-token"))
                )
                .unwrap(),
            "1.2.3"
        );
        server.join().unwrap();
        let proposal = format!("absent amd64 {} {}", "a".repeat(64), "b".repeat(64));
        let check = format!("test $# = 1 || exit 22; echo {proposal}");
        let review = connection
            .exchange(&nonce, Operation::Package(None, &check))
            .unwrap();
        assert_eq!(proposal, review);
        assert!(!root.path().join("installed").exists());
        let install = "test $# = 5 || exit 22; touch installed; echo installed";
        assert_eq!(
            connection
                .exchange(&nonce, Operation::Package(Some(&review), install))
                .unwrap(),
            "installed"
        );
        assert!(root.path().join("installed").exists());
        assert_eq!(
            connection
                .exchange(&nonce, Operation::Probe("/missing", None))
                .unwrap_err(),
            HostDiagnostic::MissingDaemon.to_string()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ssh_login_reprobe_platform_closed_or_cancelled_console_cannot_install() {
        let owner = Arc::new(Uuid::new_v4());
        let nonce = Arc::downgrade(&owner);
        let connection = Connection::default();
        let mut rejected = Command::new("/bin/sh");
        isolated(&mut rejected);
        rejected
            .args(["-c", "echo 'password: fixture code: 123456' >&2; exit 255"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        assert_eq!(connection.start(&nonce, rejected).unwrap_err(), UNAVAILABLE);
        assert!(
            connection
                .start(&nonce, Command::new("/missing-terminal"))
                .is_err()
        );
        connection.start(&nonce, fixture()).unwrap();
        assert_eq!(
            connection
                .exchange(&nonce, Operation::Probe("/missing", None))
                .unwrap_err(),
            HostDiagnostic::MissingDaemon.to_string()
        );
        let expected = format!("absent amd64 {} {}", "a".repeat(64), "b".repeat(64));
        let proposal = connection
            .exchange(
                &nonce,
                Operation::Package(None, &format!("echo {expected}")),
            )
            .unwrap();
        assert_eq!(proposal, expected);
        connection
            .0
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .0
            .start_kill()
            .unwrap();
        assert_eq!(
            connection.package(&nonce, Some(&proposal)).unwrap_err(),
            CANCELLED
        );
        connection.start(&nonce, fixture()).unwrap();
        drop(owner);
        assert_eq!(
            connection.package(&nonce, Some(&proposal)).unwrap_err(),
            CANCELLED
        );
    }
}
