//! Snapshot the catalog when the palette opens. A monitor update must never
//! move a different host under a pending Enter or accessibility activation.
mod launchers;
pub(super) mod login;
pub(super) mod servers;
use super::{AppEvent, DaedalusApp, host_runtime::MachineRow, ssh_package};
use daedalus_proto::{
    AgentState, PaneStatus,
    hosts::{HostEdit, SavedHost},
    types::{ProgramState, ProgramStatus},
};
use daedalus_ui::state::{
    MachineChoice as Choice, MachinePicker, SessionAction, inbox::InboxStatus,
};
use uuid::Uuid;

fn row(choice: Choice, label: impl Into<String>) -> SessionAction {
    SessionAction::Machine {
        choice,
        label: label.into(),
    }
}

pub(super) fn machine_choices(hosts: Vec<MachineRow>) -> Vec<SessionAction> {
    let mut priority = Vec::new();
    let mut machines = Vec::new();
    let mut workspaces = Vec::new();
    let mut edits = Vec::new();
    for host in hosts {
        let MachineRow {
            id,
            name,
            connection,
            enabled,
            active,
            primary,
            temporary,
            endpoint,
            error,
            ..
        } = host;
        let open = |workspace, pane| Choice::Open {
            id,
            connection,
            workspace,
            pane,
        };
        let status = if !enabled {
            "Review before connecting"
        } else if let Some(error) = &error {
            error
        } else if temporary && host.open_generation.is_none() {
            "Open transport"
        } else if connection.is_none() {
            "Connecting"
        } else {
            "Connected"
        };
        let current = if active { " · Current" } else { "" };
        machines.push(row(
            if enabled
                && !active
                && !primary
                && !temporary
                && connection.is_none()
                && host.open_generation.is_none()
            {
                Choice::Test(id)
            } else if enabled {
                open(None, None)
            } else {
                Choice::Review { id, enabled: true }
            },
            format!("{name}{current} · {status} · {endpoint}"),
        ));
        if !primary && let Some(generation) = host.open_generation {
            edits.push(row(
                Choice::Close(id, generation),
                format!("Close connection · {name}"),
            ));
        }
        if !primary && !temporary {
            if enabled {
                edits.push(row(
                    Choice::Test(id),
                    format!("Test connection · Refresh SSH credentials · {name}"),
                ));
                edits.push(row(
                    Choice::Servers(Some(id)),
                    format!("Named servers · {name}"),
                ));
                edits.push(row(
                    Choice::Login(id),
                    format!("Sign in with system SSH and check installation · {name}"),
                ));
                edits.push(row(
                    Choice::Maintenance(id),
                    format!("Review SSH install or upgrade · {name}"),
                ));
                if !active {
                    edits.push(row(
                        Choice::TokenVariable(id),
                        format!("Change token variable · {name}"),
                    ));
                }
                if let Some(command) = daedalus_proto::hosts::login_command(&endpoint) {
                    edits.push(row(
                        Choice::Test(id),
                        format!("Sign in manually with {command} · Enter to retest {name}"),
                    ));
                }
            }
            edits.push(row(Choice::Rename(id), format!("Rename · {name}")));
            if !active {
                let action = if enabled { "Disable" } else { "Enable" };
                edits.push(row(
                    Choice::Review {
                        id,
                        enabled: !enabled,
                    },
                    format!("{action} monitoring · {name}"),
                ));
                edits.push(row(Choice::Remove(id), format!("Remove · {name}")));
            }
        }
        if connection.is_none() || !enabled {
            continue;
        }
        for workspace in host.workspaces {
            let path = format!("{name} / {}", workspace.name);
            workspaces.push(row(
                open(Some(workspace.id), None),
                format!("{path} · Workspace {}", workspace.id.short()),
            ));
            for pane in workspace.panes {
                let status = InboxStatus::from_summary(&pane);
                let attention = status.is_some_and(|s| {
                    s.waiting()
                        || matches!(
                            s,
                            InboxStatus::Agent(AgentState::Error)
                                | InboxStatus::Report(ProgramStatus {
                                    state: ProgramState::Done | ProgramState::Error,
                                    ..
                                })
                        )
                });
                let status = status
                    .map(InboxStatus::header_label)
                    .unwrap_or(match pane.status {
                        PaneStatus::Exited { .. } => "Exited",
                        _ => "Terminal",
                    });
                let pin = if pane.pinned { "Pinned · " } else { "" };
                let title = pane.session_name.unwrap_or_else(|| pane.role.to_string());
                let item = row(
                    open(Some(workspace.id), Some(pane.id)),
                    format!("{pin}{status} · {path} / {title}"),
                );
                if pane.pinned || attention {
                    priority.push(item);
                } else {
                    workspaces.push(item);
                }
            }
        }
    }
    priority.extend(machines);
    priority.extend([
        row(Choice::Add, "Add SSH machine"),
        row(Choice::Import, "Import ~/.ssh/config · monitoring off"),
        row(Choice::Refresh, "Refresh machines"),
    ]);
    priority.extend(workspaces);
    priority.extend(edits);
    priority
}

impl DaedalusApp {
    pub(super) fn open_machines(&mut self) {
        self.reload_machines();
        let mut choices = machine_choices(self.machine_rows());
        self.append_launcher_choices(&mut choices);
        choices.push(row(Choice::Servers(None), "Named servers · This computer"));
        self.show_machine_picker(MachinePicker {
            title: "Machines",
            hint: "Search machines, workspaces, pane IDs or actions",
            search: true,
            choices,
        });
    }

    fn show_machine_picker(&mut self, picker: MachinePicker) {
        self.open_session_choices(picker.choices.clone());
        self.state.action_palette.machine_picker = Some(picker);
    }

    fn machine_field(
        &mut self,
        title: &'static str,
        hint: &'static str,
        choice: Choice,
        action: impl Into<String>,
    ) {
        self.show_machine_picker(MachinePicker {
            title,
            hint,
            search: false,
            choices: vec![row(choice, action)],
        });
    }

    pub(super) fn confirm_machine(&mut self, selected: usize) {
        let palette = &mut self.state.action_palette;
        let Some(SessionAction::Machine { choice, .. }) = palette
            .session_actions
            .as_ref()
            .and_then(|rows| rows.get(selected))
        else {
            return;
        };
        if let Some(error) = palette.machine_input_error() {
            self.show_toast(error, true);
            self.request_redraw();
            return;
        }
        let choice = choice.clone();
        let value = palette.query.trim().to_owned();
        palette.close();
        if self.reload_machines() && !matches!(choice, Choice::Refresh) {
            self.show_toast("Machines changed. Reopen Machines and choose again.", true);
        } else if let Err(message) = self.run_machine_choice(choice, value) {
            self.show_toast(message, true);
        }
        self.request_redraw();
    }

    fn run_machine_choice(&mut self, choice: Choice, value: String) -> Result<(), String> {
        match choice {
            Choice::Close(id, generation) => self.close_machine(id, generation)?,
            Choice::Refresh => self.open_machines(),
            Choice::Open {
                id,
                connection,
                workspace,
                pane,
            } => self.choose_machine(id, connection, workspace, pane),
            Choice::Launcher(action) => self.run_launcher(*action, value)?,
            Choice::Servers(id) => self.start_servers(
                id.map(|id| self.machines.package_host(id)).transpose()?,
                None,
            )?,
            Choice::ReviewServer(id, server) => self.review_server(id, *server)?,
            Choice::DeleteServer(id, server) => self.start_servers(id, Some(*server))?,
            Choice::Login(id) => {
                let host = self.machines.package_host(id)?;
                self.show_machine_picker(MachinePicker {
                    title: "Review SSH sign-in",
                    hint: "Enter secrets only in the system terminal. Installation needs a separate review.",
                    search: false,
                    choices: vec![
                        row(Choice::Refresh,"Cancel"),
                        row(Choice::ConfirmLogin(host.clone()),format!("Sign in and check installation · {} · {}", host.name,host.endpoint)),
                    ]
                });
            }
            Choice::ConfirmLogin(_) | Choice::Maintenance(_) => {
                let (id, interactive) = match &choice {
                    Choice::ConfirmLogin(approved) => {
                        if self.machines.package_host(approved.id)? != *approved {
                            return Err("Machine changed. Review sign-in again.".into());
                        }
                        (approved.id, true)
                    }
                    Choice::Maintenance(id) => (*id, false),
                    _ => unreachable!(),
                };
                let host = self.machines.package_host(id)?;
                let ticket = self.start_package(host, None, interactive)?;
                self.show_machine_picker(MachinePicker {
                    title: "Checking SSH package",
                    hint: if interactive {
                        "Complete SSH sign-in in the system terminal within 180 seconds. Installation needs separate approval."
                    } else {
                        "Reading version and release checksum"
                    },
                    search: false,
                    choices: vec![row(Choice::CancelProbe(ticket), "Cancel")],
                });
            }
            Choice::CancelServers(_) => self.open_machines(),
            Choice::CancelProbe(_) => {
                self.machines.login = None;
                self.open_machines();
            }
            Choice::ApplyPackage(host, package) => {
                self.start_package(host, Some(package), false)?;
                self.show_toast("Installing via SSH…", false);
            }
            Choice::Test(id) => self.test_machine(id)?,
            Choice::TokenVariable(id) => self.machine_field(
                "Change token variable",
                "DAEDALUS_HOST_TOKEN_… · Leave empty to clear",
                Choice::SaveTokenVariable(id),
                "Save variable name and reconnect monitor",
            ),
            Choice::SaveTokenVariable(id) => {
                self.edit_machine(HostEdit::TokenVariable {
                    id,
                    token_env: (!value.is_empty()).then_some(value),
                })?;
                self.open_machines();
            }
            Choice::Import => {
                let path = self
                    .ssh_config_path()
                    .ok_or("Cannot locate ~/.ssh/config")?;
                self.edit_machine(HostEdit::Import { path })?;
                self.open_machines();
            }
            Choice::Add => self.machine_field(
                "Add machine",
                "Display name",
                Choice::Name,
                "Next · SSH endpoint",
            ),
            Choice::Name => {
                if value.is_empty() {
                    return Err("Enter a machine name.".into());
                }
                self.machine_field(
                    "SSH endpoint",
                    "ssh://user@host · No password",
                    Choice::Endpoint(value),
                    "Next · Optional token variable",
                );
            }
            Choice::Endpoint(name) => {
                if daedalus_proto::remote::SshTarget::parse(&value).is_err() {
                    return Err("Enter a valid ssh:// endpoint without a password.".into());
                }
                let action = format!("Save and monitor · {name} · {value}");
                self.machine_field(
                    "Token variable (optional)",
                    "DAEDALUS_HOST_TOKEN_… · Never enter a token",
                    Choice::Save {
                        name,
                        endpoint: value,
                    },
                    action,
                );
            }
            Choice::Save { name, endpoint } => {
                self.edit_machine(HostEdit::Add {
                    name,
                    endpoint,
                    token_env: (!value.is_empty()).then_some(value),
                })?;
                self.open_machines();
            }
            Choice::SaveName(id) => {
                self.edit_machine(HostEdit::Rename { id, name: value })?;
                self.open_machines();
            }
            Choice::Monitor { id, enabled } => {
                self.edit_machine(HostEdit::Enable { id, enabled })?;
                self.open_machines();
            }
            Choice::ConfirmRemove(id) => {
                self.edit_machine(HostEdit::Remove { id })?;
                self.open_machines();
            }
            Choice::Rename(id) | Choice::Review { id, .. } | Choice::Remove(id) => {
                let host = self
                    .machine_rows()
                    .into_iter()
                    .find(|h| h.id == id && !h.primary)
                    .ok_or("Machine unavailable. Reopen Machines.")?;
                let (action, confirm) = match choice {
                    Choice::Rename(_) => {
                        self.machine_field(
                            "Rename machine",
                            "New display name",
                            Choice::SaveName(id),
                            format!("Rename {}", host.name),
                        );
                        return Ok(());
                    }
                    Choice::Review { enabled, .. } => (
                        if enabled {
                            "Enable SSH monitoring"
                        } else {
                            "Disable monitoring"
                        },
                        Choice::Monitor { id, enabled },
                    ),
                    _ => ("Remove", Choice::ConfirmRemove(id)),
                };
                self.show_machine_picker(MachinePicker {
                    title: "Review machine",
                    hint: "Check SSH alias and proxy settings before enabling",
                    search: false,
                    choices: vec![
                        row(Choice::Refresh, "Cancel"),
                        row(
                            confirm,
                            format!("{action} · {} · {}", host.name, host.endpoint),
                        ),
                    ],
                });
            }
        }
        Ok(())
    }
}

impl DaedalusApp {
    pub(super) fn cancel_closed_login(&mut self) {
        if self.machines.login.is_some()
            && !self
                .state
                .action_palette
                .machine_picker
                .as_ref()
                .is_some_and(|picker| {
                    picker.choices.iter().any(|entry| {
                        matches!(
                            entry,
                            SessionAction::Machine {
                                choice: Choice::CancelProbe(_) | Choice::ApplyPackage(..),
                                ..
                            }
                        )
                    })
                })
        {
            self.machines.login = None;
        }
    }

    fn start_package(
        &mut self,
        host: SavedHost,
        proposal: Option<String>,
        interactive: bool,
    ) -> Result<Uuid, String> {
        if self.machines.package_busy {
            return Err("SSH maintenance already in progress.".into());
        }
        if self.machines.package_host(host.id)? != host {
            return Err("Machine changed. Review again.".into());
        }
        let proxy = self.proxy.clone().ok_or("Desktop event loop unavailable")?;
        let ticket = Uuid::new_v4();
        let apply = proposal.is_some();
        if !apply {
            self.machines.login = interactive
                .then(|| login::Session::new(&host))
                .transpose()?;
        }
        let session = self.machines.login.as_ref().map(login::Session::worker);
        let token = host
            .token_env
            .as_ref()
            .and_then(|name| self.machines.tokens.get(name))
            .cloned();
        let keep_alive = if apply {
            self.machines.login.take()
        } else {
            None
        };
        std::thread::Builder::new()
            .name("ssh-package".into())
            .spawn(move || {
                let _keep_alive = keep_alive;
                let mut daemon = None;
                let result = login::run(
                    &host,
                    proposal.as_deref(),
                    session.as_ref(),
                    token,
                    &mut daemon,
                );
                let _ = proxy.send_event(AppEvent::Package(ticket, host, apply, result, daemon));
            })
            .map_err(|_| "Cannot start SSH worker")?;
        self.machines.package_busy = true;
        Ok(ticket)
    }

    pub(super) fn package_finished(
        &mut self,
        ticket: Uuid,
        host: SavedHost,
        apply: bool,
        result: Result<String, String>,
        daemon: Option<Result<String, String>>,
        refresh: impl FnOnce(&mut Self, Uuid) -> Result<(), String>,
    ) {
        self.machines.package_busy = false;
        if !apply {
            // Esc, switching machines or another picker invalidates this review.
            let choice = self
                .state
                .action_palette
                .machine_picker
                .as_ref()
                .and_then(|picker| picker.choices.first());
            let waiting = matches!(choice, Some(SessionAction::Machine {
                choice: Choice::CancelProbe(id), ..
            }) if *id == ticket);
            if !waiting {
                self.machines.login = None;
                return;
            }
            self.state.action_palette.close();
        }
        let finish = || -> Result<(), String> {
            if self.machines.package_host(host.id)? != host {
                return Err("Saved machine changed. Check package state manually.".into());
            }
            let status = daemon.map(|result| match result {
                Ok(version) => format!("Connected · daemon {version}"),
                Err(error) => format!("Daemon check failed · {error}"),
            });
            let package = result.map_err(|error| match &status {
                Some(status) => format!("{status} · {error}"),
                None => error,
            })?;
            if apply {
                if let Some(status) = status {
                    self.show_toast(
                        format!("{} installed · {status}", ssh_package::VERSION),
                        false,
                    );
                    return Ok(());
                }
                self.show_toast(
                    format!("{} installed · testing connection", ssh_package::VERSION),
                    false,
                );
                return refresh(self, host.id);
            }
            let [old, arch, digest] = login::fields(&package)?;
            let action = if old == "absent" {
                "Install".into()
            } else {
                format!("Upgrade {old} to")
            };
            let label = format!(
                "{action} {} · system package + dependencies",
                ssh_package::VERSION
            );
            self.show_machine_picker(MachinePicker {
                title: "Review SSH maintenance",
                hint: "sudo apt-get · No daemon restart",
                search: false,
                choices: vec![
                    row(Choice::Refresh, "Cancel"),
                    row(
                        Choice::Refresh,
                        format!("{} · {}", host.endpoint, host.name),
                    ),
                    row(
                        Choice::Refresh,
                        format!("GitHub release · {arch} · SHA-256"),
                    ),
                    row(
                        Choice::Refresh,
                        status.unwrap_or_else(|| "Review package checksum".into()),
                    ),
                    row(Choice::Refresh, &digest[..32]),
                    row(Choice::Refresh, &digest[32..]),
                    row(Choice::ApplyPackage(host.clone(), package), label),
                ],
            });
            Ok(())
        };
        if let Err(error) = finish() {
            self.machines.login = None;
            self.show_toast(format!("{} · {error}", host.name), true);
        }
        self.request_redraw();
    }
}

#[cfg(test)]
pub(crate) mod tests;
