#![cfg(target_os = "linux")]

use daedalus_proto::{
    ClientMessage, PaneId, Request, ResponsePayload, ServerMessage, read_frame,
    transport::IpcStream, write_frame,
};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::os::unix::fs::PermissionsExt;
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

async fn request(client: &mut IpcStream, payload: ClientMessage) -> ResponsePayload {
    write_frame(client, &Request { id: 1, payload })
        .await
        .unwrap();
    let Some(ServerMessage::Response { id: 1, result }) = read_frame(client).await.unwrap() else {
        panic!("expected reply")
    };
    result.unwrap()
}

async fn connect(socket: &Path) -> IpcStream {
    let mut client = IpcStream::connect(socket).await.unwrap();
    assert_eq!(
        request(
            &mut client,
            ClientMessage::Authenticate {
                token: "test-session-only".into()
            }
        )
        .await,
        ResponsePayload::Ok
    );
    client
}

async fn pane(client: &mut IpcStream) -> PaneId {
    let ResponsePayload::Workspaces(workspaces) =
        request(client, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace")
    };
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].panes.len(), 1);
    workspaces[0].panes[0].id
}

async fn screen(client: &mut IpcStream, pane_id: PaneId, needle: &str) -> String {
    loop {
        let ResponsePayload::Snapshot(frame) =
            request(client, ClientMessage::GetSnapshot { pane_id }).await
        else {
            panic!("expected screen")
        };
        let text = frame
            .rows_data
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        if text.contains(needle) {
            return text;
        }
        sleep(Duration::from_millis(40)).await;
    }
}

async fn until(log: &Path, needle: &str) {
    timeout(Duration::from_secs(18), async {
        while !fs::read_to_string(log).unwrap().contains(needle) {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {needle}: {}", fs::read_to_string(log).unwrap()));
}

#[tokio::test]
async fn failed_candidate_keeps_socket_then_success_keeps_screen_pid_and_one_reconnect() {
    timeout(Duration::from_secs(60), handoff()).await.unwrap();
}

#[tokio::test]
async fn impossible_socket_path_rejected_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .current_dir(dir.path())
        .arg("--socket")
        .arg(dir.path().join("x".repeat(120)))
        .args(["--live-runner", "/bin/sh", "-c", "touch started"])
        .output()
        .await
        .unwrap();
    assert!(!result.status.success());
    assert!(!dir.path().join("started").exists());
}

async fn handoff() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let socket = dir.join("session/daemon.sock");
    let log = dir.join("output");
    let executable = dir.join("daedalusd");
    let program = env!("CARGO_BIN_EXE_daedalusd");
    fs::copy(program, &executable).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut parent=Command::new(&executable).current_dir(dir)
        .env_clear().env("PATH","/usr/bin:/bin").env("HOME",dir)
        .env("DAEDALUS_AUTH_TOKEN","test-session-only")
        .arg("--socket").arg(&socket).args(["--live-runner","/bin/sh","-c",
        "echo $$ >> starts; echo BEFORE-$$; while [ ! -e proceed ]; do sleep 0.05; done; echo DURING-$$; read line; echo AFTER-$$-$line; exec sleep 90"])
        .stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap()).kill_on_drop(true).spawn().unwrap();
    let pid = Pid::from_raw(parent.id().unwrap() as i32);
    until(&log, "ready, daemon").await;
    let mut client = connect(&socket).await;
    let id = pane(&mut client).await;
    screen(&mut client, id, "BEFORE-").await;
    let starts = fs::read_to_string(dir.join("starts")).unwrap();
    let job = starts.trim().parse::<i32>().unwrap();
    let before = fs::read_to_string(&log).unwrap();
    let old_daemon = before
        .lines()
        .find(|line| line.contains("ready, daemon"))
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap()
        .parse::<u32>()
        .unwrap();

    fs::remove_file(&executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Keeping active daemon").await;
    assert_eq!(pane(&mut client).await, id);
    fs::write(&log, "").unwrap();

    // A replacement that cannot speak the protocol never receives the public path.
    fs::copy("/bin/false", dir.join("broken")).unwrap();
    fs::rename(dir.join("broken"), &executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Keeping active daemon").await;
    assert_eq!(pane(&mut client).await, id);
    assert_eq!(pane(&mut connect(&socket).await).await, id);
    kill(Pid::from_raw(job), None).unwrap();

    fs::copy(program, dir.join("replacement")).unwrap();
    fs::set_permissions(dir.join("replacement"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(dir.join("replacement"), &executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    fs::write(dir.join("proceed"), "").unwrap();
    until(&log, "Live daemon ready").await;
    assert!(!Path::new(&format!("/proc/{old_daemon}")).exists());
    assert!(
        read_frame::<_, ServerMessage>(&mut client)
            .await
            .unwrap()
            .is_none()
    );
    let mut replacement = connect(&socket).await;
    assert_eq!(pane(&mut replacement).await, id);
    let response = request(
        &mut replacement,
        ClientMessage::SendInput {
            pane_id: id,
            data: b"continue\r".to_vec(),
        },
    )
    .await;
    assert_eq!(response, ResponsePayload::Ok);
    let frame = screen(&mut replacement, id, &format!("AFTER-{job}-continue")).await;
    assert!(
        frame.contains(&format!("BEFORE-{job}")) && frame.contains(&format!("DURING-{job}")),
        "{frame}"
    );
    assert_eq!(fs::read_to_string(dir.join("starts")).unwrap(), starts);
    kill(Pid::from_raw(job), None).unwrap();
    let worker = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("Live daemon ready "))
        .unwrap()
        .parse::<i32>()
        .unwrap();
    kill(Pid::from_raw(worker), Signal::SIGKILL).unwrap();
    until(&log, "Runner retained").await;
    kill(Pid::from_raw(job), None).unwrap();
    fs::write(&log, "").unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Live daemon ready").await;
    screen(
        &mut connect(&socket).await,
        id,
        &format!("AFTER-{job}-continue"),
    )
    .await;
    assert_eq!(fs::read_to_string(dir.join("starts")).unwrap(), starts);
    kill(pid, Signal::SIGTERM).unwrap();
    assert!(parent.wait().await.unwrap().success());
    assert!(!socket.exists());
}
