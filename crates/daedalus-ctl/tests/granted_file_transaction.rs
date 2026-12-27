use daedalus_proto::{
    ClientMessage, PaneId, Request, ResponsePayload, ServerMessage,
    machine_file::{CHUNK, LIMIT, Operation, Replacement, Reply},
    read_frame,
    transport::IpcListener,
    write_frame,
};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use uuid::Uuid;

async fn exchange(args: &[&str], stdin: &[u8], path: &str, expected: &[Operation]) {
    let mut listener = IpcListener::bind(std::path::Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .arg("--socket")
        .arg(listener.local_endpoint())
        .args(["machine-file", "build"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let peer = async {
        let mut stream = listener.accept().await.unwrap();
        for operation in expected {
            let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
            let ClientMessage::MachineFile(file) = req.payload else {
                panic!("expected file operation")
            };
            assert_eq!(file.machine, "build");
            assert_eq!(file.path, path);
            assert_eq!(&file.operation, operation);
            let reply = match operation {
                Operation::Commit { .. } | Operation::Replace { .. } => Reply::Written {
                    revision: "a".repeat(64),
                },
                _ => Reply::Ready,
            };
            write_frame(
                &mut stream,
                &ServerMessage::Response {
                    id: req.id,
                    result: Ok(ResponsePayload::MachineFile(reply)),
                },
            )
            .await
            .unwrap();
        }
        assert!(
            read_frame::<_, Request>(&mut stream)
                .await
                .unwrap()
                .is_none()
        );
    };
    let cli = async {
        process
            .stdin
            .take()
            .unwrap()
            .write_all(stdin)
            .await
            .unwrap();
        let output = process.wait_with_output().await.unwrap();
        if expected.is_empty() {
            assert!(!output.status.success());
        } else {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                "a".repeat(64)
            );
        }
    };
    timeout(Duration::from_secs(15), async { tokio::join!(peer, cli) })
        .await
        .unwrap();
}

#[tokio::test]
async fn granted_file_transaction_bounds_stdin_before_start_and_chunks_binary_data() {
    let path = "/srv/inbox/day/report";
    exchange(&["write", path], &vec![0; LIMIT + 1], path, &[]).await;
    exchange(
        &["write", path],
        &[],
        path,
        &[
            Operation::BeginCreate { parents: false },
            Operation::Commit { length: 0 },
        ],
    )
    .await;
    exchange(
        &["write", path, "--parents"],
        &vec![255; CHUNK + 1],
        path,
        &[
            Operation::BeginCreate { parents: true },
            Operation::Append {
                offset: 0,
                bytes: vec![255; CHUNK],
            },
            Operation::Append {
                offset: CHUNK as u64,
                bytes: vec![255],
            },
            Operation::Commit {
                length: (CHUNK + 1) as u64,
            },
        ],
    )
    .await;
}

#[tokio::test]
async fn granted_file_transaction_pane_upload_preserves_only_the_basename() {
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().join("my note.txt");
    std::fs::write(&local, [0, 255, 42]).unwrap();
    let pane = Uuid::new_v4();
    exchange(
        &[
            "upload",
            local.to_str().unwrap(),
            "--pane",
            &pane.to_string(),
        ],
        &[],
        "my note.txt",
        &[
            Operation::BeginPaneUpload {
                pane_id: PaneId(pane),
            },
            Operation::Append {
                offset: 0,
                bytes: vec![0, 255, 42],
            },
            Operation::Commit { length: 3 },
        ],
    )
    .await;
}

#[tokio::test]
async fn granted_file_transaction_submits_one_ordered_edit_from_file_or_stdin() {
    let revision = "b".repeat(64);
    let path = "/srv/drafts/note";
    let input = br#"[{"old":"a","new":"b"},{"old":"b","new":""}]"#;
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().join("edits.json");
    std::fs::write(&local, input).unwrap();
    for (source, bytes) in [("-", input.as_slice()), (local.to_str().unwrap(), &[][..])] {
        exchange(
            &["replace", path, "--revision", &revision, "--edits", source],
            bytes,
            path,
            &[Operation::Replace {
                revision: revision.clone(),
                edits: vec![
                    Replacement {
                        old: "a".into(),
                        new: "b".into(),
                    },
                    Replacement {
                        old: "b".into(),
                        new: String::new(),
                    },
                ],
            }],
        )
        .await;
    }
    exchange(
        &["replace", path, "--revision", &revision, "--edits", "-"],
        br#"[{"old":"a","new":"b","extra":true}]"#,
        path,
        &[],
    )
    .await;
}
