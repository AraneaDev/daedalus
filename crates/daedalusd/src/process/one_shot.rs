use super::tree::ProcessTree;
use daedalus_proto::rpc::{CommandOutput, MachineCommand};
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const LIMIT: usize = 64 * 1024;

// On cancellation tokio's kill_on_drop alone can leave a zombie until
// another process starts. Schedule a wait as soon as the request ends.
pub(super) struct Reap(pub(super) Option<tokio::process::Child>);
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

pub(super) fn launch(command: &MachineCommand) -> Command {
    let mut launch = Command::new(&command.argv[0]);
    launch
        .args(&command.argv[1..])
        .env_clear()
        .current_dir(&command.directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    launch.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        launch.env("SystemRoot", root);
    }
    launch
}

pub(crate) async fn run(command: MachineCommand) -> io::Result<CommandOutput> {
    let mut launch = launch(&command);
    let (child, tree) = ProcessTree::spawn(&mut launch).await?;
    let mut reap = Reap(Some(child));
    let child = reap.0.as_mut().unwrap();
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let deadline = Duration::from_secs(command.timeout_seconds.into());
    let result = tokio::time::timeout(deadline, async {
        tokio::try_join!(
            async {
                let status = child.wait().await;
                // Stop descendants before awaiting pipe EOF.
                drop(tree);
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
            // The timeout dropped the tree guard. Reap the direct child.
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

#[cfg(all(test, unix))]
mod owner_command_bound {
    use super::*;
    use nix::unistd::Pid;
    fn shell(script: &str) -> MachineCommand {
        MachineCommand {
            machine: "local".into(),
            directory: "/".into(),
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
        let mut pid = None;
        for _ in 0..100 {
            // Shell redirection creates the file before echo writes the PID.
            if let Ok(contents) = std::fs::read_to_string(&path)
                && let Some(line) = contents.strip_suffix('\n')
                && let Ok(raw) = line.parse::<i32>()
                && raw > 0
            {
                pid = Some(Pid::from_raw(raw));
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let pid = pid.expect("child did not write a complete positive PID before cancellation");
        for _ in 0..100 {
            if nix::sys::signal::kill(pid, None).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("cancelled command survived");
    }
}

#[cfg(test)]
mod owner_command_bound_tree {
    use super::*;
    use std::{env, fs, path::Path};

    const FIXTURE: &str = "process::one_shot::owner_command_bound_tree::fixture";

    // Run the same executable under a Unix process group or Windows job. A
    // locked file proves the descendant is alive even if its parent is gone.
    #[test]
    #[ignore = "subprocess fixture for one-shot command cleanup"]
    fn fixture() {
        if env::var_os("DAEDALUS_TEST_GRANDCHILD").is_some() {
            let lock = fs::File::create_new("child.lock").unwrap();
            lock.try_lock().unwrap();
            fs::write("ready", "").unwrap();
            std::thread::sleep(Duration::from_secs(20));
        } else if let Ok(size) = fs::read_to_string("stream-size") {
            use std::io::Write;
            let size: usize = size.parse().unwrap();
            let mut out = io::stdout().lock();
            out.write_all(&vec![b'O'; size]).unwrap();
            out.flush().unwrap();
            io::stderr().write_all(&vec![b'E'; size]).unwrap();
            std::process::exit(17);
        } else if Path::new("spawn-child").exists() {
            assert!(
                std::process::Command::new(env::current_exe().unwrap())
                    .args(["--ignored", "--exact", FIXTURE])
                    .env("DAEDALUS_TEST_GRANDCHILD", "1")
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }

    fn fixture_command(root: &Path, timeout_seconds: u32) -> MachineCommand {
        MachineCommand {
            machine: "local".into(),
            directory: root.to_str().unwrap().into(),
            argv: vec![
                env::current_exe().unwrap().to_str().unwrap().into(),
                "--ignored".into(),
                "--exact".into(),
                FIXTURE.into(),
            ],
            timeout_seconds,
        }
    }

    #[tokio::test]
    async fn captures_each_stream_and_status_with_and_without_truncation() {
        for size in [32, LIMIT * 3] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("stream-size"), size.to_string()).unwrap();
            let result = run(fixture_command(dir.path(), 10)).await.unwrap();
            assert_eq!(result.exit_code, Some(17));
            assert!(!result.timed_out);
            assert_eq!(result.stdout_truncated, size > LIMIT);
            assert_eq!(result.stderr_truncated, size > LIMIT);
            // The test harness prints its own short header on stdout.
            assert!(result.stdout.ends_with(&[b'O'; 32]));
            assert!(result.stdout.len() <= LIMIT);
            if size > LIMIT {
                assert_eq!(result.stdout.len(), LIMIT);
            }
            assert_eq!(result.stderr, vec![b'E'; size.min(LIMIT)]);
        }
    }

    async fn wait_until(mut done: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cancellation_and_timeout_release_the_descendant_lock() {
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            fs::write(root.join("spawn-child"), "").unwrap();
            let command = fixture_command(root, if cancel { 15 } else { 3 });
            let task = tokio::spawn(run(command));
            wait_until(|| root.join("ready").exists()).await;
            let lock = fs::File::options()
                .read(true)
                .write(true)
                .open(root.join("child.lock"))
                .unwrap();
            assert!(lock.try_lock().is_err());
            if cancel {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                assert!(task.await.unwrap().unwrap().timed_out);
            }
            wait_until(|| lock.try_lock().is_ok()).await;
        }
    }
}
