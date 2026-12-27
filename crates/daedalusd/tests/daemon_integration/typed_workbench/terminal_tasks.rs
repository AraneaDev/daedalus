use super::*;
use base64::prelude::*;
use daedalus_proto::actions_v2::{TerminalTask, TerminalTasks};

async fn tasks(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> TerminalTasks {
    let ActionValue::Tasks(value) = daemon
        .action(Action::TerminalTasks { workspace_id })
        .await
        .unwrap()
    else {
        panic!("expected terminal tasks");
    };
    value
}

#[tokio::test]
async fn typed_terminal_tasks_survive_parking_restart_and_selective_recovery() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario =
        Some("typed_terminal_tasks_survive_parking_restart_and_selective_recovery");
    let workspace_id = daemon.workspace().await;
    let first = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let second = spawned(
        daemon
            .rpc(Action::TerminalNewShell {
                workspace_id,
                sibling: Some(first),
                cwd: None,
                cols: 80,
                rows: 24,
            })
            .await,
    )
    .id;
    let mut view = tasks(&mut daemon, workspace_id).await;
    let make_tab = |name: &str, panes| TerminalTask {
        id: Uuid::new_v4(),
        name: name.into(),
        panes,
        vertical: false,
        ratio: 50,
    };
    view.tabs = vec![
        make_tab("Build", vec![first, second]),
        make_tab("Review", vec![]),
    ];
    view.names.insert(second.to_string(), "Tester".into());
    let save = |tasks| Action::TerminalSaveTasks {
        workspace_id,
        tasks,
    };
    let ActionValue::Tasks(mut updated) = daemon.action(save(view.clone())).await.unwrap() else {
        panic!("expected saved layout");
    };
    assert!(updated.revision > view.revision);
    assert!(daemon.action(save(view)).await.is_err());
    let mut other = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();
    let read = ActionCall {
        request_id: None,
        session_id: Some(Uuid::new_v4()),
        request: Action::TerminalTasks { workspace_id },
    };
    let Reply::ActionV2(reply) = send_rpc_result(
        &mut other,
        1,
        ClientMessage::ExecuteActionV2(Box::new(read)),
    )
    .await
    .unwrap() else {
        panic!("expected typed reply");
    };
    assert_eq!(reply.result, ActionValue::Tasks(updated.clone()));
    drop(other);
    updated.tabs[0].panes.pop();
    updated.tabs[1].panes.push(second);
    updated.tabs[1].vertical = true;
    updated.parked.push(second);
    daemon.action(save(updated.clone())).await.unwrap();
    let current = tasks(&mut daemon, workspace_id).await;
    assert_eq!(current.tabs, updated.tabs);
    assert_eq!(current.parked, [second]);
    assert!(
        daemon
            .state(workspace_id)
            .await
            .panes
            .iter()
            .any(|pane| pane.id == second
                && !matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. }))
    );
    let mut daemon = recovery::restart_legacy(daemon).await;
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let saved = tasks(&mut daemon, workspace_id).await;
    assert_eq!(saved.tabs, current.tabs);
    let restored = spawned(
        daemon
            .rpc(Action::RecoveryOpen {
                workspace_id,
                pane_id: second,
                resume: false,
                cols: 80,
                rows: 24,
            })
            .await,
    );
    let layout = tasks(&mut daemon, workspace_id).await;
    assert_eq!(layout.tabs[0].panes, [first]);
    assert_eq!(layout.tabs[1].panes, [restored.id]);
    assert_eq!(layout.parked, [restored.id]);
    assert_eq!(
        layout
            .names
            .get(&restored.id.to_string())
            .map(String::as_str),
        Some("Tester")
    );
    assert!(daemon.action(save(current)).await.is_err());
    daemon
        .rpc(Action::ClosePane {
            pane_id: restored.id,
        })
        .await;
    let layout = tasks(&mut daemon, workspace_id).await;
    assert!(layout.tabs[1].panes.is_empty() && layout.names.is_empty() && layout.parked.is_empty());
    daemon.finish().await;
}

#[tokio::test]
async fn typed_image_paste_saves_only_valid_png_for_a_live_terminal() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_image_paste_saves_only_valid_png_for_a_live_terminal");
    let workspace_id = daemon.workspace().await;
    let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let source = daemon.project.join("pixel.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
        .save(&source)
        .unwrap();
    let data = BASE64_STANDARD.encode(std::fs::read(&source).unwrap());
    let paste = |pane_id, png| Action::TerminalPasteImage {
        workspace_id,
        pane_id,
        png,
    };
    assert!(
        daemon
            .action(paste(pane_id, BASE64_STANDARD.encode("not a PNG")))
            .await
            .is_err()
    );
    assert!(
        daemon
            .action(paste(daedalus_proto::PaneId::new(), data.clone()))
            .await
            .is_err()
    );
    assert_eq!(daemon.rpc(paste(pane_id, data)).await, Reply::Ok);
    let images = std::fs::read_dir(daemon.directory.path().join("terminal-images"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(images.len(), 1);
    let file = images[0].path();
    assert_eq!(
        image::open(&file).unwrap().to_rgba8().get_pixel(0, 0).0,
        [1, 2, 3, 255]
    );
    #[cfg(unix)]
    daemon.wait_for_text(pane_id, ".png").await;
    daemon.finish().await;
}

#[tokio::test]
async fn phase_09_typed_task_trees_recover() {
    use daedalus_proto::task_tree::{Axis, SplitNode, from_flat};
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("phase_09_typed_task_trees_recover");
    let workspace_id = daemon.workspace().await;
    let mut panes = vec![];
    for _ in 0..3 {
        panes.push(daemon.spawn(workspace_id, PaneRole::Service).await.id);
    }
    let read = Action::TerminalTaskTrees { workspace_id };
    let save = |layout| Action::TerminalSaveTaskTrees {
        workspace_id,
        layout,
    };
    let ActionValue::TaskTrees(mut layout) = daemon.action(read.clone()).await.unwrap() else {
        panic!()
    };
    let tab = TerminalTask {
        id: Uuid::new_v4(),
        name: "Deploy".into(),
        panes: panes.clone(),
        vertical: false,
        ratio: 40,
    };
    let key = tab.id.to_string();
    let mut tree = from_flat(&tab).unwrap();
    let SplitNode::Split { second, .. } = &mut tree else {
        panic!()
    };
    let SplitNode::Split { axis, .. } = second.as_mut() else {
        panic!()
    };
    *axis = Axis::Vertical;
    layout.tasks.tabs.push(TerminalTask {
        id: Uuid::new_v4(),
        name: "Review".into(),
        panes: vec![],
        ..tab.clone()
    });
    layout.tasks.tabs.push(tab);
    layout.trees.insert(key.clone(), tree.clone());
    let mut invalid = layout.clone();
    invalid.trees.insert(
        key.clone(),
        tree.map_leaves(&|id| Some(if id == panes[2] { panes[1] } else { id }))
            .unwrap(),
    );
    assert!(daemon.action(save(invalid)).await.is_err());
    let ActionValue::TaskTrees(saved) = daemon.action(save(layout.clone())).await.unwrap() else {
        panic!()
    };
    assert_eq!(saved.tasks.revision, layout.tasks.revision + 1);
    assert!(daemon.action(save(layout)).await.is_err());
    let mut legacy = tasks(&mut daemon, workspace_id).await;
    // A flat client may reorder tasks by ID without seeing the nested tree.
    legacy.tabs.reverse();
    let ActionValue::Tasks(reordered) = daemon
        .action(Action::TerminalSaveTasks {
            workspace_id,
            tasks: legacy.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(reordered.tabs, legacy.tabs);
    assert_eq!(reordered.revision, saved.tasks.revision + 1);
    let mut saved = saved;
    saved.tasks = reordered.clone();
    legacy = reordered;
    legacy.tabs[0].vertical = true;
    assert!(
        daemon
            .action(Action::TerminalSaveTasks {
                workspace_id,
                tasks: legacy
            })
            .await
            .is_err()
    );
    let mut daemon = recovery::restart_legacy(daemon).await;
    assert_eq!(
        daemon.action(read.clone()).await.unwrap(),
        ActionValue::TaskTrees(saved)
    );
    let ActionValue::Recovered(outcomes) = daemon
        .action(Action::RecoveryGroup {
            workspace_id,
            selected: panes.clone(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let ActionValue::TaskTrees(after) = daemon.action(read).await.unwrap() else {
        panic!()
    };
    let mapped = tree
        .map_leaves(&|id| {
            Some(
                outcomes
                    .iter()
                    .find(|o| o.pane_id == id)
                    .unwrap()
                    .pane
                    .as_ref()
                    .unwrap()
                    .id,
            )
        })
        .unwrap();
    assert_eq!(after.trees[&key], mapped);
    assert!(mapped.matches(&after.tasks.tabs[0]));
}

#[tokio::test]
async fn typed_move_shell_updates_both_workspaces() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_move_shell_updates_both_workspaces");
    let workspace_id = daemon.workspace().await;
    let root_dir = daemon.project.join("other");
    std::fs::create_dir(&root_dir).unwrap();
    let Reply::WorkspaceCreated(other) = daemon
        .rpc(Action::CreateManualWorkspace {
            root_dir,
            name: "Other".into(),
        })
        .await
    else {
        panic!()
    };
    let destination = other.id;
    let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let service = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    let mut layout = tasks(&mut daemon, workspace_id).await;
    layout.names.insert(pane_id.to_string(), "Viewer".into());
    let tab = TerminalTask {
        id: Uuid::new_v4(),
        name: "Deploy".into(),
        panes: vec![pane_id, service],
        vertical: false,
        ratio: 40,
    };
    let tree = daedalus_proto::task_tree::from_flat(&tab).unwrap();
    let trees = [(tab.id.to_string(), tree)].into_iter().collect();
    layout.tabs.push(tab);
    daemon
        .action(Action::TerminalSaveTaskTrees {
            workspace_id,
            layout: daedalus_proto::task_tree::TaskLayout {
                tasks: layout,
                trees,
            },
        })
        .await
        .unwrap();
    let original = tasks(&mut daemon, workspace_id).await;
    let target = tasks(&mut daemon, destination).await;
    let transfer = |pane_id, destination, destination_revision| Action::TerminalMovePane {
        workspace_id,
        pane_id,
        destination,
        revision: original.revision,
        destination_revision,
    };
    for request in [
        transfer(service, destination, target.revision),
        transfer(pane_id, workspace_id, original.revision),
        transfer(pane_id, WorkspaceId::new(), 0),
        transfer(pane_id, destination, target.revision + 1),
    ] {
        assert!(daemon.action(request).await.is_err());
    }
    assert_eq!(tasks(&mut daemon, workspace_id).await, original);
    assert_eq!(tasks(&mut daemon, destination).await, target);
    let request = transfer(pane_id, destination, target.revision);
    let ActionValue::TaskTrees(source) = daemon.action(request.clone()).await.unwrap() else {
        panic!()
    };
    assert!(source.trees.is_empty());
    assert_eq!(source.tasks.tabs[0].panes, [service]);
    assert_eq!(source.tasks.revision, original.revision + 1);
    assert!(daemon.action(request).await.is_err());
    let moved = daemon.state(destination).await;
    assert_eq!(moved.panes.len(), 1);
    assert_eq!(moved.panes[0].workspace_id, destination);
    assert_eq!(moved.panes[0].id, pane_id);
    let updated = tasks(&mut daemon, destination).await;
    assert_eq!(updated.revision, target.revision + 1);
    assert_eq!(updated.names[&pane_id.to_string()], "Viewer");
    daemon
        .action(Action::TerminalMovePane {
            workspace_id: destination,
            pane_id,
            destination: workspace_id,
            revision: updated.revision,
            destination_revision: source.tasks.revision,
        })
        .await
        .unwrap();
    assert!(daemon.state(destination).await.panes.is_empty());
    let mut daemon = recovery::restart_legacy(daemon).await;
    assert!(tasks(&mut daemon, destination).await.names.is_empty());
    let shell = spawned(
        daemon
            .rpc(Action::RecoveryOpen {
                workspace_id,
                pane_id,
                resume: false,
                cols: 80,
                rows: 24,
            })
            .await,
    );
    assert_eq!(
        tasks(&mut daemon, workspace_id).await.names[&shell.id.to_string()],
        "Viewer"
    );
    daemon.finish().await;
}

#[tokio::test]
async fn typed_terminal_records_persist() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_terminal_records_persist");
    let workspace_id = daemon.workspace().await;
    let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let read = Action::TerminalRecords { workspace_id };
    let ActionValue::Records(records) = daemon.action(read.clone()).await.unwrap() else {
        panic!()
    };
    let save = Action::TerminalSaveRecords {
        workspace_id,
        pane_id,
        revision: records.revision,
        labels: Some(vec!["Regression".into()]),
        kept: None,
        remove: false,
    };
    let ActionValue::Records(saved) = daemon.action(save.clone()).await.unwrap() else {
        panic!()
    };
    assert!(daemon.action(save).await.is_err());
    let mut daemon = recovery::restart_legacy(daemon).await;
    let ActionValue::Records(restored) = daemon.action(read).await.unwrap() else {
        panic!()
    };
    assert_eq!(restored.labels, saved.labels);
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn finished_records_survive_restart_independently_of_recovery() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let pane_id = spawned(
        daemon
            .rpc(Action::SpawnPane {
                workspace_id,
                role: PaneRole::Runner,
                shell: None,
                command: Some(shell("read go; echo private-text; exit 7")),
                cols: 80,
                rows: 24,
                env: Default::default(),
            })
            .await,
    )
    .id;
    daemon
        .rpc(Action::TerminalBytes {
            pane_id,
            data: b"go\r".to_vec(),
        })
        .await;
    let read = Action::TerminalRecords { workspace_id };
    let revision = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let ActionValue::Records(records) = daemon.action(read.clone()).await.unwrap() else {
                panic!()
            };
            if let Some(record) = records.finished.first() {
                assert_eq!(record.code, Some(7));
                assert_eq!(record.pane_id, pane_id);
                assert!(
                    !serde_json::to_string(record)
                        .unwrap()
                        .contains("private-text")
                );
                break records.revision;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let kept = daemon
        .action(Action::TerminalSaveRecords {
            workspace_id,
            pane_id,
            revision,
            labels: None,
            kept: Some(true),
            remove: false,
        })
        .await
        .unwrap();
    daemon.rpc(Action::ClosePane { pane_id }).await;
    let mut daemon = recovery::restart(daemon).await;
    assert_eq!(daemon.action(read).await.unwrap(), kept);
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let ActionValue::Recovery(recovery) = daemon
        .action(Action::RecoveryList { workspace_id })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(recovery.entries.is_empty());
    daemon.finish().await;
}

#[tokio::test]
async fn move_live_target() {
    use daedalus_proto::task_tree::{Direction, PaneDestination};
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("move_live_target");
    let source = daemon.workspace().await;
    let pane = daemon.spawn(source, PaneRole::Agent).await.id;
    let root_dir = daemon.project.join("target");
    std::fs::create_dir(&root_dir).unwrap();
    let Reply::WorkspaceCreated(other) = daemon
        .rpc(Action::CreateManualWorkspace {
            root_dir,
            name: "Other".into(),
        })
        .await
    else {
        panic!()
    };
    let other = other.id;
    let neighbor = daemon.spawn(other, PaneRole::Service).await.id;
    let mut target = tasks(&mut daemon, other).await;
    target.tabs.push(TerminalTask {
        id: Uuid::new_v4(),
        name: "Build".into(),
        panes: vec![neighbor],
        vertical: false,
        ratio: 50,
    });
    daemon
        .action(Action::TerminalSaveTasks {
            workspace_id: other,
            tasks: target,
        })
        .await
        .unwrap();
    let target = tasks(&mut daemon, other).await;
    let original = tasks(&mut daemon, source).await;
    let place = |workspace_id, pane_id, revision, destination| Action::TerminalPlacePane {
        workspace_id,
        pane_id,
        revision,
        destination,
    };
    let split = |workspace_id, revision, neighbor, ratio| PaneDestination::Split {
        workspace_id,
        revision,
        neighbor,
        direction: Direction::Up,
        ratio,
    };
    let valid = split(other, target.revision, neighbor, 35);
    for destination in [
        split(other, target.revision, daedalus_proto::PaneId::new(), 35),
        split(other, target.revision, neighbor, 86),
        split(WorkspaceId::new(), target.revision, neighbor, 35),
        split(other, target.revision + 1, neighbor, 35),
    ] {
        assert!(
            daemon
                .action(place(source, pane, original.revision, destination))
                .await
                .is_err()
        );
    }
    assert!(
        daemon
            .action(place(source, pane, original.revision + 1, valid.clone()))
            .await
            .is_err()
    );
    assert!(
        daemon
            .action(place(
                other,
                neighbor,
                target.revision,
                PaneDestination::NewWorkspace {
                    name: "Bound".into()
                }
            ))
            .await
            .is_err()
    );
    assert_eq!(tasks(&mut daemon, source).await, original);
    assert_eq!(tasks(&mut daemon, other).await, target);
    #[cfg(unix)]
    {
        daemon
            .rpc(Action::TerminalBytes {
                pane_id: pane,
                data: b"move_cookie=preserved; echo move-$(echo ready)\r".to_vec(),
            })
            .await;
        daemon.wait_for_text(pane, "move-ready").await;
    }
    assert_eq!(
        daemon
            .action(place(source, pane, original.revision, valid))
            .await
            .unwrap(),
        ActionValue::PanePlaced {
            workspace_id: other
        }
    );
    assert!(daemon.state(source).await.panes.is_empty());
    let split = tasks(&mut daemon, other).await;
    assert_eq!(split.tabs[0].panes, [pane, neighbor]);
    assert!(split.tabs[0].vertical);
    assert_eq!(split.tabs[0].ratio, 35);
    let tab = PaneDestination::NewTab {
        workspace_id: other,
        revision: split.revision,
        name: "Shell".into(),
    };
    daemon
        .action(place(other, pane, split.revision, tab))
        .await
        .unwrap();
    let moved = tasks(&mut daemon, other).await;
    assert_eq!(moved.revision, split.revision + 1);
    assert_eq!(moved.tabs[0].panes, [neighbor]);
    assert_eq!(moved.tabs[1].panes, [pane]);
    let create = PaneDestination::NewWorkspace {
        name: "Separate".into(),
    };
    let ActionValue::PanePlaced { workspace_id } = daemon
        .action(place(other, pane, moved.revision, create))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_ne!(workspace_id, other);
    let saved = tasks(&mut daemon, workspace_id).await;
    assert_eq!(saved.tabs[0].panes, [pane]);
    assert_eq!(daemon.state(workspace_id).await.panes[0].id, pane);
    let previous = tasks(&mut daemon, other).await;
    assert!(previous.tabs[1].panes.is_empty());
    #[cfg(unix)]
    {
        daemon
            .rpc(Action::TerminalBytes {
                pane_id: pane,
                data: b"echo cookie-$move_cookie\r".to_vec(),
            })
            .await;
        daemon.wait_for_text(pane, "cookie-preserved").await;
    }
    let mut daemon = recovery::restart_legacy(daemon).await;
    assert_eq!(tasks(&mut daemon, workspace_id).await, saved);
    assert_eq!(tasks(&mut daemon, other).await, previous);
    daemon.finish().await;
}
