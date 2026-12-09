use crate::process::tree::ProcessTree;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const COMPOSE_DOWN_TIMEOUT: Duration = Duration::from_secs(15);
/// `stop` waits for each container's own stop timeout, so allow more than `down` needs.
const COMPOSE_STOP_TIMEOUT: Duration = Duration::from_secs(60);
const COMPOSE_START_TIMEOUT: Duration = Duration::from_secs(60);

/// The Compose lifecycle subcommands the daemon runs for a workspace project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComposeSubcommand {
    /// Removes the project's containers and networks.
    Down,
    /// Stops the project's containers and keeps them, with their volumes.
    Stop,
    /// Starts the project's existing, stopped containers.
    Start,
}

impl ComposeSubcommand {
    fn as_arg(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Stop => "stop",
            Self::Start => "start",
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Down => COMPOSE_DOWN_TIMEOUT,
            Self::Stop => COMPOSE_STOP_TIMEOUT,
            Self::Start => COMPOSE_START_TIMEOUT,
        }
    }
}

/// Runs `docker compose -p <compose_project_name> down` inside `root_dir` with a 15-second timeout.
#[cfg(test)]
pub fn run_compose_down(root_dir: &Path, compose_project_name: &str) -> Result<(), String> {
    run_compose_down_with_env(root_dir, compose_project_name, &HashMap::new())
}

pub(crate) fn run_compose_down_with_env(
    root_dir: &Path,
    compose_project_name: &str,
    workspace_env: &HashMap<String, String>,
) -> Result<(), String> {
    run_compose_with_env(
        root_dir,
        compose_project_name,
        workspace_env,
        ComposeSubcommand::Down,
    )
}

/// Runs `docker compose -p <compose_project_name> stop`, keeping containers and volumes.
pub(crate) fn run_compose_stop_with_env(
    root_dir: &Path,
    compose_project_name: &str,
    workspace_env: &HashMap<String, String>,
) -> Result<(), String> {
    run_compose_with_env(
        root_dir,
        compose_project_name,
        workspace_env,
        ComposeSubcommand::Stop,
    )
}

/// Runs `docker compose -p <compose_project_name> start` for previously stopped containers.
pub(crate) fn run_compose_start_with_env(
    root_dir: &Path,
    compose_project_name: &str,
    workspace_env: &HashMap<String, String>,
) -> Result<(), String> {
    run_compose_with_env(
        root_dir,
        compose_project_name,
        workspace_env,
        ComposeSubcommand::Start,
    )
}

fn run_compose_with_env(
    root_dir: &Path,
    compose_project_name: &str,
    workspace_env: &HashMap<String, String>,
    subcommand: ComposeSubcommand,
) -> Result<(), String> {
    let mut command = crate::background_command("docker");
    command.envs(workspace_env);
    compose_run(
        command,
        root_dir,
        compose_project_name,
        subcommand,
        subcommand.timeout(),
    )
}

// Only the unix-only tests below call it.
#[cfg(all(test, unix))]
fn compose_down(
    cmd: std::process::Command,
    root_dir: &Path,
    compose_project_name: &str,
    timeout: Duration,
) -> Result<(), String> {
    compose_run(
        cmd,
        root_dir,
        compose_project_name,
        ComposeSubcommand::Down,
        timeout,
    )
}

fn compose_run(
    mut cmd: std::process::Command,
    root_dir: &Path,
    compose_project_name: &str,
    subcommand: ComposeSubcommand,
    timeout: Duration,
) -> Result<(), String> {
    cmd.arg("compose")
        .arg("-p")
        .arg(compose_project_name)
        .arg(subcommand.as_arg())
        .current_dir(root_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // The synchronous cleanup seam can be used by Tokio blocking workers or
    // directly by tests. Drive cancellable pipe reads without nesting runtimes.
    if tokio::runtime::Handle::try_current().is_ok() {
        return std::thread::Builder::new()
            .spawn(move || capture_compose(cmd, subcommand, timeout))
            .map_err(|error| format!("failed to start docker compose capture: {error}"))?
            .join()
            .map_err(|_| "docker compose capture thread panicked".to_string())?;
    }
    capture_compose(cmd, subcommand, timeout)
}

fn capture_compose(
    cmd: std::process::Command,
    subcommand: ComposeSubcommand,
    timeout: Duration,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start docker compose capture: {error}"))?;
    let result = runtime.block_on(wait_for_compose(cmd.into(), subcommand, timeout));
    // Windows wraps synchronous pipes in blocking tasks. Do not wait on a
    // canceled pipe read if a helper still holds its write end.
    runtime.shutdown_background();
    result
}

async fn wait_for_compose(
    mut command: tokio::process::Command,
    subcommand: ComposeSubcommand,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let (mut child, tree) = ProcessTree::spawn(command.kill_on_drop(true))
        .await
        .map_err(|error| format!("failed to spawn docker compose: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("docker compose stdout not captured")?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or("docker compose stderr not captured")?;
    let mut diagnostic = Vec::new();
    let execution = async {
        // Reap the direct child after both pipes close. If a helper still has
        // a pipe open, the original process group remains identifiable.
        tokio::try_join!(
            async { tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await },
            read_compose_diagnostic(&mut stderr, &mut diagnostic),
        )?;
        child.wait().await
    };
    let reason = match tokio::time::timeout_at(deadline, execution).await {
        Ok(Ok(status)) => {
            tree.complete();
            if status.success() {
                return Ok(());
            }
            return Err(compose_error(
                format!("docker compose {} failed ({status})", subcommand.as_arg()),
                &diagnostic,
            ));
        }
        Ok(Err(error)) => format!("failed to collect docker compose output: {error}"),
        Err(_) => format!(
            "docker compose {} timed out after {timeout:?}",
            subcommand.as_arg()
        ),
    };
    drop(stdout);
    drop(stderr);
    drop(tree);
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_millis(100), child.wait()).await;
    Err(compose_error(reason, &diagnostic))
}

const COMPOSE_DIAGNOSTIC_LIMIT: usize = 64 * 1024;

async fn read_compose_diagnostic(
    mut stderr: impl tokio::io::AsyncRead + Unpin,
    diagnostic: &mut Vec<u8>,
) -> io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        let read = stderr.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        // Keep a truncation sentinel byte and drain the rest to avoid blocking
        // the subprocess on a full stderr pipe.
        let remaining = (COMPOSE_DIAGNOSTIC_LIMIT + 1).saturating_sub(diagnostic.len());
        diagnostic.extend_from_slice(&buffer[..read.min(remaining)]);
    }
}

fn compose_error(mut reason: String, diagnostic: &[u8]) -> String {
    let truncated = diagnostic.len() > COMPOSE_DIAGNOSTIC_LIMIT;
    let diagnostic =
        String::from_utf8_lossy(&diagnostic[..diagnostic.len().min(COMPOSE_DIAGNOSTIC_LIMIT)]);
    if !diagnostic.trim().is_empty() {
        reason.push_str(": ");
        reason.push_str(diagnostic.trim());
    }
    if truncated {
        reason.push_str(" [diagnostic truncated]");
    }
    reason
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn compose_down_passes_project_and_directory_and_reports_failures() {
        use std::process::Command;
        let dir = tempdir().unwrap();
        let shell = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "docker"]);
            command
        };
        compose_down(
            shell(r#"pwd > cwd; printf '%s\n' "$@" > args"#),
            dir.path(),
            "project name",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("args")).unwrap(),
            "compose\n-p\nproject name\ndown\n"
        );
        let cwd = std::fs::read_to_string(dir.path().join("cwd")).unwrap();
        assert_eq!(Path::new(cwd.trim()), dir.path().canonicalize().unwrap());
        let err = compose_down(
            shell("echo 'engine offline' >&2; exit 17"),
            dir.path(),
            "test",
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            err.contains("17") && err.contains("engine offline"),
            "{err}"
        );
        let err = compose_down(
            shell("exec sleep 30"),
            dir.path(),
            "test",
            Duration::from_millis(30),
        )
        .unwrap_err();
        assert!(err.contains("timed out after 30ms"), "{err}");
        assert!(
            run_compose_down(&dir.path().join("missing"), "test")
                .unwrap_err()
                .contains("failed to spawn")
        );
    }

    #[test]
    fn compose_stop_and_start_keep_containers_and_name_the_failed_subcommand() {
        use std::process::Command;
        let dir = tempdir().unwrap();
        let shell = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script, "docker"]);
            command
        };
        for subcommand in [ComposeSubcommand::Stop, ComposeSubcommand::Start] {
            compose_run(
                shell(r#"printf '%s\n' "$@" > args"#),
                dir.path(),
                "project name",
                subcommand,
                Duration::from_secs(5),
            )
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.path().join("args")).unwrap(),
                format!("compose\n-p\nproject name\n{}\n", subcommand.as_arg())
            );
        }
        let err = compose_run(
            shell("echo 'engine offline' >&2; exit 3"),
            dir.path(),
            "test",
            ComposeSubcommand::Stop,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            err.contains("docker compose stop failed") && err.contains("engine offline"),
            "{err}"
        );
        let err = compose_run(
            shell("exec sleep 30"),
            dir.path(),
            "test",
            ComposeSubcommand::Start,
            Duration::from_millis(30),
        )
        .unwrap_err();
        assert!(
            err.contains("docker compose start timed out after 30ms"),
            "{err}"
        );
    }

    #[test]
    fn compose_deadline_covers_inherited_output_after_root_exits() {
        let dir = tempdir().unwrap();
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "echo 'fixture diagnostic' >&2; sleep 2 & exit 17"]);
        let start = std::time::Instant::now();
        let error =
            compose_down(cmd, dir.path(), "fixture", Duration::from_millis(80)).unwrap_err();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "elapsed={:?}",
            start.elapsed()
        );
        assert!(
            error.contains("timed out") && error.contains("fixture diagnostic"),
            "{error}"
        );
    }
}
