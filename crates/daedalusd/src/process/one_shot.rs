use daedalus_proto::rpc::{CommandOutput, MachineCommand};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const LIMIT: usize = 64 * 1024;

// Dropping the request on disconnect or shutdown must also stop the group.
struct Group(Pid);
impl Drop for Group {
    fn drop(&mut self) {
        let _ = killpg(self.0, Signal::SIGKILL);
    }
}

// On cancellation tokio's kill_on_drop alone can leave a zombie until
// another process starts. Schedule a wait as soon as the request ends.
struct Reap(Option<tokio::process::Child>);
impl Drop for Reap {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take()
            && child.id().is_some()
        {
            let _ = child.start_kill();
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
    }
}

async fn drain(mut reader: impl AsyncRead + Unpin, bytes: &mut Vec<u8>) -> io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        let n = reader.read(&mut buffer).await?;
        if n == 0 {
            return Ok(());
        }
        // Continue draining both pipes even when the response is full.
        bytes.extend_from_slice(&buffer[..n.min(LIMIT + 1 - bytes.len())]);
    }
}

pub(crate) async fn run(command: MachineCommand) -> io::Result<CommandOutput> {
    let child = Command::new(&command.argv[0])
        .args(&command.argv[1..])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let mut reap = Reap(Some(child));
    let child = reap.0.as_mut().unwrap();
    let group = Group(Pid::from_raw(child.id().unwrap() as i32));
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let deadline = Duration::from_secs(command.timeout_seconds.into());
    let result = tokio::time::timeout(deadline, async {
        tokio::try_join!(
            async {
                let status = child.wait().await;
                // Stop remaining group members before awaiting pipe EOF.
                drop(group);
                status
            },
            drain(out, &mut stdout),
            drain(err, &mut stderr),
        )
    })
    .await;
    let (exit_code, timed_out) = match result {
        Ok(status) => (status?.0.code(), false),
        Err(_) => {
            // The timeout dropped the group guard. Reap the direct child.
            child.wait().await?;
            (None, true)
        }
    };
    let stdout_truncated = stdout.len() > LIMIT;
    let stderr_truncated = stderr.len() > LIMIT;
    stdout.truncate(LIMIT);
    stderr.truncate(LIMIT);
    Ok(CommandOutput {
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
        timed_out,
        exit_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shell(script: &str) -> MachineCommand {
        MachineCommand {
            machine: "local".into(),
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            timeout_seconds: 3,
        }
    }

    #[tokio::test]
    async fn separates_pipes_without_a_terminal() {
        let output = run(shell("test ! -t 0 && printf out; printf err >&2; exit 17"))
            .await
            .unwrap();
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
        assert_eq!(output.exit_code, Some(17));
        assert!(!output.timed_out);
    }

    #[tokio::test]
    async fn drains_overflow_and_bounds_both_streams() {
        let output = run(shell(
            "head -c 200000 /dev/zero; head -c 200000 /dev/zero >&2",
        ))
        .await
        .unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(output.stdout_truncated && output.stderr_truncated);
        assert_eq!((output.stdout.len(), output.stderr.len()), (LIMIT, LIMIT));
    }

    #[tokio::test]
    async fn timeout_preserves_partial_output() {
        let mut command = shell("printf started; sleep 20");
        command.timeout_seconds = 1;
        let output = run(command).await.unwrap();
        assert!(output.timed_out);
        assert_eq!(output.stdout, b"started");
        assert_eq!(output.exit_code, None);
    }

    #[tokio::test]
    async fn cancelling_request_stops_child() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pid");
        let mut command = shell("echo $$ > \"$1\"; exec sleep 20");
        command
            .argv
            .extend(["sh".into(), path.display().to_string()]);
        let task = tokio::spawn(run(command));
        for _ in 0..100 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let pid = Pid::from_raw(
            std::fs::read_to_string(path)
                .unwrap()
                .trim()
                .parse()
                .unwrap(),
        );
        for _ in 0..100 {
            if nix::sys::signal::kill(pid, None).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("cancelled command survived");
    }
}
