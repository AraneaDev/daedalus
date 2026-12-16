use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    process::Command,
};

pub(super) fn wav_file(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        && path.is_file()
}

fn player(path: &Path) -> io::Result<Command> {
    if !wav_file(path) {
        return Err(io::Error::other("Choose a local WAV file"));
    }
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("/usr/bin/paplay");
        cmd.arg(path);
        Ok(cmd)
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/afplay");
        cmd.arg(path);
        Ok(cmd)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let mut cmd = Command::new(
            std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        );
        cmd.creation_flags(0x08000000)
            .env("DAEDALUS_ALERT_WAV", path)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference = 'Stop'; [System.Media.SoundPlayer]::new($env:DAEDALUS_ALERT_WAV).PlaySync()"]);
        Ok(cmd)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    Err(io::Error::other("No sound player"))
}

fn terminal_message(program: &str, tty: bool, status: &str) -> Option<String> {
    if !tty || !matches!(status, "Blocked" | "Done" | "Waiting for approval") {
        return None;
    }
    match program {
        "WezTerm" => Some(format!("\x1b]777;notify;Daedalus;{status}\x07")),
        "iTerm.app" => Some(format!("\x1b]9;Daedalus · {status}\x07")),
        _ => None,
    }
}

pub(super) fn outer_terminal(status: &str) {
    let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
    if let Some(message) = terminal_message(&program, io::stderr().is_terminal(), status) {
        let _ = io::stderr().write_all(message.as_bytes());
    }
}

pub(super) fn sound(path: std::path::PathBuf, failed: impl FnOnce() + Send + 'static) -> bool {
    use std::{process::Stdio, time::Duration};
    // Keep playback independent of the long-lived desktop click listeners.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let Ok(slot) = SLOTS.try_acquire() else {
        return false;
    };
    std::thread::Builder::new()
        .name("alert-sound".into())
        .spawn(move || {
            let _slot = slot;
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| {
                    runtime.block_on(async {
                        let mut cmd = tokio::process::Command::from(player(&path)?);
                        cmd.stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .kill_on_drop(true);
                        tokio::time::timeout(Duration::from_secs(10), cmd.status()).await?
                    })
                });
            if !result.is_ok_and(|status| status.success()) {
                failed();
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing_sound() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("missing-alert-{}.wav", std::process::id()))
    }

    #[test]
    fn missing_sound_and_relative_path_never_launch_a_player() {
        assert!(player(&missing_sound()).is_err());
        assert!(player(Path::new("-option.wav")).is_err());
    }

    #[test]
    fn terminal_requires_supported_tty_and_filters_escape_sequences() {
        assert_eq!(
            terminal_message("iTerm.app", true, "Blocked").unwrap(),
            "\x1b]9;Daedalus · Blocked\x07"
        );
        assert!(terminal_message("WezTerm", false, "Done").is_none());
        assert!(terminal_message("unknown", true, "Done").is_none());
        assert!(terminal_message("WezTerm", true, "Done\x07\x1b]52;").is_none());
        assert_eq!(
            terminal_message("WezTerm", true, "Done").unwrap(),
            "\x1b]777;notify;Daedalus;Done\x07"
        );
    }

    #[test]
    fn missing_wav_reports_preview_failure() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(sound(missing_sound(), move || {
            let _ = tx.send(());
        }));
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    }
}
