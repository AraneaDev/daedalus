#![cfg(any(target_os = "linux", target_os = "macos"))]

use daedalus_proto::{
    ClientMessage, Request, ResponsePayload, ServerMessage, read_frame, transport::IpcStream,
    write_frame,
};
use daedalusd::supervisor::LiveCapabilities;
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{
    fs,
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{
    net::UnixStream,
    process::Command,
    time::{sleep, timeout},
};

fn daemon(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalusd"));
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("TOKIO_WORKER_THREADS", "2")
        .kill_on_drop(true);
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

async fn connect(path: &Path) -> IpcStream {
    let mut stream = IpcStream::connect(path).await.unwrap();
    let request = Request {
        id: 8,
        payload: ClientMessage::Authenticate {
            token: "temporary".into(),
        },
    };
    write_frame(&mut stream, &request).await.unwrap();
    assert!(matches!(
        read_frame(&mut stream).await.unwrap(),
        Some(ServerMessage::Response {
            id: 8,
            result: Ok(ResponsePayload::Ok)
        })
    ));
    stream
}

#[tokio::test]
async fn reload_republishes_missing_socket_and_shutdown_preserves_replacement() {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path();
    let socket = dir.join("session/daemon.sock");
    let log = dir.join("log");
    timeout(Duration::from_secs(40), async {
        let mut supervisor = daemon(dir)
            .env("DAEDALUS_AUTH_TOKEN", "temporary")
            .arg("--socket")
            .arg(&socket)
            .args(["--live-runner", "/bin/cat"])
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let pid = Pid::from_raw(supervisor.id().unwrap() as i32);
        while !socket.exists() {
            assert!(
                supervisor.try_wait().unwrap().is_none(),
                "{}",
                fs::read_to_string(&log).unwrap()
            );
            sleep(Duration::from_millis(25)).await;
        }
        let mut original = connect(&socket).await;
        let identity = socket.metadata().unwrap().ino();
        fs::remove_file(&socket).unwrap();

        // The lock still protects this session even though the public pathname vanished.
        let contender = daemon(dir)
            .arg("--socket")
            .arg(&socket)
            .args(["--live-runner", "/usr/bin/touch", "unexpected"])
            .output()
            .await
            .unwrap();
        assert!(!contender.status.success());
        assert!(!dir.join("unexpected").exists());
        kill(pid, Signal::SIGUSR2).unwrap();
        assert!(
            read_frame::<_, ServerMessage>(&mut original)
                .await
                .unwrap()
                .is_none()
        );
        assert_ne!(socket.metadata().unwrap().ino(), identity);
        let _replacement = connect(&socket).await;

        fs::remove_file(&socket).unwrap();
        fs::write(&socket, b"unrelated").unwrap();
        kill(pid, Signal::SIGINT).unwrap();
        assert!(supervisor.wait().await.unwrap().success());
        assert_eq!(fs::read(&socket).unwrap(), b"unrelated");
    })
    .await
    .unwrap_or_else(|_| panic!("{}", fs::read_to_string(log).unwrap()));
}

#[tokio::test]
async fn invalid_launch_never_publishes_a_socket() {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path();
    for (socket, command, reason) in [
        ("relative", "ok", "absolute socket"),
        ("shared/rpc", "ok", "private directory"),
        ("private/rpc", "", "needs a command"),
        ("private/rpc", "bad\0arg", "needs a command"),
    ] {
        let path = if socket == "relative" {
            socket.into()
        } else {
            dir.join(socket)
        };
        if socket == "shared/rpc" {
            fs::create_dir(dir.join("shared")).unwrap();
            fs::set_permissions(dir.join("shared"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let jobs = serde_json::json!([{"role":"runner","argv":[command]}]);
        let result = daemon(dir)
            .arg("--socket")
            .arg(&path)
            .arg("--live-panes")
            .arg(jobs.to_string())
            .output()
            .await
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
        assert!(!dir.join(path).exists());
    }
}

#[tokio::test]
async fn worker_rejects_an_empty_batch_before_binding() {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path();
    let socket = dir.join("rpc");
    let (parent, child) = std::os::unix::net::UnixStream::pair().unwrap();
    parent.set_nonblocking(true).unwrap();
    let mut parent = UnixStream::from_std(parent).unwrap();
    let worker = daemon(dir)
        .arg("--live-worker")
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    timeout(Duration::from_secs(10), async {
        let limits = LiveCapabilities::probe();
        write_frame(&mut parent, &(limits, 1usize, std::process::id()))
            .await
            .unwrap();
        let peer: LiveCapabilities = read_frame(&mut parent).await.unwrap().unwrap();
        limits.negotiate(peer, 1).unwrap();
        write_frame(&mut parent, &(dir, &socket, None::<String>))
            .await
            .unwrap();
        write_frame(
            &mut parent,
            &(0usize, Vec::<(daedalus_proto::PaneSummary, u32)>::new()),
        )
        .await
        .unwrap();
        let result = worker.wait_with_output().await.unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("Invalid live pane batch"),
            "{result:?}"
        );
        assert!(!socket.exists());
    })
    .await
    .unwrap();
}
