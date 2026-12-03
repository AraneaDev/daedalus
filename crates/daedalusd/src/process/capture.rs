use super::tree::ProcessTree;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

#[derive(Clone, Copy)]
pub(crate) enum Stream {
    Full,
    Drain,
    Truncate(usize),
    Limit { bytes: usize, message: &'static str },
}

pub(crate) enum CaptureError {
    Spawn(io::Error),
    Collect(io::Error),
    Deadline,
}

pub(crate) struct Capture {
    pub(crate) status: Result<ExitStatus, CaptureError>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) fn capture_sync(
    command: std::process::Command,
    timeout: Duration,
    stdout: Stream,
    stderr: Option<Stream>,
) -> io::Result<Capture> {
    let collect = move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let result = runtime.block_on(capture(command.into(), timeout, stdout, stderr));
        // A canceled Windows pipe read may still be using a blocking worker.
        runtime.shutdown_background();
        Ok(result)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        return std::thread::Builder::new()
            .spawn(collect)?
            .join()
            .map_err(|_| io::Error::other("process capture thread panicked"))?;
    }
    collect()
}

pub(crate) async fn capture(
    mut command: Command,
    timeout: Duration,
    stdout: Stream,
    stderr: Option<Stream>,
) -> Capture {
    let deadline = tokio::time::Instant::now() + timeout;
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if stderr.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut captured = Capture {
        status: Err(CaptureError::Deadline),
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    let (mut child, tree) = match ProcessTree::spawn(&mut command).await {
        Ok(started) => started,
        Err(error) => {
            captured.status = Err(CaptureError::Spawn(error));
            return captured;
        }
    };
    let execution = async {
        let stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("command stdout was not captured"))?;
        let stderr_pipe = child.stderr.take();
        // Drain output before reaping so a helper with an open pipe cannot
        // outlive the process group's identity.
        tokio::try_join!(
            read_stream(stdout_pipe, &mut captured.stdout, stdout),
            async {
                if let Some(policy) = stderr {
                    let pipe = stderr_pipe
                        .ok_or_else(|| io::Error::other("command stderr was not captured"))?;
                    read_stream(pipe, &mut captured.stderr, policy).await?;
                }
                Ok(())
            },
        )?;
        child.wait().await
    };
    captured.status = match tokio::time::timeout_at(deadline, execution).await {
        Ok(Ok(status)) => {
            tree.complete();
            return Capture {
                status: Ok(status),
                ..captured
            };
        }
        Ok(Err(error)) => Err(CaptureError::Collect(error)),
        Err(_) => Err(CaptureError::Deadline),
    };

    drop(tree);
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_millis(100), child.wait()).await;
    captured
}

async fn read_stream(
    mut input: impl AsyncRead + Unpin,
    output: &mut Vec<u8>,
    policy: Stream,
) -> io::Result<()> {
    match policy {
        Stream::Full => {
            input.read_to_end(output).await?;
        }
        Stream::Drain => {
            tokio::io::copy(&mut input, &mut tokio::io::sink()).await?;
        }
        Stream::Truncate(limit) => {
            // Retain a sentinel byte distinguishing truncation from an exact fit.
            (&mut input)
                .take((limit + 1) as u64)
                .read_to_end(output)
                .await?;
            tokio::io::copy(&mut input, &mut tokio::io::sink()).await?;
        }
        Stream::Limit { bytes, message } => {
            input.take((bytes + 1) as u64).read_to_end(output).await?;
            if output.len() > bytes {
                return Err(io::Error::other(message));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limited_output_accepts_the_exact_limit_and_rejects_one_more_byte() {
        let limit = Stream::Limit {
            bytes: 64 * 1024,
            message: "Command output exceeded 64 KiB",
        };
        let mut input = vec![b'x'; 64 * 1024];
        let mut output = Vec::new();
        read_stream(input.as_slice(), &mut output, limit)
            .await
            .unwrap();
        assert_eq!(output, input);
        input.push(b'x');
        output.clear();
        let error = read_stream(input.as_slice(), &mut output, limit)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Command output exceeded 64 KiB");
    }
}
