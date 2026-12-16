use super::{AppEvent, DaedalusApp, EventLoopProxy, channels, command, deliver};
use daedalus_proto::actions_v2::client_local::valid_alert;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const BURST: usize = 4;
const INTERVAL: Duration = Duration::from_secs(10);
const HISTORY: usize = 256;
const NO_SOUND: &str = "Notification sound unavailable.";
const NO_DESKTOP: &str = "Desktop notifications unavailable.";

struct Alert {
    title: String,
    body: String,
    sound: Option<bool>,
}

#[derive(Default)]
pub(crate) struct CustomAlerts {
    recent: VecDeque<(String, Instant)>,
    pending: Vec<(Instant, Alert)>,
}

impl CustomAlerts {
    pub(crate) fn cancel_pending(&mut self) {
        self.pending.clear();
    }

    fn limited(&self, now: Instant) -> bool {
        self.recent
            .iter()
            .rev()
            .nth(BURST - 1)
            .is_some_and(|(_, at)| now.duration_since(*at) < INTERVAL)
    }
}

impl DaedalusApp {
    pub(crate) fn custom_alert_feedback(&mut self, message: &'static str, error: bool) {
        if self.state.toast.inbox_target.is_none() {
            self.show_toast(message, error);
        } else {
            tracing::info!("{message}");
        }
    }

    pub(crate) fn custom_alert(
        &mut self,
        event_id: &str,
        title: &str,
        body: &str,
        corner: Option<&str>,
        sound: Option<bool>,
    ) -> bool {
        if !valid_alert(event_id, title, body, corner) || self.machines.background {
            return false;
        }
        let now = Instant::now();
        if self
            .custom_alerts
            .recent
            .iter()
            .any(|(id, _)| id == event_id)
        {
            return true;
        }
        if !self.ui_config.desktop_enabled() || self.custom_alerts.limited(now) {
            return false;
        }
        let alert = Alert {
            title: title.into(),
            body: body.into(),
            sound,
        };
        let delay = self.ui_config.alerts.delay_seconds;
        if delay > 0 {
            self.custom_alerts
                .pending
                .push((now + Duration::from_secs(delay.into()), alert));
        } else if !self.send_custom_alert(alert, launch) {
            return false;
        }
        let history = &mut self.custom_alerts.recent;
        if history.len() == HISTORY {
            history.pop_front();
        }
        history.push_back((event_id.to_owned(), now));
        match (
            corner.is_some(),
            sound == Some(true) && self.ui_config.alerts.sound.is_none(),
        ) {
            (true, true) => self.custom_alert_feedback(
                "OS controls notification placement. Sound unavailable.",
                true,
            ),
            (true, false) => {
                self.custom_alert_feedback("OS controls notification placement.", false)
            }
            (false, true) => self.custom_alert_feedback(NO_SOUND, true),
            _ => {}
        }
        true
    }

    pub(super) fn poll_custom_alerts(&mut self, now: Instant) -> Option<Instant> {
        let mut next = None;
        let mut index = 0;
        while let Some((at, _)) = self.custom_alerts.pending.get(index) {
            if *at > now {
                next = Some((*at).min(next.unwrap_or(*at)));
                index += 1;
            } else {
                let (_, alert) = self.custom_alerts.pending.remove(index);
                if !self.send_custom_alert(alert, launch) {
                    self.custom_alert_feedback(NO_DESKTOP, true);
                }
            }
        }
        next
    }

    fn send_custom_alert(
        &mut self,
        alert: Alert,
        notify: impl FnOnce(Option<EventLoopProxy<AppEvent>>, &str, &str) -> bool,
    ) -> bool {
        if !self.ui_config.desktop_enabled()
            || !notify(self.proxy.clone(), &alert.title, &alert.body)
        {
            return false;
        }
        if alert.sound != Some(false)
            && let Some(path) = &self.ui_config.alerts.sound
        {
            let proxy = self.proxy.clone();
            if !channels::sound(path.clone(), move || {
                if let Some(proxy) = proxy {
                    let _ = proxy.send_event(AppEvent::CustomAlertFailed(NO_SOUND));
                }
            }) {
                self.custom_alert_feedback("Notification sound player busy.", true);
            }
        }
        true
    }
}

// Custom messages cannot acquire inbox click listeners or return an activation key.
fn launch(proxy: Option<EventLoopProxy<AppEvent>>, title: &str, body: &str) -> bool {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(BURST);
    let Some(proxy) = proxy else {
        return false;
    };
    let Ok(slot) = SLOTS.try_acquire() else {
        return false;
    };
    let cmd = command(title, body, false);
    std::thread::Builder::new()
        .name("custom-alert".into())
        .spawn(move || {
            let _slot = slot;
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| runtime.block_on(deliver(cmd)));
            if result.is_err() {
                let _ = proxy.send_event(AppEvent::CustomAlertFailed(NO_DESKTOP));
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentPreset, BridgeConfig, UiConfig};

    #[test]
    fn custom_alert_once() {
        let root = tempfile::tempdir().unwrap();
        let config = BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: root.path().join("socket"),
            auth_token: None,
            initial_dir: root.path().to_owned(),
            default_agent: AgentPreset::Codex,
            auto_spawn_daemon: false,
        };
        let mut app = DaedalusApp::new(
            config,
            UiConfig::default(),
            None,
            &root.path().join("config.toml"),
            None,
        );
        let before = format!("{:?}", app.state.inbox);
        app.ui_config.alerts.desktop = Some(false);
        assert!(!app.custom_alert("1", "Build", "Done", None, None));
        app.ui_config.alerts.desktop = Some(true);
        // No event loop. An unavailable helper must allow a retry.
        assert!(!app.custom_alert("1", "Build", "Done", None, None));
        app.ui_config.alerts.delay_seconds = 5;
        assert!(!app.custom_alert("1", "Build", "Done\x1b", None, None));
        assert!(app.custom_alert("1", "Build", "Done", Some("bottom-left"), Some(true)));
        assert!(app.custom_alert("1", "Build", "Again", None, None));
        assert_eq!(app.custom_alerts.pending.len(), 1);
        let feedback = &app.state.toast.current.as_ref().unwrap().0;
        assert!(feedback.contains("OS controls") && feedback.contains("Sound unavailable"));
        let (_, alert) = app.custom_alerts.pending.pop().unwrap();
        assert!(app.send_custom_alert(alert, |_, title, body| {
            assert_eq!((title, body), ("Build", "Done"));
            true
        }));
        for id in ["2", "3", "4"] {
            assert!(app.custom_alert(id, "Build", "Done", None, None));
        }
        assert!(!app.custom_alert("5", "Build", "Done", None, None));
        assert!(!app.custom_alerts.limited(Instant::now() + INTERVAL));
        let next = app.poll_custom_alerts(Instant::now()).unwrap();
        app.ui_config.alerts.desktop = Some(false);
        assert!(app.poll_custom_alerts(next + INTERVAL).is_none());
        assert_eq!(app.state.toast.current.as_ref().unwrap().0, NO_DESKTOP);
        assert_eq!(format!("{:?}", app.state.inbox), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn custom_alert_once_literal_arguments() {
        let cmd = command("--action=Open", "<b>A & B</b>", false);
        let args: Vec<_> = cmd.as_std().get_args().collect();
        assert_eq!(
            args,
            [
                "--app-name=Daedalus",
                "--expire-time=60000",
                "--",
                "--action=Open",
                "&lt;b&gt;A &amp; B&lt;/b&gt;"
            ]
        );
    }
}
