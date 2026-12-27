#![cfg(windows)]

use daedalus_proto::{
    ClientMessage, PaneId, Request, ResponsePayload, ServerMessage, read_frame,
    transport::IpcStream, write_frame,
};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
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

async fn wait_for(
    log: &mut tokio::io::Lines<BufReader<tokio::process::ChildStderr>>,
    needle: &str,
) -> String {
    loop {
        let line = log.next_line().await.unwrap().expect("supervisor exited");
        eprintln!("{line}");
        if line.contains(needle) {
            return line;
        }
    }
}

async fn session(count: usize) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("live.sock");
    let program = env!("CARGO_BIN_EXE_daedalusd");
    let command = std::env::var("ComSpec").unwrap();
    let jobs = (0..count).map(|i| serde_json::json!({
        "role":"runner", "argv":[command,"/d","/q","/k",format!("echo started>>starts-{i} & echo ORIGINAL-{i}")]
    })).collect::<Vec<_>>();
    let mut parent = Command::new(program)
        .current_dir(dir.path())
        .env("DAEDALUS_AUTH_TOKEN", "test-session-only")
        .env("TOKIO_WORKER_THREADS", "2")
        .args(["--socket"])
        .arg(&socket)
        .arg("--live-panes")
        .arg(serde_json::to_string(&jobs).unwrap())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut log = BufReader::new(parent.stderr.take().unwrap()).lines();
    let mut input = parent.stdin.take().unwrap();
    if count > 64 {
        assert!(!parent.wait().await.unwrap().success());
        assert!(!dir.path().join("starts-0").exists());
        return;
    }
    let old = wait_for(&mut log, "ready, daemon").await;
    let mut client = connect(&socket).await;
    let ResponsePayload::Workspaces(workspaces) =
        request(&mut client, ClientMessage::ListWorkspaces).await
    else {
        panic!()
    };
    assert_eq!(workspaces[0].panes.len(), count);
    let id = workspaces[0].panes[0].id;
    screen(&mut client, id, "ORIGINAL-").await;
    let bad = dir.path().join("daedalusd.exe");
    fs::write(&bad, b"invalid candidate").unwrap();
    input
        .write_all(format!("reload {}\n", bad.display()).as_bytes())
        .await
        .unwrap();
    wait_for(&mut log, "Keeping active daemon").await;
    screen(&mut client, id, "ORIGINAL-").await;
    input
        .write_all(format!("reload {program}\n").as_bytes())
        .await
        .unwrap();
    let new = wait_for(&mut log, "Live daemon ready").await;
    assert_ne!(old.split_whitespace().last(), new.split_whitespace().last());
    let mut next = connect(&socket).await;
    for pane in &workspaces[0].panes {
        screen(&mut next, pane.id, "ORIGINAL-").await;
    }
    assert_eq!(
        request(
            &mut next,
            ClientMessage::SendInput {
                pane_id: id,
                data: b"echo LIVE>result\r".to_vec()
            }
        )
        .await,
        ResponsePayload::Ok
    );
    while !fs::read_to_string(dir.path().join("result")).is_ok_and(|s| s.trim() == "LIVE") {
        sleep(Duration::from_millis(40)).await;
    }
    for i in 0..count {
        assert_eq!(
            fs::read_to_string(dir.path().join(format!("starts-{i}")))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    input.write_all(b"stop\n").await.unwrap();
    assert!(parent.wait().await.unwrap().success());
}

#[tokio::test]
async fn windows_handoff_keeps_terminals_and_rejects_bad_candidates() {
    for count in [1, 16, 17, 64, 65] {
        timeout(Duration::from_secs(120), session(count))
            .await
            .unwrap();
    }
}
