use crate::process::tree::ProcessTree;
use std::ffi::OsStr;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct GitOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    /// Replaced bytes are acceptable in diagnostics but cannot identify paths for removal.
    pub(crate) stdout_was_lossy: bool,
    pub(crate) stderr: String,
}

pub(crate) fn run_git_with_timeout(repo_dir: &Path, args: &[&OsStr]) -> Result<GitOutput, String> {
    run_git_with_timeout_for(repo_dir, args, GIT_TIMEOUT)
}

pub(super) fn run_git_with_timeout_for(
    repo_dir: &Path,
    args: &[&OsStr],
    timeout: Duration,
) -> Result<GitOutput, String> {
    let mut command = crate::background_command("git");
    // A daemon launched from a Git hook can inherit another checkout's
    // repository and index even with -C. Match git rev-parse --local-env-vars
    // while keeping user and system config, authentication and transport.
    for name in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_OBJECT_DIRECTORY",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GRAFT_FILE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_PREFIX",
        "GIT_SHALLOW_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(name);
    }
    command
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // These public Git helpers are synchronous. Calls from within a Tokio
    // runtime need a separate thread to drive cancellable pipe reads.
    if tokio::runtime::Handle::try_current().is_ok() {
        return std::thread::Builder::new()
            .spawn(move || capture_git(command, timeout))
            .map_err(|error| format!("failed to start Git capture: {error}"))?
            .join()
            .map_err(|_| "Git capture thread panicked".to_string())?;
    }
    capture_git(command, timeout)
}

fn capture_git(command: std::process::Command, timeout: Duration) -> Result<GitOutput, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start Git capture: {error}"))?;
    let result = runtime.block_on(capture_git_output(Command::from(command), timeout));
    // Windows wraps synchronous process pipes in blocking tasks. Avoid
    // waiting for them on runtime drop if an inherited pipe remains open.
    runtime.shutdown_background();
    result
}

async fn capture_git_output(mut command: Command, timeout: Duration) -> Result<GitOutput, String> {
    let (mut child, tree) = ProcessTree::spawn(command.kill_on_drop(true))
        .await
        .map_err(|error| format!("failed to spawn git: {error}"))?;
    let mut stdout = child.stdout.take().ok_or("Git stdout was not captured")?;
    let mut stderr = child.stderr.take().ok_or("Git stderr was not captured")?;
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let execution = async {
        // Wait for both pipes before reaping the root, keeping its process
        // group ID allocated if a descendant is still holding a pipe open.
        tokio::try_join!(
            stdout.read_to_end(&mut stdout_bytes),
            stderr.read_to_end(&mut stderr_bytes),
        )?;
        child.wait().await
    };
    let error = match tokio::time::timeout(timeout, execution).await {
        Ok(Ok(status)) => {
            tree.complete();
            let (stdout, stdout_was_lossy) = match String::from_utf8(stdout_bytes) {
                Ok(text) => (text, false),
                Err(error) => (String::from_utf8_lossy(error.as_bytes()).into_owned(), true),
            };
            return Ok(GitOutput {
                status,
                stdout,
                stdout_was_lossy,
                stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
            });
        }
        Ok(Err(error)) => format!("failed to collect git output: {error}"),
        Err(_) => format!("git command timed out after {}s", timeout.as_secs()),
    };
    drop(stdout);
    drop(stderr);
    drop(tree);
    let _ = child.start_kill();
    // Reap the terminated direct child without extending the capture into an
    // unbounded wait. The pipe reads are already canceled.
    let _ = tokio::time::timeout(Duration::from_millis(100), child.wait()).await;
    Err(error)
}

#[cfg(test)]
#[test]
fn ignores_inherited_repository_environment() {
    const CHECKOUT: &str = "DAEDALUS_TEST_DETACHED_CHECKOUT";
    if let Some(path) = std::env::var_os(CHECKOUT) {
        let result = run_git_with_timeout(
            Path::new(&path),
            &["rev-parse", "--abbrev-ref", "HEAD"].map(OsStr::new),
        )
        .unwrap();
        assert!(result.status.success(), "{}", result.stderr);
        assert_eq!(result.stdout.trim(), "HEAD");
        let files = run_git_with_timeout(Path::new(&path), &[OsStr::new("ls-files")]).unwrap();
        assert!(files.status.success(), "{}", files.stderr);
        assert_eq!(files.stdout.trim(), "README.md");
        std::fs::write(Path::new(&path).join("checked"), "").unwrap();
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let repo = crate::worktree::tests::init_temp_repo(root.path(), "repo");
    let checkout = root.path().join("detached");
    let added = run_git_with_timeout(
        &repo,
        &[
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--detach"),
            checkout.as_os_str(),
        ],
    )
    .unwrap();
    assert!(added.status.success(), "{}", added.stderr);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "worktree::git_command::ignores_inherited_repository_environment",
        ])
        .env(CHECKOUT, &checkout)
        .env("GIT_DIR", repo.join(".git"))
        .env("GIT_WORK_TREE", &repo)
        .env("GIT_INDEX_FILE", root.path().join("missing-index"))
        .output()
        .unwrap();
    assert!(
        output.status.success() && checkout.join("checked").exists(),
        "{output:?}"
    );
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
