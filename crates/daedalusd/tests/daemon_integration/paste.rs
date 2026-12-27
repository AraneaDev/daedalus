use super::{create_ws, send_rpc, start_unix_test_daemon};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, PaneId, PaneRole, ResponsePayload, wrap_bracketed_paste};
use std::time::Duration;
use tempfile::TempDir;

#[cfg(windows)]
fn receiver() -> Vec<String> {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/tests/windows_paste.ps1");
    vec![
        "pwsh.exe".into(),
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-File".into(),
        script.display().to_string(),
        "-Receiver".into(),
    ]
}

// Exercise the same RPCs and mode transitions on Unix with either VT backend.
#[cfg(unix)]
fn receiver() -> Vec<String> {
    vec![
        "python3".into(),
        "-I".into(),
        "-c".into(),
        r#"import os, pathlib, sys, tty
tty.setraw(0)
pathlib.Path('platform').write_text(' '.join(os.uname()[::2]))
def stage(name, sequence=''):
    print(sequence + name + '-ready', flush=True)
    data = bytearray()
    while len(data) < 4096:
        byte = sys.stdin.buffer.read(1)
        if byte == b'|':
            pathlib.Path(name).write_bytes(data)
            return
        if not byte:
            break
        data.extend(byte)
    raise RuntimeError(name)
stage('before', '\033[?2004h\033[?9001$p')
stage('during', '\033[?9001h\033[?9001$p')
stage('after', '\033[?9001l\033[?9001$p')
stage('paste')
stage('enter')
print('done-ready', flush=True)"#
            .into(),
    ]
}

async fn wait_stage(client: &mut IpcStream, pane_id: PaneId, stage: &str) {
    let mut screen = String::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let ResponsePayload::Snapshot(snapshot) =
                send_rpc(client, 4, ClientMessage::GetSnapshot { pane_id }).await
            else {
                panic!("expected terminal snapshot")
            };
            screen = snapshot
                .rows_data
                .iter()
                .flat_map(|row| row.cells.iter())
                .map(|cell| cell.text.as_str())
                .collect();
            if screen.contains(&format!("{stage}-ready")) {
                if stage == "paste" {
                    assert!(snapshot.terminal_modes.bracketed_paste);
                }
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {stage}: {screen}"));
}

#[tokio::test]
async fn paste_after_mode_change() {
    let dir = TempDir::new().unwrap();
    let (sock, shutdown, daemon) = start_unix_test_daemon(&dir).await;
    let mut client = IpcStream::connect(&sock).await.unwrap();
    let ResponsePayload::Pong(info) = send_rpc(&mut client, 1, ClientMessage::Ping).await else {
        panic!("expected daemon version")
    };
    let ws = create_ws(&mut client, 2, "paste", dir.path()).await;
    let ResponsePayload::PaneSpawned(pane) = send_rpc(
        &mut client,
        3,
        ClientMessage::SpawnPane {
            workspace_id: ws.id,
            role: PaneRole::Agent,
            command: Some(receiver()),
            shell: None,
            cols: 120,
            rows: 24,
            env: Default::default(),
        },
    )
    .await
    else {
        panic!("expected pane")
    };
    let pane_id = pane.id;
    let expected = "é漢🙂\ntweede regel";
    // A delimiter after each stage gives a definite input boundary, even
    // when a host swallows a query or the paste unexpectedly appends Enter.
    for stage in ["before", "during", "after", "paste", "enter"] {
        wait_stage(&mut client, pane_id, stage).await;
        if stage == "paste" {
            let paste = ClientMessage::Paste {
                pane_id,
                data: expected.as_bytes().to_vec(),
            };
            assert_eq!(send_rpc(&mut client, 5, paste).await, ResponsePayload::Ok);
        }
        let data = if stage == "enter" {
            b"\r|".to_vec()
        } else {
            b"|".to_vec()
        };
        assert_eq!(
            send_rpc(&mut client, 6, ClientMessage::SendInput { pane_id, data }).await,
            ResponsePayload::Ok
        );
    }
    wait_stage(&mut client, pane_id, "done").await;
    let _ = shutdown.send(());
    daemon.await.unwrap();

    let read = |file: &str| std::fs::read_to_string(ws.root_dir.join(file)).unwrap();
    let reports = ["before", "during", "after"].map(read);
    let paste = read("paste");
    let enter = read("enter");
    let before_enter = paste.matches('\r').count();
    let after_enter = before_enter + enter.matches('\r').count();
    eprintln!(
        "PasteAfterModeChange {} VT={} {} reports={reports:?} paste={paste:?} enter={enter:?} carriage_returns={before_enter}/{after_enter}",
        env!("CARGO_PKG_VERSION"),
        info.vt_backend,
        read("platform").trim()
    );
    assert_eq!(paste.as_bytes(), wrap_bracketed_paste(expected.as_bytes()));
    assert_eq!(enter, "\r");
    assert_eq!((before_enter, after_enter), (0, 1));
    // ConPTY can answer DECRQM locally. In that case the receiver sees its
    // mode transition instead of the outer terminal's unsupported replies.
    #[cfg(windows)]
    if reports[0] == "\x1b[?9001;2$y" {
        assert_eq!(
            reports,
            ["\x1b[?9001;2$y", "\x1b[?9001;1$y", "\x1b[?9001;2$y"]
        );
        return;
    }
    assert_eq!(reports, ["\x1b[?9001;0$y"; 3]);
}
