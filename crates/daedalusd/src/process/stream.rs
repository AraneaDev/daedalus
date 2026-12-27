use super::{one_shot, tree::ProcessTree};
use daedalus_proto::{
    CodecError, read_frame_with_limit,
    rpc::{MachineCommand, STREAM_CHUNK, STREAM_FRAME_LIMIT, StreamInput, StreamOutput},
    write_frame,
};
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};

async fn pump(
    mut pipe: impl AsyncRead + Unpin,
    frame: fn(Vec<u8>) -> StreamOutput,
    out: &mpsc::Sender<StreamOutput>,
) -> io::Result<()> {
    let mut buffer = vec![0; STREAM_CHUNK];
    loop {
        let n = pipe.read(&mut buffer).await?;
        if n == 0 {
            return Ok(());
        }
        out.send(frame(buffer[..n].to_vec()))
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
    }
}

pub(crate) async fn run(
    command: MachineCommand,
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<(), CodecError> {
    let limit = Duration::from_secs(command.timeout_seconds.into());
    let mut launch = one_shot::launch(&command);
    launch.stdin(Stdio::piped());
    let (child, tree) = ProcessTree::spawn(&mut launch).await?;
    let mut reap = one_shot::Reap(Some(child));
    let child = reap.0.as_mut().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (mut reader, mut writer) = tokio::io::split(stream);
    // Two queued frames plus the writer and one per pipe. Input is
    // credit-limited so cancellation remains readable during backpressure.
    let (out, mut output) = mpsc::channel(2);
    let (input, mut data) = mpsc::channel(1);
    let receive = async {
        let mut eof = false;
        while let Some(frame) =
            read_frame_with_limit::<_, StreamInput>(&mut reader, STREAM_FRAME_LIMIT).await?
        {
            if eof || matches!(frame, StreamInput::Cancel) {
                break;
            }
            eof = matches!(frame, StreamInput::Eof);
            if input.try_send(frame).is_err() {
                break;
            }
        }
        Ok(())
    };
    let feed = async {
        while let Some(StreamInput::Data(bytes)) = data.recv().await {
            if let Err(error) = stdin.write_all(&bytes).await {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    break;
                }
                return Err(CodecError::Io(error));
            }
            if out.send(StreamOutput::InputReady).await.is_err() {
                break;
            }
        }
        drop(stdin);
        std::future::pending().await
    };
    let finish = async {
        let wait = async {
            let status = timeout(limit, child.wait()).await;
            // Release descendants and their pipe handles before awaiting EOF.
            drop(tree);
            match status {
                Ok(status) => Ok::<_, io::Error>((status?.code(), false)),
                Err(_) => {
                    child.wait().await?;
                    Ok((None, true))
                }
            }
        };
        let ((code, timed_out), (), ()) = tokio::try_join!(
            wait,
            pump(stdout, StreamOutput::Stdout, &out),
            pump(stderr, StreamOutput::Stderr, &out),
        )?;
        let _ = out.send(StreamOutput::Exit { code, timed_out }).await;
        std::future::pending().await
    };
    let send = async {
        while let Some(frame) = output.recv().await {
            write_frame(&mut writer, &frame).await?;
            if matches!(frame, StreamOutput::Exit { .. }) {
                break;
            }
        }
        Ok(())
    };
    tokio::select! {
        result = receive => result,
        result = feed => result,
        result = finish => result,
        result = send => result,
        // A peer may never finish reading even the first frame.
        _ = tokio::time::sleep(limit + Duration::from_secs(1)) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::read_frame;
    use std::{env, fs, path::Path};
    use tokio::io::duplex;

    const FIXTURE: &str = "process::stream::tests::fixture";
    const READY: &[u8] = b"\0\xffready";

    #[test]
    #[ignore = "subprocess fixture for command streaming"]
    fn fixture() {
        use std::io::{IsTerminal, Read, Write};
        if env::var_os("DAEDALUS_STREAM_TEST_DESCENDANT").is_some() {
            let lock = fs::File::create_new("child.lock").unwrap();
            lock.try_lock().unwrap();
            io::stderr().write_all(READY).unwrap();
            std::thread::sleep(Duration::from_secs(20));
        } else if Path::new("spawn-child").exists() {
            std::process::Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", FIXTURE])
                .env("DAEDALUS_STREAM_TEST_DESCENDANT", "1")
                .status()
                .unwrap();
        } else if Path::new("marker").exists() {
            assert!(!io::stdin().is_terminal());
            assert!(!io::stdout().is_terminal());
            assert!(!io::stderr().is_terminal());
            let mut out = io::stdout().lock();
            out.write_all(READY).unwrap();
            out.flush().unwrap();
            let mut input = Vec::new();
            io::stdin().read_to_end(&mut input).unwrap();
            io::stderr().write_all(&input).unwrap();
            out.write_all(&input).unwrap();
            out.flush().unwrap();
            std::process::exit(17);
        }
    }

    fn fixture_command(root: &Path, timeout_seconds: u32) -> MachineCommand {
        MachineCommand {
            machine: "test".into(),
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

    #[cfg(target_os = "linux")]
    fn shell(root: &std::path::Path, script: &str) -> MachineCommand {
        MachineCommand {
            machine: "test".into(),
            directory: root.display().to_string(),
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            timeout_seconds: 5,
        }
    }

    #[tokio::test]
    async fn machine_stream_binary_portable() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("marker"), b"").unwrap();
        let cmd = fixture_command(root.path(), 10);
        let (mut client, mut server) = duplex(1024);
        let task = tokio::spawn(async move { run(cmd, &mut server).await });
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let sent = [0, 255, 13, 10].repeat(32768);
        let mut chunks = sent.chunks(STREAM_CHUNK);
        let mut started = false;
        loop {
            match read_frame::<_, StreamOutput>(&mut client)
                .await
                .unwrap()
                .unwrap()
            {
                StreamOutput::Stdout(data) if !started => {
                    // Ignore the test harness header, then send the first
                    // input chunk only once we see the fixture's marker.
                    stdout.extend(data);
                    if !stdout.ends_with(READY) {
                        continue;
                    }
                    stdout.clear();
                    started = true;
                }
                StreamOutput::InputReady => (),
                StreamOutput::Stdout(data) => {
                    stdout.extend(data);
                    continue;
                }
                StreamOutput::Stderr(data) => {
                    stderr.extend(data);
                    continue;
                }
                StreamOutput::Exit { code, timed_out } => {
                    assert_eq!((code, timed_out), (Some(17), false));
                    break;
                }
            }
            let frame = chunks
                .next()
                .map_or(StreamInput::Eof, |data| StreamInput::Data(data.to_vec()));
            write_frame(&mut client, &frame).await.unwrap();
        }
        assert!(started);
        assert_eq!(stdout, sent);
        assert_eq!(stderr, sent);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn machine_stream_rejects_oversized_prefix_and_chunk() {
        let header = (STREAM_FRAME_LIMIT as u32 + 1).to_be_bytes();
        assert!(matches!(
            read_frame_with_limit::<_, StreamInput>(&mut header.as_slice(), STREAM_FRAME_LIMIT)
                .await,
            Err(CodecError::FrameTooLarge(_))
        ));
        let frame =
            daedalus_proto::encode_frame(&StreamInput::Data(vec![0; STREAM_CHUNK + 1])).unwrap();
        assert!(matches!(
            read_frame_with_limit::<_, StreamInput>(&mut frame.as_ref(), STREAM_FRAME_LIMIT).await,
            Err(CodecError::Decode(_))
        ));
    }

    #[tokio::test]
    async fn machine_stream_timeout_drains_then_exits_once_portable() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("spawn-child"), b"").unwrap();
        let cmd = fixture_command(root.path(), 3);
        let (mut client, mut server) = duplex(1024);
        let task = tokio::spawn(async move { run(cmd, &mut server).await });
        let mut stderr = Vec::new();
        let mut lock = None;
        loop {
            match read_frame::<_, StreamOutput>(&mut client)
                .await
                .unwrap()
                .unwrap()
            {
                StreamOutput::Stdout(_) => {} // Test harness headers.
                StreamOutput::Stderr(data) => {
                    stderr.extend(data);
                    if stderr == READY {
                        let file = fs::File::options()
                            .read(true)
                            .write(true)
                            .open(root.path().join("child.lock"))
                            .unwrap();
                        assert!(file.try_lock().is_err());
                        lock = Some(file);
                    }
                }
                StreamOutput::Exit {
                    code: None,
                    timed_out: true,
                } => break,
                _ => panic!("unexpected stream response"),
            }
        }
        assert_eq!(stderr, READY);
        assert!(
            read_frame::<_, StreamOutput>(&mut client)
                .await
                .unwrap()
                .is_none()
        );
        task.await.unwrap().unwrap();
        let lock = lock.unwrap();
        timeout(Duration::from_secs(5), async {
            while lock.try_lock().is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn machine_stream_slow_reader() {
        let root = tempfile::tempdir().unwrap();
        let cmd = shell(
            root.path(),
            "exec 3>lock; flock 3; sleep 20 & touch ready; yes",
        );
        let (mut client, mut server) = duplex(128);
        let task = tokio::spawn(async move { run(cmd, &mut server).await });
        write_frame(&mut client, &StreamInput::Data(vec![1; STREAM_CHUNK]))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !root.path().join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let lock = std::fs::File::open(root.path().join("lock")).unwrap();
        assert!(lock.try_lock().is_err());
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while lock.try_lock().is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
