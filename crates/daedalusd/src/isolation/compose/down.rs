use crate::process::tree::ProcessTree;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const COMPOSE_DOWN_TIMEOUT: Duration = Duration::from_secs(15);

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
    let mut command = crate::background_command("docker");
    command.envs(workspace_env);
    compose_down(
        command,
        root_dir,
        compose_project_name,
        COMPOSE_DOWN_TIMEOUT,
    )
}

fn compose_down(
    mut cmd: std::process::Command,
    root_dir: &Path,
    compose_project_name: &str,
    timeout: Duration,
) -> Result<(), String> {
    cmd.arg("compose")
        .arg("-p")
        .arg(compose_project_name)
        .arg("down")
        .current_dir(root_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // The synchronous cleanup seam can be used by Tokio blocking workers or
    // directly by tests. Drive cancellable pipe reads without nesting runtimes.
    if tokio::runtime::Handle::try_current().is_ok() {
        return std::thread::Builder::new()
            .spawn(move || capture_compose(cmd, timeout))
            .map_err(|error| format!("failed to start docker compose capture: {error}"))?
            .join()
            .map_err(|_| "docker compose capture thread panicked".to_string())?;
    }
    capture_compose(cmd, timeout)
}

fn capture_compose(cmd: std::process::Command, timeout: Duration) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start docker compose capture: {error}"))?;
    let result = runtime.block_on(wait_for_compose(cmd.into(), timeout));
    // Windows wraps synchronous pipes in blocking tasks. Do not wait on a
    // canceled pipe read if a helper still holds its write end.
    runtime.shutdown_background();
    result
}

async fn wait_for_compose(
    mut command: tokio::process::Command,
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
                format!("docker compose down failed ({status})"),
                &diagnostic,
            ));
        }
        Ok(Err(error)) => format!("failed to collect docker compose output: {error}"),
        Err(_) => format!("docker compose down timed out after {timeout:?}"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[cfg(unix)]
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

    #[cfg(unix)]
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
