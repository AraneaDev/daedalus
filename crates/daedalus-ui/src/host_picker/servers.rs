use super::{AppEvent, Choice, DaedalusApp, MachinePicker, SavedHost, SessionAction, Uuid, row};
use daedalus_proto::{NamedServer, NamedServerPreview as Preview, remote::SshTarget};
use std::process::Stdio;
use tokio::io::AsyncReadExt;

pub(crate) struct Reply {
    ticket: Uuid,
    host: Option<SavedHost>,
    deleting: bool,
    result: Result<Vec<Preview>, String>,
}

fn validate(server: &Preview) -> Result<(), String> {
    let digest = |v: &str| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit());
    NamedServer::new(&server.name).map_err(|_| "Invalid server name")?;
    if !digest(&server.machine)
        || (!server.running && !digest(&server.digest))
        || server.state_path.is_empty()
        || server.state_path.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err("Invalid server details. Refresh the list.".into());
    }
    Ok(())
}

fn stopped(server: &Preview) -> Result<(), String> {
    validate(server)?;
    if server.running {
        return Err("Stop the server before deleting it.".into());
    }
    Ok(())
}

fn direct_target(endpoint: &str) -> Result<SshTarget, String> {
    let target = SshTarget::parse(endpoint)?;
    if !target.forwards_to_ssh_host() {
        return Err("Manage named servers on the destination machine directly.".into());
    }
    Ok(target)
}

fn run(host: Option<&SavedHost>, delete: Option<&Preview>) -> Result<Vec<Preview>, String> {
    if let Some(server) = delete {
        stopped(server)?;
    }
    let Some(host) = host else {
        if let Some(server) = delete {
            NamedServer::new(&server.name)
                .map_err(|_| "Invalid server name")?
                .delete_stopped(&server.machine, &server.digest)
                .map_err(|e| e.to_string())?;
            return Ok(vec![]);
        }
        return NamedServer::inventory().map_err(|e| e.to_string());
    };
    let target = direct_target(&host.endpoint)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(40), async {
            let mut cmd = tokio::process::Command::new("ssh");
            daedalus_proto::hosts::scrub_credentials(cmd.as_std_mut());
            cmd.args([
                "-T",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "BatchMode=yes",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "ConnectTimeout=10",
            ]);
            if let Some(port) = target.port {
                cmd.arg("-p").arg(port.to_string());
            }
            cmd.arg("--")
                .arg(target.display_label())
                .args(["daedalus-ctl", "server"]);
            if let Some(s) = delete {
                // SSH joins the command. Only validated single-word fields cross this boundary.
                cmd.args([
                    "delete",
                    &s.name,
                    "--machine",
                    &s.machine,
                    "--confirm",
                    &s.digest,
                ]);
            } else {
                cmd.args(["list", "--json"]);
            }
            let mut child = cmd
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|_| "Could not start SSH.")?;
            let mut bytes = Vec::new();
            const MAX: u64 = 1024 * 1024;
            child
                .stdout
                .take()
                .ok_or("Missing SSH output")?
                .take(MAX + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| "Could not read the SSH response.")?;
            if bytes.len() as u64 > MAX || !child.wait().await.is_ok_and(|s| s.success()) {
                return Err(
                    "Server command failed. Check the SSH installation and refresh the list."
                        .into(),
                );
            }
            if delete.is_some() {
                return Ok(vec![]);
            }
            serde_json::from_slice::<Vec<Preview>>(&bytes)
                .map_err(|_| "The SSH host did not return a named server list.".into())
        })
        .await
        .map_err(|_| "SSH timed out. Refresh the server list before retrying.")?
    })
}

impl DaedalusApp {
    fn check_server_host(&self, host: Option<&SavedHost>) -> Result<(), String> {
        if let Some(host) = host
            && self.machines.package_host(host.id)? != *host
        {
            return Err("Saved machine changed. Refresh named servers.".into());
        }
        Ok(())
    }

    pub(super) fn start_servers(
        &mut self,
        host: Option<SavedHost>,
        delete: Option<Preview>,
    ) -> Result<(), String> {
        if self.machines.servers_busy {
            return Err("A server request is still in progress.".into());
        }
        self.check_server_host(host.as_ref())?;
        let proxy = self.proxy.clone().ok_or("Desktop event loop unavailable")?;
        let ticket = Uuid::new_v4();
        let deleting = delete.is_some();
        std::thread::Builder::new()
            .name("named-servers".into())
            .spawn(move || {
                let result = run(host.as_ref(), delete.as_ref());
                let _ = proxy.send_event(AppEvent::Servers(Reply {
                    ticket,
                    host,
                    deleting,
                    result,
                }));
            })
            .map_err(|_| "Cannot start named server worker")?;
        self.machines.servers_busy = true;
        if deleting {
            self.show_toast("Deleting reviewed server state…", false);
        } else {
            self.show_machine_picker(MachinePicker {
                title: "Checking named servers",
                hint: "Reading machine and session state",
                search: false,
                choices: vec![row(Choice::CancelServers(ticket), "Cancel")],
            });
        }
        Ok(())
    }

    pub(crate) fn servers_finished(&mut self, reply: Reply) {
        self.machines.servers_busy = false;
        if !reply.deleting {
            if !matches!(self.state.action_palette.machine_picker.as_ref().and_then(|p|p.choices.first()),Some(SessionAction::Machine{choice:Choice::CancelServers(ticket),..}) if *ticket==reply.ticket)
            {
                return;
            }
            self.state.action_palette.close();
        }
        let result = reply.result.and_then(|rows| {
            self.check_server_host(reply.host.as_ref())?;
            if reply.deleting {
                self.show_toast("Stopped server state deleted.", false);
                return Ok(());
            }
            let mut choices = vec![row(Choice::Refresh, "Back to Machines")];
            for server in rows {
                validate(&server)?;
                let status = if server.running {
                    "Running"
                } else {
                    "Stopped · Review deletion"
                };
                let label = format!("{} · {status} · {}", server.name, server.state_path);
                let choice = if server.running {
                    Choice::Refresh
                } else {
                    Choice::ReviewServer(reply.host.clone(), Box::new(server))
                };
                choices.push(row(choice, label));
            }
            self.show_machine_picker(MachinePicker {
                title: "Named servers",
                hint: if choices.len() == 1 {
                    "No named servers found"
                } else {
                    "Only stopped servers can be deleted"
                },
                search: true,
                choices,
            });
            Ok::<(), String>(())
        });
        if let Err(message) = result {
            self.show_toast(message, true);
        }
        self.request_redraw();
    }

    pub(super) fn review_server(
        &mut self,
        host: Option<SavedHost>,
        server: Preview,
    ) -> Result<(), String> {
        stopped(&server)?;
        self.check_server_host(host.as_ref())?;
        let machine = host
            .as_ref()
            .map_or("This computer", |h| h.endpoint.as_str());
        let mut choices = vec![
            row(Choice::Refresh, "Cancel"),
            row(Choice::Refresh, format!("Machine · {machine}")),
            row(Choice::Refresh, format!("Server · {}", server.name)),
        ];
        for field in [&server.machine, &server.state_path] {
            for part in field.chars().collect::<Vec<_>>().chunks(36) {
                choices.push(row(Choice::Refresh, part.iter().collect::<String>()));
            }
        }
        choices.push(row(
            Choice::DeleteServer(host, Box::new(server)),
            "Delete server state and credentials",
        ));
        self.show_machine_picker(MachinePicker {
            title: "Delete stopped server?",
            hint: "Checkout files will stay in place",
            search: false,
            choices,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_server_delete_validates_remote_review_words() {
        assert!(direct_target("ssh://gateway?tcp=destination:7777").is_err());
        assert!(direct_target("ssh://gateway?tcp=127.0.0.1:7777").is_ok());
        let mut s = Preview {
            name: "test".into(),
            running: false,
            machine: "a".repeat(64),
            digest: "b".repeat(64),
            state_path: "/home/user folder".into(),
        };
        assert!(stopped(&s).is_ok());
        s.running = true;
        assert!(stopped(&s).is_err());
        s.running = false;
        s.digest.replace_range(0..1, " ");
        assert!(stopped(&s).is_err());
        s.digest = "b".repeat(64);
        s.name = "bad name".into();
        assert!(stopped(&s).is_err());
    }
}

#[cfg(test)]
mod controller_tests;
