use std::{path::Path, process::Output, time::Duration};
use tokio::{process::Command, time::timeout};
use uuid::Uuid;

fn command(socket: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
    cmd.env_remove("DAEDALUS_AUTH_TOKEN")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .kill_on_drop(true);
    cmd
}

async fn run(socket: &Path, args: &[&str], code: i32) -> Output {
    let out = timeout(Duration::from_secs(10), command(socket, args).output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    out
}

async fn value(socket: &Path, args: &[&str]) -> String {
    String::from_utf8(run(socket, args, 0).await.stdout)
        .unwrap()
        .trim()
        .to_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn job_foreground_background() {
    use daedalusd::{
        server::DaemonServer,
        supervisor::{IsolationMode, Supervisor},
    };
    let dir = tempfile::tempdir().unwrap();
    let socket = &dir.path().join("cli.sock");
    let daemon = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        Supervisor::with_mode(IsolationMode::PgidFallback),
    )
    .await
    .unwrap();
    let (stop, done) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon.serve(async {
        let _ = done.await;
    }));
    let ws = value(
        socket,
        &[
            "workspace",
            "create",
            "Jobs",
            "--dir",
            dir.path().to_str().unwrap(),
        ],
    )
    .await;
    let script = r"printf 'a\000b\377'; exit 17";
    let foreground = run(socket, &["job", "run", &ws, "--", "sh", "-c", script], 17).await;
    let retained = std::str::from_utf8(&foreground.stderr).unwrap().trim();
    assert!(retained.starts_with("v1.local."));
    assert_eq!(
        run(socket, &["job", "collect", retained, "--remove"], 17)
            .await
            .stdout,
        foreground.stdout
    );
    run(
        socket,
        &["job", "run", &ws, "--background", "--remove", "--", "true"],
        2,
    )
    .await;
    for _ in 0..65 {
        let removed = run(socket, &["job", "run", &ws, "--remove", "--", "true"], 0).await;
        assert!(removed.stderr.is_empty());
    }
    #[cfg(target_os = "linux")]
    {
        let failed = command(
            socket,
            &["job", "run", &ws, "--remove", "--", "sh", "-c", script],
        )
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .await
        .unwrap();
        assert_eq!(failed.status.code(), Some(1));
        let hint = String::from_utf8(failed.stderr).unwrap();
        let id = hint
            .split_once(" job collect ")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        assert_eq!(
            run(socket, &["job", "collect", id, "--remove"], 17)
                .await
                .stdout,
            foreground.stdout
        );
    }
    let id = value(
        socket,
        &["job", "run", &ws, "--background", "--", "sh", "-c", script],
    )
    .await;
    run(socket, &["job", "wait", &id], 17).await;
    #[cfg(target_os = "linux")]
    {
        let failed = command(socket, &["job", "collect", &id, "--remove"])
            .stdout(std::fs::File::create("/dev/full").unwrap())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert_eq!(failed.status.code(), Some(1));
    }
    let collected = run(socket, &["job", "collect", &id, "--remove"], 17).await;
    assert_eq!(foreground.stdout, b"a\0b\xff");
    assert_eq!(foreground.stdout, collected.stdout);
    run(socket, &["job", "collect", &id], 1).await;

    // Interrupt just the CLI after it has delivered output, before process exit.
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut running = command(
        socket,
        &[
            "job",
            "run",
            &ws,
            "--remove",
            "--",
            "sh",
            "-c",
            "printf ready; exec sleep 60",
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    let mut first = [0; 5];
    timeout(
        Duration::from_secs(5),
        running.stdout.as_mut().unwrap().read_exact(&mut first),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&first, b"ready");
    interrupt_cli(&running);
    let detached = timeout(Duration::from_secs(5), running.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detached.status.code(), Some(130));
    let hint = String::from_utf8(detached.stderr).unwrap();
    let id = hint
        .split_once(" job collect ")
        .unwrap()
        .1
        .trim()
        .to_owned();
    run(socket, &["job", "wait", &id, "--timeout-seconds", "1"], 124).await;
    run(socket, &["job", "wait", &id, "--text", "ready"], 0).await;
    run(socket, &["job", "interrupt", &id], 0).await;
    let out = timeout(
        Duration::from_secs(5),
        command(socket, &["job", "collect", &id, "--remove"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.starts_with(b"ready"));
    run(socket, &["job", "collect", &id], 1).await;
    let id = value(
        socket,
        &[
            "job",
            "run",
            &ws,
            "--background",
            "--",
            "head",
            "-c",
            "600000",
            "/dev/zero",
        ],
    )
    .await;
    run(socket, &["job", "wait", &id], 0).await;
    for shared in [false, true] {
        let args = ["job", "collect", &id, "--remove"];
        let mut collect = if shared {
            let mut shell = Command::new("sh");
            shell
                .args([
                    "-c",
                    r#"exec "$@" 2>&1"#,
                    "sh",
                    env!("CARGO_BIN_EXE_daedalus-ctl"),
                    "--socket",
                ])
                .arg(socket)
                .args(args)
                .env_remove("DAEDALUS_AUTH_TOKEN")
                .kill_on_drop(true);
            shell
        } else {
            command(socket, &args)
        };
        let mut blocked = collect
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = blocked.stdout.take().unwrap();
        timeout(Duration::from_secs(5), pipe.read_u8())
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        interrupt_cli(&blocked);
        // Keep the pipe open without draining it until the CLI exits.
        let detached = timeout(Duration::from_secs(3), blocked.wait_with_output())
            .await
            .expect("stdout stalled")
            .unwrap();
        assert_eq!(detached.status.code(), Some(130));
        if !shared {
            assert!(String::from_utf8_lossy(&detached.stderr).contains(&id));
        }
        drop(pipe);
    }
    assert_eq!(
        run(socket, &["job", "collect", &id, "--remove"], 0)
            .await
            .stdout
            .len(),
        600000
    );
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn job_wait_boundaries() {
    use daedalus_proto::{
        ClientMessage, JobKey, JobPage, JobRequest, PaneId, Request, ResponsePayload,
        ServerMessage, read_frame, transport::IpcListener, write_frame,
    };
    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let socket = &listener.local_endpoint();
    let key = JobKey {
        instance: Uuid::new_v4(),
        job: Uuid::new_v4(),
        pane: PaneId::new(),
    };
    let server = tokio::spawn(async move {
        let mut legacy = true;
        loop {
            let mut stream = listener.accept().await.unwrap();
            let mut offset = 0;
            let mut info = serde_json::json!({
                "version": "1",
                "vt_backend": "test",
                "isolation_mode": "test",
            });
            if !legacy {
                info["daemon_epoch"] = serde_json::json!(key.instance);
                info["jobs_supported"] = true.into();
            }
            while let Some(Request { id, payload }) = read_frame(&mut stream).await.unwrap() {
                let response = match payload {
                    ClientMessage::Ping => {
                        ResponsePayload::Pong(serde_json::from_value(info.clone()).unwrap())
                    }
                    ClientMessage::Job(JobRequest::Run { .. }) if !legacy => {
                        ResponsePayload::JobStarted(key)
                    }
                    ClientMessage::Job(JobRequest::Read { key: target, after }) => {
                        assert_eq!((target, after), (key, offset));
                        let (bytes, turn) = match after {
                            0 => (b"ab".to_vec(), 5),
                            2 => (b"cd".to_vec(), 5),
                            4 => (b"ef".to_vec(), 7),
                            _ => panic!("read past match"),
                        };
                        let truncated = after == 4;
                        if truncated {
                            offset += 3;
                        }
                        offset += bytes.len() as u64;
                        ResponsePayload::JobPage(JobPage {
                            next: offset,
                            bytes,
                            truncated,
                            turn,
                            exit: truncated.then_some(Some(513)),
                        })
                    }
                    other => panic!("unexpected {other:?}"),
                };
                write_frame(
                    &mut stream,
                    &ServerMessage::Response {
                        id,
                        result: Ok(response),
                    },
                )
                .await
                .unwrap();
            }
            legacy = false;
        }
    });
    let workspace = Uuid::new_v4().to_string();
    let launch = ["job", "run", &workspace, "--background", "--", "true"];
    let unsupported = run(socket, &launch, 1).await;
    assert!(String::from_utf8_lossy(&unsupported.stderr).contains("does not support jobs"));
    let id = value(socket, &launch).await;
    assert!(id.starts_with("v1.local."));
    let stale = id.replace(&key.instance.to_string(), &Uuid::new_v4().to_string());
    let rejected = run(socket, &["job", "interrupt", &stale], 1).await;
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("another daemon instance"));
    let rejected = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .args(["job", "collect", &id])
        .env("DAEDALUS_SOCKET", "tcp://127.0.0.1:1")
        .output()
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("changed destination"));
    let error = run(socket, &["job", "wait", &id, "--regex", "["], 1).await;
    assert!(String::from_utf8_lossy(&error.stderr).contains("regex"));
    run(socket, &["job", "wait", &id, "--text", "bc"], 0).await;
    run(socket, &["job", "wait", &id, "--regex", "b[c]"], 0).await;
    assert_eq!(
        value(socket, &["job", "wait", &id, "--next-turn"]).await,
        "6"
    );
    let gap = run(socket, &["job", "wait", &id, "--text", "de"], 1).await;
    assert!(String::from_utf8_lossy(&gap.stderr).contains("truncated"));
    // The peer rejects Remove. A foreground gap must keep the ID available.
    let incomplete = run(
        socket,
        &["job", "run", &workspace, "--remove", "--", "true"],
        if cfg!(windows) { 513 } else { 1 },
    )
    .await;
    assert_eq!(incomplete.stdout, b"abcdef");
    assert!(
        String::from_utf8_lossy(&incomplete.stderr)
            .lines()
            .any(|line| line == id)
    );
    let wide = run(
        socket,
        &["job", "wait", &id],
        if cfg!(windows) { 513 } else { 1 },
    )
    .await;
    if !cfg!(windows) {
        assert!(String::from_utf8_lossy(&wide.stderr).contains("513"));
    }
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[cfg(unix)]
fn interrupt_cli(child: &tokio::process::Child) {
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id().unwrap() as i32),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn job_interrupt_stalled_rpc() {
    use daedalus_proto::{
        ClientMessage, JobKey, JobPage, JobRequest, PaneId, Request, ResponsePayload,
        ServerMessage, read_frame, transport::IpcListener, write_frame,
    };
    use std::process::Stdio;

    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let socket = &listener.local_endpoint();
    let key = JobKey {
        instance: Uuid::new_v4(),
        job: Uuid::new_v4(),
        pane: PaneId::new(),
    };
    let ws = Uuid::new_v4().to_string();
    let mut token = String::new();
    for case in ["run", "late", "interrupt", "remove"] {
        let args = match case {
            "interrupt" => vec!["job", "interrupt", &token],
            "remove" => vec!["job", "collect", &token, "--remove"],
            _ => vec!["job", "run", &ws, "--", "true"],
        };
        let cli = command(socket, &args)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        loop {
            let Request { id, payload } = timeout(Duration::from_secs(5), read_frame(&mut stream))
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let reply = match payload {
                ClientMessage::Ping => {
                    let info = serde_json::json!({
                        "version": "1",
                        "vt_backend": "test",
                        "isolation_mode": "test",
                        "daemon_epoch": key.instance,
                        "jobs_supported": true,
                    });
                    ResponsePayload::Pong(serde_json::from_value(info).unwrap())
                }
                ClientMessage::Job(JobRequest::Read { .. }) if case == "remove" => {
                    ResponsePayload::JobPage(JobPage {
                        next: 0,
                        bytes: vec![],
                        truncated: false,
                        turn: 0,
                        exit: Some(Some(0)),
                    })
                }
                ClientMessage::Job(request) => {
                    assert!(matches!(
                        (case, request),
                        ("run" | "late", JobRequest::Run { .. })
                            | ("interrupt", JobRequest::Interrupt(_))
                            | ("remove", JobRequest::Remove(_))
                    ));
                    interrupt_cli(&cli);
                    if case != "late" {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    write_frame(
                        &mut stream,
                        &ServerMessage::Response {
                            id,
                            result: Ok(ResponsePayload::JobStarted(key)),
                        },
                    )
                    .await
                    .unwrap();
                    break;
                }
                other => panic!("unexpected {other:?}"),
            };
            write_frame(
                &mut stream,
                &ServerMessage::Response {
                    id,
                    result: Ok(reply),
                },
            )
            .await
            .unwrap();
        }
        let out = timeout(Duration::from_secs(3), cli.wait_with_output())
            .await
            .expect(case)
            .unwrap();
        assert_eq!(out.status.code(), Some(130), "{out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        if case == "late" {
            token = stderr
                .split_once(" job collect ")
                .unwrap()
                .1
                .trim()
                .to_owned();
        } else {
            assert!(stderr.contains("unknown"), "{stderr}");
        }
        assert!(
            read_frame::<_, Request>(&mut stream)
                .await
                .unwrap()
                .is_none()
        );
    }
    timeout(Duration::from_secs(3), async {
        let cli = command(socket, &["job", "wait", &token, "--timeout-seconds", "1"])
            .env("DAEDALUS_AUTH_TOKEN", "test")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = listener.accept().await.unwrap();
        let request: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert!(matches!(
            request.payload,
            ClientMessage::Authenticate { .. }
        ));
        let out = cli.wait_with_output().await.unwrap();
        assert_eq!(out.status.code(), Some(124));
    })
    .await
    .expect("wait must time out during authentication");
}

#[cfg(unix)]
#[tokio::test]
async fn job_recovery_from_deep_directory_uses_relative_socket() {
    use daedalusd::{
        server::DaemonServer,
        supervisor::{IsolationMode, Supervisor},
    };
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("cli.sock");
    let daemon = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        Supervisor::with_mode(IsolationMode::PgidFallback),
    )
    .await
    .unwrap();
    let (stop, done) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(daemon.serve(async {
        let _ = done.await;
    }));
    let ws = value(
        &socket,
        &[
            "workspace",
            "create",
            "Depth",
            "--dir",
            dir.path().to_str().unwrap(),
        ],
    )
    .await;
    let deep = dir.path().join("d".repeat(130));
    std::fs::create_dir(&deep).unwrap();
    std::os::unix::fs::symlink(&socket, deep.join("rpc.sock")).unwrap();
    let output = command(
        Path::new("rpc.sock"),
        &["job", "run", &ws, "--background", "--", "printf", "hello"],
    )
    .current_dir(&deep)
    .output()
    .await
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    let id = String::from_utf8(output.stdout).unwrap();
    let collect = ["job", "collect", id.trim()];
    let wrong = command(Path::new("rpc.sock"), &collect)
        .current_dir(dir.path())
        .output()
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("changed destination"));
    let failed = command(
        Path::new("rpc.sock"),
        &["job", "wait", id.trim(), "--text", "missing"],
    )
    .current_dir(&deep)
    .output()
    .await
    .unwrap();
    let error = String::from_utf8(failed.stderr).unwrap();
    let hint = error
        .lines()
        .find(|line| line.starts_with("daedalus-ctl "))
        .unwrap();
    let words = shell_words::split(hint).unwrap();
    assert_eq!(&words[1..3], ["--socket", "rpc.sock"]);
    let recovered = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .args(&words[1..])
        .current_dir(&deep)
        .output()
        .await
        .unwrap();
    assert_eq!(recovered.stdout, b"hello", "{recovered:?}");
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
