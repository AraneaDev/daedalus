use std::process::Command;

#[test]
fn machine_stream_requires_explicit_opt_in() {
    let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .args(["machine-command", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("--stream"));
}

#[cfg(target_os = "linux")]
mod unix {
    use daedalus_proto::{
        ClientMessage, Request, ResponsePayload, ServerMessage, read_frame,
        rpc::{StreamInput, StreamOutput},
        write_frame,
    };
    use nix::{libc, pty::openpty, unistd::setsid};
    use std::{fs::File, io::Write, os::fd::AsRawFd, process::Stdio, time::Duration};
    use tokio::{io::AsyncWriteExt, net::UnixListener, process::Command, time::timeout};

    #[tokio::test]
    async fn machine_stream_terminal_review_preserves_binary_pipes() {
        timeout(Duration::from_secs(10), run(true, false))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn machine_stream_no_controlling_terminal_declines() {
        timeout(Duration::from_secs(10), run(false, false))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn machine_stream_early_exit_drains_both_outputs() {
        timeout(Duration::from_secs(10), run(true, true))
            .await
            .unwrap();
    }

    async fn run(interactive: bool, early_exit: bool) {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let pty = openpty(None, None).unwrap();
        let mut tty = File::from(pty.master);
        let fd = pty.slave.as_raw_fd();
        let mut cli = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
        cli.env_remove("DAEDALUS_AUTH_TOKEN")
            .arg("--socket")
            .arg(&socket)
            .args([
                "machine-command",
                "--stream",
                "--machine",
                "test",
                "--",
                "/bin/cat",
                "$literal",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // SAFETY: Only create a session and assign its controlling terminal
        // before exec. The parent holds the slave fd throughout spawn.
        unsafe {
            cli.pre_exec(move || {
                setsid()?;
                if interactive && libc::ioctl(fd, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cli.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"test\n\xff\0").await.unwrap();
        let mut stdin = early_exit.then_some(stdin);
        let (mut client, _) = listener.accept().await.unwrap();
        let review = read_frame::<_, Request>(&mut client)
            .await
            .unwrap()
            .unwrap();
        let ClientMessage::ReviewMachineStream(command) = review.payload else {
            panic!()
        };
        assert_eq!(command.argv, ["/bin/cat", "$literal"]);
        let challenge = uuid::Uuid::new_v4();
        write_frame(
            &mut client,
            &ServerMessage::Response {
                id: review.id,
                result: Ok(ResponsePayload::MachineCommandReview { command, challenge }),
            },
        )
        .await
        .unwrap();
        if interactive {
            tty.write_all(b"test\n").unwrap();
            let confirm = read_frame::<_, Request>(&mut client)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                confirm.payload,
                ClientMessage::ConfirmMachineStream { challenge }
            );
            write_frame(
                &mut client,
                &ServerMessage::Response {
                    id: confirm.id,
                    result: Ok(ResponsePayload::Ok),
                },
            )
            .await
            .unwrap();
            let mut input = Vec::new();
            loop {
                match read_frame::<_, StreamInput>(&mut client)
                    .await
                    .unwrap()
                    .unwrap()
                {
                    StreamInput::Data(bytes) => {
                        input.extend(bytes);
                        write_frame(&mut client, &StreamOutput::InputReady)
                            .await
                            .unwrap();
                        if early_exit {
                            break;
                        }
                    }
                    StreamInput::Eof => break,
                    StreamInput::Cancel => panic!(),
                }
            }
            assert_eq!(input, b"test\n\xff\0");
            let expected = if early_exit {
                use nix::fcntl::{FcntlArg, fcntl};
                fcntl(child.stdout.as_ref().unwrap(), FcntlArg::F_SETPIPE_SZ(4096)).unwrap();
                vec![42; 32768]
            } else {
                input
            };
            for frame in [
                StreamOutput::Stdout(expected.clone()),
                StreamOutput::Stderr(vec![255, 0]),
                StreamOutput::Exit {
                    code: Some(17),
                    timed_out: false,
                },
            ] {
                write_frame(&mut client, &frame).await.unwrap();
            }
            drop(client);
            if let Some(mut pending) = stdin.take() {
                // An outstanding credit lets the sender write after the peer
                // closes, while the first stdout frame is still blocked.
                pending.write_all(b"more").await.unwrap();
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            let output = child.wait_with_output().await.unwrap();
            assert_eq!(output.status.code(), Some(17));
            assert_eq!(output.stdout, expected);
            assert_eq!(output.stderr, [255, 0]);
        } else {
            assert!(
                read_frame::<_, Request>(&mut client)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(!child.wait().await.unwrap().success());
        }
    }
}
