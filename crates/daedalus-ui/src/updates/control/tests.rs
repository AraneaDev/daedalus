use super::*;
use crate::{AgentPreset, BridgeConfig, UiConfig};

pub(in crate::updates) fn desktop(root: &Path) -> DaedalusApp {
    DaedalusApp::new(
        BridgeConfig {
            bootstrap_explicit_dir: false,
            socket_path: root.join("socket"),
            auth_token: None,
            initial_dir: root.to_owned(),
            default_agent: AgentPreset::Codex,
            auto_spawn_daemon: false,
        },
        UiConfig::default(),
        None,
        &root.join("config.toml"),
        None,
    )
}

fn toast(app: &DaedalusApp, expected: &str, error: bool) {
    let (text, failed, _) = app.state.toast.current.as_ref().unwrap();
    assert!(
        text.contains(expected),
        "{text:?} should contain {expected:?}"
    );
    assert_eq!(*failed, error);
}

#[test]
fn pending_and_completed_updates_guard_restart_and_polling() {
    use UpdateCommand::*;
    let root = tempfile::tempdir().unwrap();
    let mut app = desktop(root.path());
    app.update_command(ReplayNotes);
    assert!(app.state.release_notes.is_some());
    app.navigate_release_notes(None);
    app.update_command(Restart);
    toast(&app, "Download a client update first", true);
    app.updates.busy = true;
    app.update_command(Restart);
    toast(&app, "Wait for the update", true);
    app.update_command(Check);
    toast(&app, "already in progress", false);
    #[cfg(target_os = "linux")]
    for command in [Daemon, StageDaemon] {
        app.update_command(command);
        toast(&app, "already in progress", true);
    }
    app.poll_updates();
    let due = app.updates.next_poll.unwrap();
    assert!(due > Instant::now());
    app.poll_updates();
    assert_eq!(app.updates.next_poll, Some(due));
    app.update_finished(Err("signature mismatch".into()));
    assert!(!app.updates.busy);
    toast(&app, "Update failed · signature mismatch", true);
    app.update_finished(Ok(Some(Outcome::Message("Up to date".into()))));
    app.update_finished(Ok(None));
    toast(&app, "Up to date", false);
    let path = root.path().join("unmanaged");
    app.update_finished(Ok(Some(Outcome::Ready(
        path.clone(),
        Version::new(1, 2, 3),
    ))));
    toast(&app, "1.2.3 ready", false);
    assert_eq!(app.updates.ready, Some(path));
    app.update_command(Download);
    toast(&app, "Restart desktop now", false);
    app.updates.next_poll = None;
    app.poll_updates();
    assert!(app.updates.next_poll.is_some());
    assert!(!app.updates.busy && !app.updates.restarting);
}

#[test]
fn preferences_and_checks_use_an_isolated_user_directory() {
    use UpdateCommand::*;
    // Run in a child so HOME/LOCALAPPDATA never change for parallel tests.
    const CHILD: &str = "DAEDALUS_TEST_UPDATE_HOME";
    let Some(root) = std::env::var_os(CHILD) else {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, home.path())
            .env("HOME", home.path())
            .env("LOCALAPPDATA", home.path())
            .output()
            .unwrap();
        assert!(
            output.status.success() && home.path().join("finished").exists(),
            "{output:?}"
        );
        return;
    };
    let root = Path::new(&root);
    let dir = data_dir().unwrap();
    assert!(dir.starts_with(root));
    let mut app = desktop(root);
    app.update_command(Status);
    toast(&app, "Manual checks only · Stable", false);
    assert!(app.updates.next_poll.is_none());
    app.poll_updates();
    assert!(!app.updates.busy);
    app.update_command(Preview);
    assert_eq!(Channel::load(&dir).unwrap(), Channel::Preview);
    app.update_command(Notify);
    assert_eq!(Mode::load(&dir).unwrap(), Mode::Notify);
    toast(&app, "Notify only · Preview", false);
    app.update_command(Stable);
    assert_eq!(Channel::load(&dir).unwrap(), Channel::Stable);
    app.update_command(PackageManager);
    app.update_command(Check);
    toast(&app, "checks disabled", false);
    app.update_command(Download);
    toast(&app, "checks disabled", false);
    assert!(app.updates.ready.is_none());
    app.update_command(Manual);
    app.update_command(Automatic);
    toast(&app, "managed portable", true);
    assert_eq!(Mode::load(&dir).unwrap(), Mode::Manual);
    app.update_command(Download);
    toast(&app, "managed portable", true);
    // No event loop proxy is attached, so a manual check never starts I/O.
    app.update_command(Check);
    toast(&app, "Checking for client updates", false);
    assert!(!app.updates.busy);
    #[cfg(target_os = "linux")]
    {
        app.update_command(StageDaemon);
        toast(&app, "Checking the selected local daemon", false);
    }
    app.updates.ready = Some(root.join("unmanaged"));
    app.update_command(Restart);
    toast(&app, "managed portable", true);
    assert!(!app.updates.restarting);
    std::fs::write(dir.join("update-mode.json"), "invalid").unwrap();
    app.update_command(Status);
    toast(&app, "Updates ·", true);
    std::fs::write(root.join("finished"), "").unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn daemon_commands_require_explicit_platform_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut app = desktop(root.path());
    app.update_command(UpdateCommand::StageDaemon);
    toast(
        &app,
        "Use the platform installer and restart the daemon explicitly",
        true,
    );
    app.update_command(UpdateCommand::Daemon);
    toast(&app, "Live daemon updates require Linux", true);
    assert!(!app.updates.busy && !app.updates.restarting);
}
