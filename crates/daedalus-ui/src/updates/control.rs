use super::*;
use daedalus_proto::hosts::MachineEndpoint;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Controller {
    pub(crate) next_poll: Option<Instant>,
    pub(crate) restarting: bool,
    busy: bool,
    pub(super) notes_checked: bool,
    pub(super) pending_notes: Option<notes::Pending>,
    ready: Option<PathBuf>,
}

fn confirm(message: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title("Daedalus updates")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

impl DaedalusApp {
    pub(crate) fn update_command(&mut self, command: UpdateCommand) {
        use UpdateCommand::*;
        let result = match command {
            Check => return self.start_update_check(Request::Check),
            Download => return self.start_update_check(Request::Download),
            Restart => self.restart_client(),
            StageDaemon => {
                #[cfg(target_os = "linux")]
                {
                    if self.updates.busy {
                        self.show_toast("Update already in progress", true);
                        return;
                    }
                    self.show_toast("Checking the selected local daemon and release…", false);
                    self.launch_update(|host| super::live::stage(&host).map(Some));
                    return;
                }
                #[cfg(not(target_os = "linux"))]
                Err(io::Error::other(
                    "Use the platform installer and restart the daemon explicitly",
                ))
            }
            Daemon => {
                #[cfg(target_os = "linux")]
                {
                    if self.updates.busy {
                        self.show_toast("Update already in progress", true);
                        return;
                    }
                    if !confirm(
                        "Load the installed daemon into the active local live session? The desktop will reconnect. Check pending commands before retrying them.",
                    ) {
                        return;
                    }
                    self.launch_update(|host| {
                        super::live::handoff(&host).map(|s| Some(Outcome::Message(s)))
                    });
                    return;
                }
                #[cfg(not(target_os = "linux"))]
                Err(io::Error::other("Live daemon updates require Linux"))
            }
            ReplayNotes => self.replay_release_notes().map(|()| None),
            Notes => {
                let url = if matches!(
                    data_dir().and_then(|dir| Channel::load(&dir)),
                    Ok(Channel::Preview)
                ) {
                    "https://github.com/AraneaDev/daedalus/releases"
                } else {
                    NOTES
                };
                if let Err(e) = open_link(&DetectedLink::Url(url.into()), None) {
                    self.show_toast(format!("Cannot open release notes · {e}"), true);
                }
                return;
            }
            _ => self.update_preferences(command),
        };
        match result {
            Ok(Some(message)) => self.show_toast(message, false),
            Ok(None) => {}
            Err(e) => self.show_toast(format!("Updates · {e}"), true),
        }
    }

    fn update_preferences(&mut self, command: UpdateCommand) -> io::Result<Option<String>> {
        use UpdateCommand::*;
        let dir = data_dir()?;
        let mode = match command {
            Manual => Some(Mode::Manual),
            Notify => Some(Mode::Notify),
            Automatic => {
                portable::managed(&dir, &executable()?)?;
                Some(Mode::Automatic)
            }
            PackageManager => Some(Mode::PackageManager),
            Stable | Preview => {
                let channel = if command == Preview {
                    Channel::Preview
                } else {
                    Channel::Stable
                };
                channel.save(&dir)?;
                None
            }
            _ => None,
        };
        if let Some(mode) = mode {
            mode.save(&dir)?;
        }
        let mode = Mode::load(&dir)?;
        let channel = Channel::load(&dir)?;
        if command != Status {
            self.updates.next_poll = Some(Instant::now() + INTERVAL);
        }
        Ok(Some(format!(
            "Client updates · {} · {channel:?}",
            mode.description()
        )))
    }

    fn restart_client(&mut self) -> io::Result<Option<String>> {
        if self.updates.busy {
            return Err(io::Error::other("Wait for the update to finish"));
        }
        let exe = self
            .updates
            .ready
            .as_ref()
            .ok_or_else(|| io::Error::other("Download a client update first"))?;
        portable::managed(&data_dir()?, exe)?;
        if !confirm(
            "Restart the desktop with its original launch options? Save any unfinished edits first. Daemons stay running.",
        ) {
            return Ok(None);
        }
        let mut launch = std::process::Command::new(exe);
        launch
            .args(std::env::args_os().skip(1))
            .envs(&self.machines.tokens);
        if let Some(token) = &self.machines.primary.auth_token {
            launch.env("DAEDALUS_AUTH_TOKEN", token);
        }
        launch.spawn()?;
        self.updates.restarting = true;
        Ok(None)
    }

    pub(crate) fn poll_updates(&mut self) {
        if self
            .updates
            .next_poll
            .is_some_and(|due| due > Instant::now())
        {
            return;
        }
        self.updates.next_poll = Some(Instant::now() + INTERVAL);
        if !self.updates.busy && self.updates.ready.is_none() {
            self.start_update_check(Request::Poll);
        }
    }

    fn start_update_check(&mut self, request: Request) {
        if self.updates.busy || self.updates.ready.is_some() {
            self.show_toast(
                if self.updates.busy {
                    "Update already in progress"
                } else {
                    "Client ready · Restart desktop now to apply"
                },
                false,
            );
            return;
        }
        let result = (|| {
            let dir = data_dir()?;
            let mode = Mode::load(&dir)?;
            if !mode.checks(request.manual()) {
                if request.manual() {
                    self.show_toast("Package manager mode · Client checks disabled", false);
                }
                return Ok(());
            }
            let channel = Channel::load(&dir)?;
            let exe = executable()?;
            if request == Request::Download {
                portable::managed(&dir, &exe)?;
            }
            if request.manual() {
                self.show_toast("Checking for client updates…", false);
            }
            self.launch_update(move |host| {
                check(
                    &dir,
                    &exe,
                    Policy {
                        mode,
                        channel,
                        request,
                    },
                    &host,
                )
            });
            Ok::<_, io::Error>(())
        })();
        if let Err(e) = result
            && request.manual()
        {
            self.show_toast(format!("Client updates · {e}"), true);
        }
    }

    fn launch_update(
        &mut self,
        task: impl FnOnce(MachineEndpoint) -> io::Result<Option<Outcome>> + Send + 'static,
    ) {
        let Some(proxy) = self.proxy.clone() else {
            return;
        };
        let host = MachineEndpoint {
            id: self.machines.generation,
            endpoint: self.config.socket_path.clone(),
            token: self.config.auth_token.clone(),
        };
        self.updates.busy = true;
        std::thread::spawn(move || {
            let result = task(host).map_err(|e| e.to_string());
            let _ = proxy.send_event(AppEvent::UpdateFinished(result));
        });
    }

    pub(crate) fn update_finished(&mut self, result: Result<Option<Outcome>, String>) {
        self.updates.busy = false;
        match result {
            #[cfg(target_os = "linux")]
            Ok(Some(Outcome::ReviewDaemon(review))) => {
                if review.generation != self.machines.generation {
                    self.show_toast(
                        "Active machine changed. Review the daemon update again.",
                        true,
                    );
                } else if confirm(&review.message()) {
                    self.launch_update(move |host| {
                        review.apply(&host).map(|s| Some(Outcome::Message(s)))
                    });
                }
            }
            Ok(Some(Outcome::Message(message))) => self.show_toast(message, false),
            Ok(Some(Outcome::Ready(path, version))) => {
                self.updates.ready = Some(path);
                self.show_toast(
                    format!(
                        "Client {version} ready for next launch · Restart desktop now to apply"
                    ),
                    false,
                );
            }
            Ok(None) => {}
            Err(e) => self.show_toast(format!("Update failed · {e}"), true),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
