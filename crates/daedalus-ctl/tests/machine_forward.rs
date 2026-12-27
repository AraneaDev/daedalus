use std::process::Command;

#[test]
fn machine_forward_ports_only() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
            .arg("machine-forward")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["--help"]).status.success());
    for invalid in ["0", "0.0.0.0:8000", "localhost:8080", "65536"] {
        assert_eq!(
            run(&["--machine", "test", "--local", invalid, "--remote", "80"])
                .status
                .code(),
            Some(2)
        );
        assert_eq!(
            run(&["--machine", "test", "--local", "80", "--remote", invalid])
                .status
                .code(),
            Some(2)
        );
    }
}

use daedalus_proto::forward;
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::timeout,
};

#[tokio::test]
async fn machine_forward_loopback() {
    timeout(Duration::from_secs(15), async {
        let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = local.local_addr().unwrap();
        assert!(addr.ip().is_loopback());
        assert!(TcpListener::bind(addr).await.is_err());
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        let (mut client, mut server) = tokio::io::duplex(65536);
        let (status, mut active) = watch::channel(0);
        let exercise = async {
            let _slow = TcpStream::connect(addr).await.unwrap();
            let (mut flood, peer) = target.accept().await.unwrap();
            assert!(peer.ip().is_loopback());
            let mut other = TcpStream::connect(addr).await.unwrap();
            let (mut echo, _) = target.accept().await.unwrap();
            active.wait_for(|count| *count == 2).await.unwrap();
            let flood = async {
                let bytes = vec![42; 32768];
                while flood.write_all(&bytes).await.is_ok() {}
            };
            let exchange = async {
                let sent = [0, 255, 1, 2];
                other.write_all(&sent).await.unwrap();
                other.shutdown().await.unwrap();
                let mut data = vec![];
                echo.read_to_end(&mut data).await.unwrap();
                echo.write_all(&data).await.unwrap();
                echo.shutdown().await.unwrap();
                let mut got = vec![];
                other.read_to_end(&mut got).await.unwrap();
                assert_eq!(sent.as_slice(), got);
            };
            tokio::join!(flood, exchange);
            active.wait_for(|count| *count == 0).await.unwrap();
        };
        tokio::select! {
            result=forward::listen(&mut client,local,status)=>panic!("{result:?}"),
            result=forward::serve(&mut server,port,||true)=>panic!("{result:?}"),
            _=exercise=>{}
        }
        TcpListener::bind(addr).await.unwrap();
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn machine_forward_rejects_malformed_frames() {
    use daedalus_proto::{
        rpc::{ForwardFrame, STREAM_CHUNK, STREAM_FRAME_LIMIT},
        write_frame,
    };
    for frame in [
        ForwardFrame::Data(1, vec![]),
        ForwardFrame::Data(1, vec![1; STREAM_CHUNK + 1]),
        ForwardFrame::Data(1, vec![1; STREAM_FRAME_LIMIT + 1]),
        ForwardFrame::Open(1),
    ] {
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        let (mut client, mut server) = tokio::io::duplex(65536);
        write_frame(&mut client, &ForwardFrame::Open(1))
            .await
            .unwrap();
        write_frame(&mut client, &frame).await.unwrap();
        let result = timeout(
            Duration::from_secs(2),
            forward::serve(&mut server, port, || true),
        )
        .await
        .unwrap();
        assert!(result.is_err());
    }
}

#[tokio::test]
async fn machine_forward_capacity_and_stop() {
    use daedalus_proto::{read_frame, rpc::ForwardFrame, write_frame};
    timeout(Duration::from_secs(5), async {
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        let (mut client, mut server) = tokio::io::duplex(65536);
        let exercise = async {
            let mut active = Vec::new();
            for id in 1..=16 {
                write_frame(&mut client, &ForwardFrame::Open(id))
                    .await
                    .unwrap();
                active.push(target.accept().await.unwrap().0);
            }
            write_frame(&mut client, &ForwardFrame::Open(17))
                .await
                .unwrap();
            assert!(matches!(
                read_frame(&mut client).await.unwrap(),
                Some(ForwardFrame::Close(17))
            ));
            write_frame(&mut client, &ForwardFrame::Stop).await.unwrap();
            for mut peer in active {
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            }
        };
        let ((), result) = tokio::join!(exercise, forward::serve(&mut server, port, || true));
        result.unwrap();
    })
    .await
    .unwrap()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn machine_forward_requires_terminal_and_reports_collision() {
    use daedalus_proto::{
        ClientMessage, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
    };
    use nix::{libc, pty::openpty, unistd::setsid};
    use std::{fs::File, io::Write, os::fd::AsRawFd, process::Stdio};
    use tokio::{net::UnixListener, process::Command};

    timeout(Duration::from_secs(10), async {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let local = occupied.local_addr().unwrap().port();
        for interactive in [false, true] {
            let pty = openpty(None, None).unwrap();
            let mut tty = File::from(pty.master);
            let fd = pty.slave.as_raw_fd();
            let mut cli = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
            cli.env_remove("DAEDALUS_AUTH_TOKEN")
                .arg("--socket")
                .arg(&socket)
                .args([
                    "machine-forward",
                    "--machine",
                    "test",
                    "--local",
                    &local.to_string(),
                    "--remote",
                    "80",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            // SAFETY: Create a session and assign a controlling terminal before
            // exec. The parent holds the slave fd throughout spawn.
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
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"test\n")
                .await
                .unwrap();
            let (mut client, _) = listener.accept().await.unwrap();
            let review = read_frame::<_, Request>(&mut client)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                review.payload,
                ClientMessage::ReviewForward {
                    machine: "test".into(),
                    local,
                    remote: 80
                }
            );
            let challenge = uuid::Uuid::new_v4();
            write_frame(
                &mut client,
                &ServerMessage::Response {
                    id: review.id,
                    result: Ok(ResponsePayload::ForwardReview {
                        challenge,
                        local,
                        remote: 80,
                    }),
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
                assert_eq!(confirm.payload, ClientMessage::ConfirmForward { challenge });
                write_frame(
                    &mut client,
                    &ServerMessage::Response {
                        id: confirm.id,
                        result: Ok(ResponsePayload::Ok),
                    },
                )
                .await
                .unwrap();
            }
            assert!(
                read_frame::<_, Request>(&mut client)
                    .await
                    .unwrap()
                    .is_none()
            );
            let output = child.wait_with_output().await.unwrap();
            assert!(!output.status.success());
            let error = String::from_utf8_lossy(&output.stderr);
            if interactive {
                assert!(error.contains(&format!("Cannot bind 127.0.0.1:{local}")));
            } else {
                assert!(error.contains("controlling terminal"));
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machine_forward_sustained_echo() {
    timeout(Duration::from_secs(20), async {
        let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = local.local_addr().unwrap();
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        let (client, server) = tokio::io::duplex(512 * 1024);
        let (status, _active) = watch::channel(0);
        let exercise = async {
            let mut socket = TcpStream::connect(addr).await.unwrap();
            let (mut reader, mut writer) = socket.split();
            let (mut echo, _) = target.accept().await.unwrap();
            let (mut requests, mut replies) = echo.split();
            let copy = tokio::io::copy(&mut requests, &mut replies);
            let transfer = async {
                let mut sent = vec![0u8; 4 * 1024 * 1024];
                let mut got = vec![0u8; sent.len()];
                for iteration in [1, 2] {
                    for (n, byte) in sent.iter_mut().enumerate() {
                        *byte = (n as u8).wrapping_add(iteration);
                    }
                    tokio::try_join!(writer.write_all(&sent), reader.read_exact(&mut got)).unwrap();
                    assert!(sent == got);
                }
            };
            tokio::select! {
                result = copy => panic!("Echo ended early {result:?}"),
                _ = transfer => {}
            }
        };
        tokio::select! {
            result = forward::listen(client, local, status) => panic!("{result:?}"),
            result = forward::serve(server, port, || true) => panic!("{result:?}"),
            _ = exercise => {}
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn machine_forward_churn_during_duplex_traffic() {
    timeout(Duration::from_secs(8), async {
        let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = local.local_addr().unwrap();
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        // Force partial writes on both sides while Open and Close compete
        // for the same bounded queues as Data and Ready.
        let (client, server) = tokio::io::duplex(128);
        let (status, mut active) = watch::channel(0);
        let exercise = async move {
            let mut socket = TcpStream::connect(addr).await.unwrap();
            let (mut established, _) = target.accept().await.unwrap();
            drop(target);
            let churn = async {
                let mut pending = Vec::new();
                for _ in 0..15 {
                    pending.push(TcpStream::connect(addr).await.unwrap());
                }
                for mut rejected in pending {
                    let result = rejected.read(&mut [0]).await;
                    assert!(matches!(result, Ok(0) | Err(_)));
                }
                active.wait_for(|count| *count == 1).await.unwrap();
            };
            let (mut rx, mut tx) = socket.split();
            let (mut target_rx, mut target_tx) = established.split();
            let data = vec![19; 512 * 1024];
            let reply = vec![247; data.len()];
            let mut got = vec![0; data.len()];
            let mut received = vec![0; data.len()];
            let exchange = async {
                tokio::try_join!(
                    tx.write_all(&data),
                    target_rx.read_exact(&mut received),
                    target_tx.write_all(&reply),
                    rx.read_exact(&mut got)
                )
                .unwrap();
                assert!(got == reply && received == data);
            };
            tokio::join!(exchange, churn);
        };
        tokio::select! {
            result = forward::listen(client, local, status) => panic!("{result:?}"),
            result = forward::serve(server, port, || true) => panic!("{result:?}"),
            _ = exercise => {}
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn machine_forward_bounds_unread_rejections() {
    use daedalus_proto::{CodecError, rpc::ForwardFrame, write_frame};
    timeout(Duration::from_secs(3), async {
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = target.local_addr().unwrap().port();
        let (mut client, server) = tokio::io::duplex(128);
        let flood = async {
            let mut active = Vec::new();
            for id in 1..=16 {
                write_frame(&mut client, &ForwardFrame::Open(id)).await.unwrap();
                active.push(target.accept().await.unwrap().0);
            }
            // Keep opening streams while refusing to read any Close responses.
            for id in 17..=128 {
                write_frame(&mut client, &ForwardFrame::Open(id)).await.unwrap();
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            result = forward::serve(server, port, || true) => {
                assert!(matches!(result, Err(CodecError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidData));
            }
            _ = flood => unreachable!(),
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn machine_forward_idle_then_silent_relay_loss() {
    use daedalus_proto::CodecError;
    let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = local.local_addr().unwrap();
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = target.local_addr().unwrap().port();
    let (client, mut left) = tokio::io::duplex(65536);
    let (mut right, server) = tokio::io::duplex(65536);
    let (status, active) = watch::channel(0);
    let listen = tokio::spawn(forward::listen(client, local, status));
    let serve = tokio::spawn(forward::serve(server, port, || true));
    let exercise = async {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        let (mut peer, _) = target.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(11)).await;
        socket.write_all(b"x").await.unwrap();
        assert_eq!(peer.read_u8().await.unwrap(), b'x');
        (socket, peer)
    };
    let (mut socket, mut peer) = tokio::select! {
        result = tokio::io::copy_bidirectional(&mut left, &mut right) => panic!("early exit {result:?}"),
        result = timeout(Duration::from_secs(14), exercise) => result.unwrap(),
    };
    // Stop relaying without closing either transport or filling its write buffer.
    timeout(Duration::from_secs(12), async {
        for task in [listen, serve] {
            assert!(matches!(task.await.unwrap(), Err(CodecError::Io(error)) if error.kind() == std::io::ErrorKind::TimedOut));
        }
        assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        assert!(active.has_changed().is_err());
        TcpListener::bind(addr).await.unwrap();
    }).await.unwrap();
}
