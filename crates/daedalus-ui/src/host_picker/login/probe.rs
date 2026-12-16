//! Forward just the selected daemon through the authenticated control socket.
//! OpenSSH -O cannot fall back to a second SSH connection.
use super::{Command, SshTarget, Uuid, Worker, isolated};
use daedalus_proto::hosts::{MachineEndpoint, diagnose_host};
use std::path::Path;

impl Worker {
    fn control(&self, action: &str, endpoint: &Path) -> Result<Command, String> {
        let target = SshTarget::parse(&self.host.endpoint)?;
        let remote = target.remote_forward_spec();
        if remote.starts_with('/') && remote.contains([':', '\\']) {
            return Err("Cannot safely forward this socket name. Test it manually.".into());
        }
        let mut ssh = Command::new("/usr/bin/ssh");
        isolated(&mut ssh);
        ssh.args(["-F", "/dev/null", "-S"])
            .arg(&self.socket)
            .args(["-O", action, "-L"])
            .arg(format!("{}:{remote}", endpoint.display()))
            .arg("--")
            .arg(target.display_label());
        Ok(ssh)
    }

    pub(super) fn probe(&self, token: Option<String>) -> Result<String, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Cannot start daemon check.")?;
        rt.block_on(self.probe_with(token, |cmd| async move {
            let mut ssh = tokio::process::Command::from(cmd);
            ssh.kill_on_drop(true);
            matches!(tokio::time::timeout(std::time::Duration::from_secs(5), ssh.status()).await, Ok(Ok(status)) if status.success())
        }))
    }

    async fn probe_with<F: Future<Output = bool>>(
        &self,
        token: Option<String>,
        mut execute: impl FnMut(Command) -> F,
    ) -> Result<String, String> {
        self.binding(&self.host)?;
        let endpoint = self.socket.with_file_name(Uuid::new_v4().to_string());
        let cancel = self.control("cancel", &endpoint)?;
        if !execute(self.control("forward", &endpoint)?).await {
            return Err(
                "Cannot forward the selected daemon. Check SSH forwarding and sign in again."
                    .into(),
            );
        }
        let host = MachineEndpoint {
            id: self.host.id,
            endpoint,
            token,
        };
        let result = diagnose_host(&host)
            .await
            .map(|peer| peer.version)
            .map_err(|e| e.to_string());
        execute(cancel).await;
        result
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::{SavedHost, Session};
    use super::*;
    use daedalus_proto::{
        ClientMessage, PongInfo, ProtoError, Request, ResponsePayload, ServerMessage, read_frame,
        write_frame,
    };

    #[tokio::test]
    async fn ssh_login_reprobe_uses_private_master_for_the_selected_daemon() {
        for (remote, outcome) in [
            ("/run/daedalus/selected.sock", "1.2.3"),
            ("?tcp=127.0.0.1:8787", "Authentication"),
            ("/run/old.sock", "Incompatible"),
        ] {
            let host = SavedHost {
                id: Uuid::new_v4(),
                name: "build".into(),
                enabled: true,
                endpoint: format!("ssh://dev@build:2222{remote}"),
                token_env: None,
            };
            let session = Session::new(&host).unwrap();
            let worker = session.worker();
            let mut actions = Vec::new();
            let mut server = None;
            let response = worker
                .probe_with(Some("fixture-token".into()), |cmd| {
                    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
                    assert_eq!(
                        &args[..5],
                        &[
                            "-F",
                            "/dev/null",
                            "-S",
                            worker.socket.to_str().unwrap(),
                            "-O"
                        ]
                    );
                    assert_eq!(&args[8..], &["--", "dev@build"]);
                    assert_eq!(args[6], "-L");
                    let (local, destination) = args[7].split_once(':').unwrap();
                    assert_eq!(destination, remote.trim_start_matches("?tcp="));
                    assert_eq!(Path::new(local).parent(), worker.socket.parent());
                    actions.push(args[5].to_owned());
                    if args[5] == "forward" {
                        let listener = tokio::net::UnixListener::bind(local).unwrap();
                        server = Some(tokio::spawn(async move {
                            let (mut stream, _) = listener.accept().await.unwrap();
                            let auth: Request = read_frame(&mut stream).await.unwrap().unwrap();
                            assert_eq!(
                                auth.payload,
                                ClientMessage::Authenticate {
                                    token: "fixture-token".into()
                                }
                            );
                            let rejected = outcome == "Authentication";
                            let result = if rejected {
                                Err(ProtoError::Unauthorized("fixture-token".into()))
                            } else {
                                Ok(ResponsePayload::Ok)
                            };
                            write_frame(
                                &mut stream,
                                &ServerMessage::Response {
                                    id: auth.id,
                                    result,
                                },
                            )
                            .await
                            .unwrap();
                            if !rejected {
                                let ping: Request = read_frame(&mut stream).await.unwrap().unwrap();
                                assert_eq!(ping.payload, ClientMessage::Ping);
                                let info = PongInfo {
                                    version: "1.2.3".into(),
                                    action_api_version: (outcome == "Incompatible").then_some(99),
                                    ..Default::default()
                                };
                                write_frame(
                                    &mut stream,
                                    &ServerMessage::Response {
                                        id: ping.id,
                                        result: Ok(ResponsePayload::Pong(info)),
                                    },
                                )
                                .await
                                .unwrap();
                            }
                        }));
                    }
                    std::future::ready(true)
                })
                .await;
            server.unwrap().await.unwrap();
            assert_eq!(actions, ["forward", "cancel"]);
            if outcome == "1.2.3" {
                assert_eq!(response.unwrap(), outcome);
            } else {
                let message = response.unwrap_err();
                assert!(message.contains(outcome));
                assert!(!message.contains("fixture-token"));
            }
        }
    }
}
