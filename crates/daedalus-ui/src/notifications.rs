//! Desktop helpers receive a fixed status and return an action. All routing
//! information stays in the client and is checked again on its event loop.
use super::{AppEvent, DaedalusApp, EventLoopProxy, PaneId, WorkspaceId};
use daedalus_ui::state::inbox::InboxPane;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{process::Command, sync::Semaphore};
use uuid::Uuid;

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
                (self.notify)(
                    Some(AlertKey::new(source, event, &target)),
                    target.status.label(),
                );
            }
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
                    .and_then(|runtime| runtime.block_on(deliver(command(message))));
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
fn command(message: &'static str) -> Command {
    let mut cmd = Command::new("/usr/bin/notify-send");
    cmd.args([
        "--app-name=Daedalus",
        "--expire-time=60000",
        "--action=default=Open",
        "Daedalus",
        message,
    ]);
    cmd
}

#[cfg(target_os = "macos")]
fn command(message: &'static str) -> Command {
    let mut cmd = Command::new(
        if std::path::Path::new("/opt/homebrew/bin/alerter").is_file() {
            "/opt/homebrew/bin/alerter"
        } else {
            "/usr/local/bin/alerter"
        },
    );
    cmd.args([
        "--title",
        "Daedalus",
        "--message",
        message,
        "--actions",
        "Open",
        "--timeout",
        "60",
    ]);
    cmd
}

#[cfg(windows)]
fn command(message: &'static str) -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut cmd = Command::new(
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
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
    $icon.ShowBalloonTip(60000, 'Daedalus', $env:DAEDALUS_ALERT_STATUS, 'Info')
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
fn command(_: &'static str) -> Command {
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
}
