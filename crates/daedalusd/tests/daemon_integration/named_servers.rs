use super::*;
use std::fs;
use tokio::process::Child;

async fn start(root: &Path, name: &str) -> (Child, IpcStream, PathBuf) {
    let dir = root.join("daedalus").join(format!("server-{name}"));
    let launch = uuid::Uuid::new_v4().to_string();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .args(["--server", name, "--server-instance", &launch])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TOKIO_WORKER_THREADS", "2")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stream = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            assert!(child.try_wait().unwrap().is_none());
            if let Ok(stream) = IpcStream::connect(&dir.join("rpc.sock")).await {
                break stream;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(dir.join("instance")).unwrap(), launch);
    let token = fs::read_to_string(dir.join("token")).unwrap();
    assert_eq!(
        send_rpc(&mut stream, 1, ClientMessage::Authenticate { token }).await,
        ResponsePayload::Ok
    );
    (child, stream, dir)
}

async fn pane(stream: &mut IpcStream, dir: &Path) -> daedalus_proto::PaneId {
    let workspace_id = create_ws(stream, 2, "Same project", dir).await.id;
    let assignment = daedalus_proto::Assignment {
        id: "test".into(),
        name: "Same pane".into(),
        role: PaneRole::Runner,
        argv: sleep_command(),
    };
    assert_eq!(
        send_rpc(
            stream,
            3,
            ClientMessage::SetProjectSetup {
                workspace_id,
                assignments: vec![assignment.clone()],
                expected: None
            }
        )
        .await,
        ResponsePayload::Ok
    );
    let ResponsePayload::PaneSpawned(pane) = send_rpc(
        stream,
        4,
        ClientMessage::LaunchRunnerAssignment {
            workspace_id,
            assignment_id: assignment.id.clone(),
            expected: Some(assignment),
            cols: 80,
            rows: 24,
        },
    )
    .await
    else {
        panic!("runner was not launched")
    };
    assert_eq!(pane.session_name.as_deref(), Some("Same pane"));
    pane.id
}

async fn stop(child: &mut Child, dir: &Path) {
    let instance = fs::read_to_string(dir.join("instance")).unwrap();
    fs::File::create_new(dir.join(format!("stop-{instance}"))).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn named_daemons_isolate_identical_panes_and_stop_independently() {
    let tmp = TempDir::new_in("/tmp").unwrap();
    let (mut first, mut a, one) = start(tmp.path(), "one").await;
    let (mut second, mut b, two) = start(tmp.path(), "two").await;
    assert_ne!(
        fs::read(one.join("token")).unwrap(),
        fs::read(two.join("token")).unwrap()
    );
    let a_root = tmp.path().join("a");
    let b_root = tmp.path().join("b");
    fs::create_dir(&a_root).unwrap();
    fs::create_dir(&b_root).unwrap();
    let a_id = pane(&mut a, &a_root).await;
    let b_id = pane(&mut b, &b_root).await;
    assert_ne!(a_id, b_id);
    assert!(
        send_rpc_result(&mut b, 5, ClientMessage::GetSnapshot { pane_id: a_id })
            .await
            .is_err()
    );
    drop(a);
    stop(&mut first, &one).await;
    assert!(
        send_rpc_result(&mut b, 6, ClientMessage::GetSnapshot { pane_id: b_id })
            .await
            .is_ok()
    );
    drop(b);
    stop(&mut second, &two).await;
    for name in ["one", "two"] {
        assert!(
            tmp.path()
                .join(format!("state/daedalus/server-{name}/state.json"))
                .is_file()
        );
    }
}
