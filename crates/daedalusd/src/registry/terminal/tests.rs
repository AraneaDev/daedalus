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

#[tokio::test]
async fn move_commits_only_after_persistence_and_preserves_running_shell() {
    let dir = tempfile::tempdir().unwrap();
    let (registry, source, destination) = fixture(dir.path()).await;
    let nested = dir.path().join("child");
    fs::create_dir(&nested).unwrap();
    let pane = registry
        .new_shell(source, None, Some(nested.display().to_string()), 80, 24)
        .await
        .unwrap()
        .id;
    let handle = registry.get_pane(pane).await.unwrap();
    let labels = vec!["local-build".to_owned()];
    registry
        .save_terminal_records(source, 0, pane, Some(labels.clone()), None, false)
        .await
        .unwrap();
    let pid = handle.monitor_root().unwrap().live_pid().unwrap();
    let path = dir.path().join("private/state.json");
    let backup = dir.path().join("backup");
    fs::rename(&path, &backup).unwrap();
    fs::create_dir(&path).unwrap();
    let transfer = || registry.move_pane(source, pane, 0, destination, 0);
    assert!(matches!(transfer().await, Err(ProtoError::IoError(_))));
    assert_eq!(handle.workspace_id(), source);
    assert_eq!(
        registry.terminal_records(source).await.unwrap().labels[&pane.to_string()],
        labels
    );
    assert_eq!(registry.terminal_tasks(source).await.unwrap().revision, 0);
    assert_eq!(
        registry.terminal_tasks(destination).await.unwrap().revision,
        0
    );
    fs::remove_dir(&path).unwrap();
    fs::rename(backup, &path).unwrap();
    transfer().await.unwrap();
    assert_eq!(handle.workspace_id(), destination);
    assert!(
        registry
            .terminal_records(source)
            .await
            .unwrap()
            .labels
            .is_empty()
    );
    let records = registry.terminal_records(destination).await.unwrap();
    assert_eq!(records.labels[&pane.to_string()], labels);
    assert_eq!(records.revision, 1);
    assert_eq!(handle.summary().await.unwrap().workspace_id, destination);
    registry.stop_workspace(source).await.unwrap();
    assert_eq!(
        registry
            .get_pane(pane)
            .await
            .unwrap()
            .monitor_root()
            .unwrap()
            .live_pid(),
        Some(pid)
    );
    {
        let map = registry.workspaces.read().await;
        assert!(map[&source].recovery.panes.is_empty());
        assert_eq!(map[&destination].recovery.panes[0].cwd, nested);
    }
    registry.close_pane(pane).await.unwrap();
}

#[tokio::test]
async fn records_keep_metadata_only_across_close_and_never_resurrect() {
    let dir = tempfile::tempdir().unwrap();
    let (reg, id, other) = fixture(dir.path()).await;
    let pane = process(&reg, id, "printf secret-output; exit 7").await;
    let initial = reg.terminal_records(id).await.unwrap();
    let labels = Some(vec!["QA".into(), "Night build".into()]);
    assert!(
        reg.save_terminal_records(other, 0, pane, labels.clone(), None, false)
            .await
            .is_err()
    );
    for bad in [
        vec!["a".into(), "A".into()],
        vec!["x\ny".into()],
        vec!["x".repeat(41)],
        vec!["x".into(); 9],
    ] {
        assert!(
            reg.save_terminal_records(id, initial.revision, pane, Some(bad), None, false)
                .await
                .is_err()
        );
    }
    reg.save_terminal_records(id, initial.revision, pane, labels.clone(), None, false)
        .await
        .unwrap();
    assert!(
        reg.save_terminal_records(id, initial.revision, pane, labels, None, false)
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while reg.terminal_records(id).await.unwrap().finished.is_empty() {
            reg.refresh_recovery().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let rows = reg.terminal_records(id).await.unwrap();
    assert_eq!(rows.finished[0].code, Some(7));
    assert_eq!(rows.finished[0].labels, ["QA", "Night build"]);
    assert!(
        !serde_json::to_string(&rows)
            .unwrap()
            .contains("secret-output")
    );
    reg.save_terminal_records(id, rows.revision, pane, None, Some(true), false)
        .await
        .unwrap();
    reg.close_pane(pane).await.unwrap();
    let rows = reg.terminal_records(id).await.unwrap();
    assert!(rows.labels.is_empty() && rows.finished[0].kept);
    let rows = reg
        .save_terminal_records(id, rows.revision, pane, None, Some(false), false)
        .await
        .unwrap();
    assert!(!rows.finished[0].kept);
    let rows = reg
        .save_terminal_records(id, rows.revision, pane, None, None, true)
        .await
        .unwrap();
    assert!(rows.finished.is_empty());
    assert!(reg.get_pane(pane).await.is_err());
}

#[test]
fn oldest_unkept_record_expires_first() {
    let mut recovery = Recovery::default();
    let first = PaneId::new();
    for index in 0..65 {
        recovery
            .records
            .finished
            .push(daedalus_proto::actions_v2::FinishedTerminal {
                pane_id: if index == 0 { first } else { PaneId::new() },
                role: PaneRole::Agent,
                code: Some(index),
                alias: None,
                labels: vec![],
                kept: index == 0,
            });
    }
    recovery.normalize_tasks();
    assert_eq!(recovery.records.finished.len(), 64);
    assert_eq!(recovery.records.finished[0].pane_id, first);
    assert_eq!(recovery.records.finished[1].code, Some(2));
}

#[tokio::test]
async fn detach_captures_exit_before_replacement_or_workspace_stop_without_event_listener() {
    let dir = tempfile::tempdir().unwrap();
    let (reg, id, _) = fixture(dir.path()).await;
    for replace in [true, false] {
        let pane = process(&reg, id, "read go; exit 9").await;
        let revision = reg.terminal_records(id).await.unwrap().revision;
        reg.save_terminal_records(id, revision, pane, Some(vec!["QA".into()]), None, false)
            .await
            .unwrap();
        let handle = reg.get_pane(pane).await.unwrap();
        handle.send_input(b"go\r".to_vec()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !matches!(
                handle.summary().await.unwrap().status,
                PaneStatus::Exited { .. }
            ) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            !reg.terminal_records(id)
                .await
                .unwrap()
                .finished
                .iter()
                .any(|row| row.pane_id == pane)
        );
        if replace {
            let new = reg
                .replace_agent_pane(id, Some(pane), Some(vec!["/bin/cat".into()]), 80, 24)
                .await
                .unwrap();
            assert_eq!(
                reg.terminal_records(id).await.unwrap().labels[&new.id.to_string()],
                ["QA"]
            );
        } else {
            reg.stop_workspace(id).await.unwrap();
        }
        let rows = reg.terminal_records(id).await.unwrap();
        let row = rows
            .finished
            .iter()
            .find(|row| row.pane_id == pane)
            .unwrap();
        assert_eq!(row.code, Some(9));
        assert_eq!(row.labels, ["QA"]);
        assert!(!rows.labels.contains_key(&pane.to_string()));
    }
    reg.close_all().await;
}

#[tokio::test]
async fn moving_across_recording_preferences_never_recaptures_private_output() {
    for record_source in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (reg, source, destination) = fixture(dir.path()).await;
        let recording = if record_source { source } else { destination };
        reg.recovery_history(recording, Some(true)).await.unwrap();
        let pane = reg.new_shell(source, None, None, 80, 24).await.unwrap().id;
        let handle = reg.get_pane(pane).await.unwrap();
        handle
            .send_input(b"echo PRIVATE_MARKER\r".to_vec())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !handle
                .recovery(true, None)
                .await
                .unwrap()
                .history
                .is_some_and(|(_, text)| text.contains("PRIVATE_MARKER"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let state = dir.path().join("private/state.json");
        reg.refresh_recovery().await;
        assert_eq!(
            fs::read_to_string(&state)
                .unwrap()
                .contains("PRIVATE_MARKER"),
            record_source
        );
        reg.move_pane(source, pane, 0, destination, 0)
            .await
            .unwrap();
        if record_source {
            reg.recovery_history(destination, Some(true)).await.unwrap();
        }
        reg.refresh_recovery().await;
        assert!(
            !fs::read_to_string(&state)
                .unwrap()
                .contains("PRIVATE_MARKER")
        );
        reg.close_all().await;
    }
}

#[tokio::test]
async fn move_live_target_checks_capacity_and_rolls_back_registration_on_io_failure() {
    use daedalus_proto::task_tree::PaneDestination;

    let dir = tempfile::tempdir().unwrap();
    let (registry, source, destination) = fixture(dir.path()).await;
    let pane = registry
        .new_shell(source, None, None, 80, 24)
        .await
        .unwrap()
        .id;
    let handle = registry.get_pane(pane).await.unwrap();
    let pid = handle.monitor_root().unwrap().live_pid().unwrap();
    let labels = vec!["local-build".to_owned()];
    registry
        .save_terminal_records(source, 0, pane, Some(labels.clone()), None, false)
        .await
        .unwrap();
    let tabs = (0..128)
        .map(|i| TerminalTask {
            id: Uuid::new_v4(),
            name: format!("Task {i}"),
            panes: Vec::new(),
            vertical: false,
            ratio: 50,
        })
        .collect();
    let full = registry
        .save_terminal_tasks(
            destination,
            TerminalTasks {
                tabs,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let request = PaneDestination::NewTab {
        workspace_id: destination,
        revision: full.revision,
        name: "Overflow".into(),
    };
    assert!(matches!(
        registry.place_pane(source, pane, 0, request).await,
        Err(ProtoError::InvalidRequest(_))
    ));
    assert_eq!(registry.terminal_tasks(destination).await.unwrap(), full);
    let path = dir.path().join("private/state.json");
    let backup = dir.path().join("backup");
    fs::rename(&path, &backup).unwrap();
    fs::create_dir(&path).unwrap();
    let create = || {
        registry.place_pane(
            source,
            pane,
            0,
            PaneDestination::NewWorkspace { name: "New".into() },
        )
    };
    assert!(matches!(create().await, Err(ProtoError::IoError(_))));
    assert_eq!(registry.list_workspaces().await.len(), 2);
    assert_eq!(handle.workspace_id(), source);
    assert_eq!(registry.terminal_tasks(source).await.unwrap().revision, 0);
    assert_eq!(
        registry.terminal_records(source).await.unwrap().labels[&pane.to_string()],
        labels
    );
    fs::remove_dir(&path).unwrap();
    fs::rename(backup, &path).unwrap();
    let created = create().await.unwrap();
    assert_eq!(handle.workspace_id(), created);
    assert_eq!(handle.monitor_root().unwrap().live_pid(), Some(pid));
    assert_eq!(
        registry.terminal_records(created).await.unwrap().labels[&pane.to_string()],
        labels
    );
    assert!(
        registry
            .terminal_records(source)
            .await
            .unwrap()
            .labels
            .is_empty()
    );
    registry.close_all().await;
}
