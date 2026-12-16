//! Only inbox alerts provide an action. All routing
//! information stays in the client and is checked again on its event loop.
use super::{AppEvent, DaedalusApp, EventLoopProxy, PaneId, WorkspaceId};
use daedalus_ui::state::inbox::InboxPane;
use std::time::Instant;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{process::Command, sync::Semaphore};
use uuid::Uuid;
mod channels;
mod custom;
pub(super) use custom::CustomAlerts;
mod pending;
pub(super) use pending::Pending;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AlertKey {
    pub machine: Uuid,
    connection: Uuid,
    event: Uuid,
    workspace: WorkspaceId,
    pane: PaneId,
}

impl AlertKey {
    pub(super) fn remote(target: daedalus_ui::machines::HostTarget, event: Uuid) -> Self {
        Self {
            machine: target.machine,
            connection: target.connection,
            event,
            workspace: target.workspace,
            pane: target.pane,
        }
    }
    fn new((machine, connection): (Uuid, Uuid), event: Uuid, target: &InboxPane) -> Self {
        Self {
            machine,
            connection,
            event,
            workspace: target.workspace,
            pane: target.pane,
        }
    }
}

fn resolve_alert(key: AlertKey, live: &[AlertKey]) -> Option<AlertKey> {
    live.contains(&key).then_some(key)
}

pub(super) type Delivery = Box<dyn Fn(Option<AlertKey>, &'static str) -> bool>;

impl DaedalusApp {
    pub(super) fn observe_inbox_alerts(&mut self) {
        if self.machines.background {
            return;
        }
        let alerts = self.state.observe_inbox_alerts(&self.ui_config);
        if let Some(source) = self.machines.notification_source() {
            for (event, target) in alerts {
                self.schedule_alert(AlertKey::new(source, event, &target), target.status.label());
            }
        }
    }

    pub(super) fn schedule_alert(&mut self, key: AlertKey, status: &'static str) {
        let delay = self.ui_config.alerts.delay_seconds;
        if delay == 0 {
            self.send_alert(key, status);
        } else {
            self.pending_alerts
                .schedule(key, Instant::now(), Duration::from_secs(delay.into()));
        }
    }

    pub(super) fn poll_alerts(&mut self, now: Instant) -> Option<Instant> {
        let source = self.machines.notification_source();
        let status = |key: &AlertKey| {
            if source == Some((key.machine, key.connection)) {
                return self
                    .state
                    .desktop_alert(key.event)
                    .filter(|target| target.pane == key.pane && target.workspace == key.workspace)
                    .map(|target| target.status.label());
            }
            self.machines
                .remote_alerts
                .iter()
                .find_map(|(&target, &event)| {
                    (AlertKey::remote(target, event) == *key).then_some(target.status?.label())
                })
        };
        let (due, next) = self.pending_alerts.poll(now, |key| status(key).is_some());
        for key in due {
            if let Some(label) = status(&key) {
                self.send_alert(key, label);
            }
        }
        next.into_iter().chain(self.poll_custom_alerts(now)).min()
    }

    fn send_alert(&self, key: AlertKey, status: &'static str) {
        if self.ui_config.desktop_enabled() {
            (self.notify)(Some(key), status);
        }
        if self.ui_config.alerts.terminal {
            channels::outer_terminal(status);
        }
        if let Some(path) = &self.ui_config.alerts.sound {
            channels::sound(path.clone(), || {
                tracing::debug!("Notification sound unavailable")
            });
        }
    }

    pub(super) fn activate_alert(&mut self, key: AlertKey) -> bool {
        let Some(source) = self.machines.notification_source() else {
            return false;
        };
        if self.machines.input_blocked() || !self.state.workspace_banner_allowed() {
            return false;
        }
        if key.machine != source.0 {
            let Some(target) = self
                .machines
                .remote_alerts
                .iter()
                .find_map(|(&target, &event)| {
                    (AlertKey::remote(target, event) == key).then_some(target)
                })
            else {
                return false;
            };
            // A helper click only reveals the exact row. Enter authorizes switching.
            self.open_inbox();
            self.state.action_palette.query.clear();
            self.state.refresh_command_palette();
            let command = self.state.inbox.machine_command(target);
            if command
                .and_then(|cmd| self.state.action_palette.select_global(&cmd))
                .is_none()
            {
                return false;
            }
            if let Some(window) = &self.window {
                window.set_minimized(false);
                window.focus_window();
            }
            return true;
        }
        let live: Vec<_> = self
            .state
            .desktop_alerts()
            .map(|(event, target)| AlertKey::new(source, event, target))
            .collect();
        let Some(key) = resolve_alert(key, &live) else {
            return false;
        };
        let target = self
            .state
            .desktop_alerts()
            .find_map(|(event, target)| (key.event == event).then(|| target.clone()));
        if !target.is_some_and(|target| self.open_inbox_terminal(&target)) {
            return false;
        }
        if let Some(window) = &self.window {
            window.set_minimized(false);
            window.focus_window();
        }
        true
    }

    pub(super) fn change_alert_preference(&mut self, control: daedalus_ui::settings::AlertControl) {
        use daedalus_ui::settings::{AlertControl::*, Control};
        self.state.settings.clear_error();
        let mut alerts = self.ui_config.alerts.clone();
        match control {
            Desktop => alerts.desktop = Some(!self.ui_config.desktop_enabled()),
            Terminal => alerts.terminal = !alerts.terminal,
            Placement => alerts.top = !alerts.top,
            Delay => {
                alerts.delay_seconds = match alerts.delay_seconds {
                    0 => 5,
                    5 => 15,
                    15 => 30,
                    30 => 60,
                    _ => 0,
                }
            }
            SelectSound => {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("Choose inbox alert sound")
                    .add_filter("WAV audio", &["wav"]);
                if let Some(window) = self.window.as_deref() {
                    dialog = dialog.set_parent(window);
                }
                let Some(path) = dialog.pick_file() else {
                    return;
                };
                if !channels::wav_file(&path) {
                    self.state.settings.show_error("Choose a local WAV file.");
                    return;
                }
                alerts.sound = Some(path);
            }
            ClearSound => {
                alerts.sound = None;
                self.state
                    .settings
                    .set_focus(Control::AlertPreference(SelectSound));
            }
            Preview => {
                let Some(path) = alerts.sound else { return };
                let proxy = self.proxy.clone();
                let generation = self.machines.generation;
                let revision = self.state.settings.revision();
                if !channels::sound(path, move || {
                    if let Some(proxy) = proxy {
                        let _ =
                            proxy.send_event(AppEvent::SoundPreviewFailed(generation, revision));
                    }
                }) {
                    self.state
                        .settings
                        .show_error("Sound player busy. Try again shortly.");
                }
                return;
            }
        }
        if let Err(error) = self.preferences.save_alerts(&alerts) {
            self.state
                .settings
                .show_error(format!("Could not save alerts: {error}"));
            return;
        }
        // A newly enabled channel only receives future events.
        if matches!(control, Desktop | Terminal | SelectSound | ClearSound) {
            self.pending_alerts = Pending::new();
        }
        if control == Desktop {
            self.custom_alerts.cancel_pending();
        }
        self.ui_config.alerts = alerts;
        self.state.settings.sync_alerts(&self.ui_config);
    }

    pub(super) fn test_notification(&mut self) {
        if (self.notify)(None, "Test notification") {
            self.show_toast(
                "Check your desktop for a Daedalus test notification.",
                false,
            );
        } else {
            self.show_toast("Desktop notifications unavailable. Try again later.", true);
        }
    }
}

// Bound both helper lifetime and concurrency. The in-app alert is independent
// of delivery, including when a burst exhausts the available permits.
pub(super) fn delivery(proxy: Option<EventLoopProxy<AppEvent>>) -> Delivery {
    let slots = Arc::new(Semaphore::new(4));
    Box::new(move |key, message| {
        let Some(proxy) = proxy.clone() else {
            return false;
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            return false;
        };
        std::thread::Builder::new()
            .name("desktop-alert".into())
            .spawn(move || {
                let _slot = slot;
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .and_then(|runtime| {
                        runtime.block_on(deliver(command("Daedalus", message, true)))
                    });
                match (key, result) {
                    (Some(key), Ok(true)) => {
                        let _ = proxy.send_event(AppEvent::ActivateAlert(key));
                    }
                    (None, Err(_)) => {
                        let _ = proxy.send_event(AppEvent::NotificationTestFailed);
                    }
                    _ => {}
                }
            })
            .is_ok()
    })
}

async fn deliver(mut command: Command) -> std::io::Result<bool> {
    command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(65), command.output()).await??;
    if !output.status.success() {
        return Err(std::io::Error::other("notification helper failed"));
    }
    Ok(matches!(
        output.stdout.trim_ascii(),
        b"default" | b"Open" | b"@CONTENTCLICKED" | b"@ACTIONCLICKED"
    ))
}

#[cfg(target_os = "linux")]
fn command(title: &str, message: &str, interactive: bool) -> Command {
    let mut cmd = Command::new("/usr/bin/notify-send");
    cmd.args(["--app-name=Daedalus", "--expire-time=60000"]);
    if interactive {
        cmd.arg("--action=default=Open");
    }
    // notify-send renders a subset of markup in the body.
    let plain = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    cmd.args(["--", title, &plain]);
    cmd
}

#[cfg(target_os = "macos")]
fn command(title: &str, message: &str, interactive: bool) -> Command {
    let mut cmd = Command::new(
        if std::path::Path::new("/opt/homebrew/bin/alerter").is_file() {
            "/opt/homebrew/bin/alerter"
        } else {
            "/usr/local/bin/alerter"
        },
    );
    if interactive {
        cmd.args(["--actions", "Open"]);
    }
    // Keep user text from being parsed as another alerter option.
    let literal = |text: &str| {
        if text.starts_with('-') {
            format!(" {text}")
        } else {
            text.to_owned()
        }
    };
    cmd.arg("--title")
        .arg(literal(title))
        .arg("--message")
        .arg(literal(message))
        .args(["--timeout", "60"]);
    cmd
}

#[cfg(windows)]
fn command(title: &str, message: &str, _interactive: bool) -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut cmd = Command::new(
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
        .env("DAEDALUS_ALERT_TITLE", title)
        .env("DAEDALUS_ALERT_STATUS", message)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
    $icon.Icon = [Drawing.SystemIcons]::Information
    $icon.Visible = $true
    $icon.add_BalloonTipClicked({ $script:clicked = $true })
    $icon.add_BalloonTipClosed({ $script:closed = $true })
    $icon.ShowBalloonTip(60000, $env:DAEDALUS_ALERT_TITLE, $env:DAEDALUS_ALERT_STATUS, 'Info')
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (!$script:clicked -and !$script:closed -and $timer.Elapsed.TotalSeconds -lt 60) {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 100
    }
    if ($script:clicked) { 'Open' }
} finally {
    $icon.Dispose()
}
"#,
        ]);
    cmd
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn command(_: &str, _: &str, _: bool) -> Command {
    Command::new("/usr/bin/false")
}

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
async fn phase_05_alert_helper_requires_success_and_an_explicit_action() {
    for (response, clicked) in [
        ("default\n", true),
        ("Open\r\n", true),
        ("@CONTENTCLICKED", true),
        ("@TIMEOUT", false),
        ("@CLOSED", false),
        ("", false),
        ("Open\nextra", false),
    ] {
        let mut fake = Command::new("/usr/bin/printf");
        fake.arg("%s").arg(response);
        assert_eq!(deliver(fake).await.unwrap(), clicked);
    }
    assert!(deliver(Command::new("/usr/bin/false")).await.is_err());
    let missing = tempfile::tempdir().unwrap();
    assert_eq!(
        deliver(Command::new(missing.path().join("absent")))
            .await
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
}
