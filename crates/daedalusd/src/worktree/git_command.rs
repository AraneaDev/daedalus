use crate::process::capture::{CaptureError, Stream, capture_sync};
use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct GitOutput {
    pub(super) status: ExitStatus,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

pub(super) fn run_git_with_timeout(repo_dir: &Path, args: &[&OsStr]) -> Result<GitOutput, String> {
    run_git_with_timeout_for(repo_dir, args, GIT_TIMEOUT)
}

pub(super) fn run_git_with_timeout_for(
    repo_dir: &Path,
    args: &[&OsStr],
    timeout: Duration,
) -> Result<GitOutput, String> {
    let mut command = crate::background_command("git");
    command
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    let captured = capture_sync(command, timeout, Stream::Full, Some(Stream::Full))
        .map_err(|error| format!("failed to start Git capture: {error}"))?;
    let status = captured.status.map_err(|error| match error {
        CaptureError::Spawn(error) => format!("failed to spawn git: {error}"),
        CaptureError::Collect(error) => format!("failed to collect git output: {error}"),
        CaptureError::Deadline => format!("git command timed out after {}s", timeout.as_secs()),
    })?;
    Ok(GitOutput {
        status,
        stdout: String::from_utf8_lossy(&captured.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&captured.stderr).into_owned(),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::worktree::tests::init_temp_repo;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn checkout_hook_times_out(script: &str) {
        let root = tempfile::tempdir().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        let hooks = root.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("post-checkout");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch hook-started\n{script}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let target = root.path().join("checkout");
        let start = Instant::now();
        let result = run_git_with_timeout_for(
            &repo,
            &[
                OsStr::new("-c"),
                OsStr::new(&format!("core.hooksPath={}", hooks.display())),
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("--detach"),
                target.as_os_str(),
            ],
            Duration::from_secs(1),
        );
        assert!(target.join("hook-started").exists());
        assert!(
            matches!(&result, Err(error) if error.contains("timed out")),
            "Git should time out while its hook's output is still open",
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn checkout_deadline_covers_inherited_output() {
        checkout_hook_times_out("sleep 4 &\nexit 0");
    }

    #[test]
    fn checkout_deadline_covers_a_still_running_git_process() {
        checkout_hook_times_out("sleep 4");
    }

    #[test]
    fn captures_stdout_stderr_and_exit_status() {
        let root = tempfile::tempdir().unwrap();
        let repo = init_temp_repo(root.path(), "repo");
        let result = run_git_with_timeout(
            &repo,
            &[
                OsStr::new("-c"),
                OsStr::new("alias.capture=!echo stdout; echo stderr >&2; exit 7"),
                OsStr::new("capture"),
            ],
        )
        .unwrap();
        assert_eq!(result.status.code(), Some(7));
        assert_eq!(result.stdout, "stdout\n");
        assert_eq!(result.stderr, "stderr\n");
    }
}
