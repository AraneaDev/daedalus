use super::*;
use crate::persistence::StateStore;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use base64::prelude::*;
use daedalus_proto::actions_v2::TerminalTask;
use std::fs;
use std::path::Path;
use std::time::Duration;

async fn fixture(root: &Path) -> (Registry, WorkspaceId, WorkspaceId) {
    let registry = Registry::new_with_state_store(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(root).unwrap(),
        tokio::sync::broadcast::channel(64).0,
        Some(StateStore::new(root.join("private/state.json"))),
    );
    let mut ids = Vec::new();
    for name in ["one", "two"] {
        ids.push(
            registry
                .create_workspace(name.into(), root.into(), Default::default())
                .await
                .unwrap()
                .id,
        );
    }
    (registry, ids[0], ids[1])
}

async fn process(reg: &Registry, id: WorkspaceId, command: &str) -> PaneId {
    reg.spawn_pane(
        id,
        PaneRole::Agent,
        Some(vec!["/bin/sh".into(), "-c".into(), command.into()]),
        None,
        80,
        24,
        Default::default(),
    )
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn stale_foreign_duplicate_or_unpersisted_edits_never_publish() {
    let dir = tempfile::tempdir().unwrap();
    let (reg, id, other) = fixture(dir.path()).await;
    let pane = process(&reg, id, "exec /bin/cat").await;
    let tab = TerminalTask {
        id: Uuid::new_v4(),
        name: "Build".into(),
        panes: vec![pane],
        vertical: false,
        ratio: 50,
    };
    let mut tasks = TerminalTasks {
        tabs: vec![tab.clone()],
        parked: vec![pane],
        ..Default::default()
    };
    tasks.names.insert(pane.to_string(), "Runner".into());
    assert!(reg.save_terminal_tasks(other, tasks.clone()).await.is_err());
    let mut duplicate = tasks.clone();
    duplicate.tabs.push(TerminalTask {
        id: Uuid::new_v4(),
        ..tab
    });
    let mut ratio = tasks.clone();
    ratio.tabs[0].ratio = 86;
    let mut parked = tasks.clone();
    parked.parked.push(pane);
    let mut label = tasks.clone();
    label.names.insert(pane.to_string(), "bad\nname".into());
    for bad in [duplicate, ratio, parked, label] {
        assert!(reg.save_terminal_tasks(id, bad).await.is_err());
    }
    let (left, right) = tokio::join!(
        reg.save_terminal_tasks(id, tasks.clone()),
        reg.save_terminal_tasks(id, tasks.clone())
    );
    assert_ne!(left.is_ok(), right.is_ok());
    tasks.revision = 1;
    let path = dir.path().join("private/state.json");
    fs::rename(&path, dir.path().join("backup")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        reg.save_terminal_tasks(id, tasks.clone()).await,
        Err(ProtoError::IoError(_))
    ));
    assert_eq!(reg.terminal_tasks(id).await.unwrap(), tasks);
    fs::remove_dir(&path).unwrap();
    fs::rename(dir.path().join("backup"), &path).unwrap();
    reg.stop_workspace(id).await.unwrap();
    let stopped = reg.terminal_tasks(id).await.unwrap();
    assert!(
        stopped.tabs[0].panes.is_empty() && stopped.names.is_empty() && stopped.parked.is_empty()
    );
    assert_eq!(stopped.revision, 2);
}

#[tokio::test]
async fn new_shell_uses_current_directory_and_rejects_stale_siblings_and_missing_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (reg, id, other) = fixture(root).await;
    let nested = root.join("child");
    fs::create_dir(&nested).unwrap();
    let pane = process(
        &reg,
        id,
        &format!(
            "printf '\\033]7;file://localhost{}\\007'; exec /bin/cat",
            nested.display()
        ),
    )
    .await;
    let handle = reg.get_pane(pane).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.summary().await.unwrap().cwd.as_ref() != Some(&nested) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let open = |ws, cwd| reg.new_shell(ws, Some(pane), cwd, 80, 24);
    let shell = open(id, None).await.unwrap();
    assert_eq!(shell.role, PaneRole::Agent);
    let explicit = open(id, Some(root.display().to_string())).await.unwrap();
    {
        let map = reg.workspaces.read().await;
        let saved = |id| &map[&id].recovery.panes;
        assert_eq!(
            saved(id).iter().find(|p| p.id == shell.id).unwrap().cwd,
            nested
        );
        assert_eq!(
            saved(id).iter().find(|p| p.id == explicit.id).unwrap().cwd,
            root
        );
    }
    assert!(open(other, None).await.is_err());
    assert!(open(id, Some("relative".into())).await.is_err());
    reg.close_pane(shell.id).await.unwrap();
    fs::remove_dir(&nested).unwrap();
    assert!(open(id, None).await.is_err());
    reg.close_pane(pane).await.unwrap();
    assert!(open(id, Some(root.display().to_string())).await.is_err());
    reg.close_all().await;
}

#[tokio::test]
async fn image_transfer_pastes_only_the_path_and_never_submits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (reg, id, other) = fixture(root).await;
    let pane = process(
        &reg,
        id,
        "IFS= read -r line && printf '%s' \"$line\" > input && mv input received",
    )
    .await;
    let source = root.join("pixel.png");
    image::RgbaImage::new(1, 1).save(&source).unwrap();
    let data = fs::read(&source).unwrap();
    let paste = |ws, bytes: &[u8]| reg.paste_image(ws, pane, BASE64_STANDARD.encode(bytes));
    assert!(paste(other, &data).await.is_err());
    assert!(paste(id, &data[..data.len() - 1]).await.is_err());
    assert!(paste(id, &vec![0; 1024 * 1024 + 1]).await.is_err());
    let images = root.join("private/terminal-images");
    assert!(!images.exists());
    // Hold the final identity check until the upload exists. Simulate the
    // request disappearing between the transfer and the input dispatch.
    let lifecycle = reg.lock_workspace_lifecycle(id).await.unwrap();
    tokio::select! {
        result = paste(id, &data) => panic!("dispatched before target check: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(5), async {
            while !fs::read_dir(&images).is_ok_and(|mut files| files.next().is_some()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }) => result.expect("upload did not reach disk"),
    }
    drop(lifecycle);
    tokio::time::timeout(Duration::from_secs(5), async {
        while fs::read_dir(&images).unwrap().next().is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    paste(id, &data).await.unwrap();
    let file = fs::read_dir(images)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(&file).unwrap(), data);
    // Appending a sentinel before our own newline proves the paste did not submit.
    reg.get_pane(pane)
        .await
        .unwrap()
        .send_input(b"END\r".to_vec())
        .await
        .unwrap();
    let received = root.join("received");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !received.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(received).unwrap(),
        format!("{}END", file.display())
    );
    reg.close_all().await;
}

#[tokio::test]
async fn foreign_osc7_is_not_a_local_shell_or_recovery_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (reg, id, _) = fixture(root).await;
    let nested = root.join("also-exists-locally");
    fs::create_dir(&nested).unwrap();
    let pane = process(
        &reg,
        id,
        &format!(
            "printf '\\033]7;file://other-host.invalid{}\\007'; exec /bin/cat",
            nested.display()
        ),
    )
    .await;
    let handle = reg.get_pane(pane).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.summary().await.unwrap().cwd.as_ref() != Some(&nested) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let open = |cwd| reg.new_shell(id, Some(pane), cwd, 80, 24);
    assert!(
        matches!(open(None).await,Err(ProtoError::InvalidRequest(message)) if message.contains("another host"))
    );
    reg.refresh_recovery().await;
    assert_eq!(reg.workspaces.read().await[&id].recovery.panes[0].cwd, root);
    open(Some(nested.display().to_string())).await.unwrap();
    reg.close_all().await;
}
