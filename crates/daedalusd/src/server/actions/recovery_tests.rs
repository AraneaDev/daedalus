use super::*;
use crate::persistence::StateStore;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use daedalus_proto::actions_v2::RecoveryState;
use daedalus_proto::{Assignment, PaneId, PaneRole, PaneSummary};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;

fn registry(root: &Path) -> Registry {
    Registry::new_with_state_store(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(root).unwrap(),
        tokio::sync::broadcast::channel(64).0,
        Some(StateStore::new(root.join("private/state.json"))),
    )
}

fn call(request: ActionRequest) -> ActionCall {
    ActionCall {
        session_id: Some(Uuid::new_v4()),
        request_id: Some(Uuid::new_v4()),
        request,
    }
}

async fn person(registry: &Registry, request: ActionRequest) -> Result<ActionValue, ProtoError> {
    Ok(
        execute(registry, call(request), ActionOrigin::HumanAuthenticated)
            .await?
            .result,
    )
}

async fn list(registry: &Registry, workspace_id: WorkspaceId) -> RecoveryState {
    let ActionValue::Recovery(state) =
        person(registry, ActionRequest::RecoveryList { workspace_id })
            .await
            .unwrap()
    else {
        panic!("expected recovery list")
    };
    state
}

fn opened(reply: ActionValue) -> PaneSummary {
    let ActionValue::Rpc(payload) = reply else {
        panic!("expected RPC")
    };
    let ResponsePayload::PaneSpawned(pane) = *payload else {
        panic!("expected pane")
    };
    pane
}

#[tokio::test]
async fn split_launch_keeps_owner_across_passive_views_until_explicit_claim() {
    let root = tempfile::tempdir().unwrap();
    let registry = registry(root.path());
    let workspace = registry
        .create_workspace("Build".into(), root.path().into(), Default::default())
        .await
        .unwrap();
    let launch = call(ActionRequest::TerminalNewShell {
        workspace_id: workspace.id,
        sibling: None,
        cwd: None,
        cols: 63,
        rows: 37,
    });
    let owner = launch.session_id;
    let pane_id = opened(
        execute(&registry, launch, ActionOrigin::HumanAuthenticated)
            .await
            .unwrap()
            .result,
    )
    .id;
    let updates = ActionRequest::TerminalUpdates {
        pane_id,
        after: None,
    };
    let resize = ActionRequest::TerminalResize {
        pane_id,
        cols: 120,
        rows: 50,
    };
    let viewer = Some(Uuid::new_v4());
    for session in [Some(Uuid::new_v4()), viewer] {
        assert!(
            registry
                .execute_workspace_action(resize.clone(), session)
                .await
                .is_err()
        );
        let (ActionValue::Terminal(view), _, _) = registry
            .execute_workspace_action(updates.clone(), session)
            .await
            .unwrap()
        else {
            panic!()
        };
        let grid = view.snapshot.unwrap();
        assert_eq!((view.resize_owner, grid.cols, grid.rows), (owner, 63, 37));
    }
    registry
        .execute_workspace_action(ActionRequest::TakeResizeOwnership { pane_id }, viewer)
        .await
        .unwrap();
    registry
        .execute_workspace_action(resize, viewer)
        .await
        .unwrap();
    let (ActionValue::Terminal(view), _, _) = registry
        .execute_workspace_action(updates, owner)
        .await
        .unwrap()
    else {
        panic!()
    };
    let grid = view.snapshot.unwrap();
    assert_eq!((view.resize_owner, grid.cols, grid.rows), (viewer, 120, 50));
    registry.close_pane(pane_id).await.unwrap();
}

async fn until(check: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn typed_recovery_restarts_dormant_resumes_once_and_never_replays_assignments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let executable = root.join("claude");
    let launches = root.join("launches");
    fs::write(&executable, "#!/bin/sh\necho \"$*\" >> launches\nprintf '\\033[31mRendered output\\033[0m\\n'\nexec /bin/cat\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join(".daedalus.toml"),
        format!("[env]\nPATH = {:?}\n", root),
    )
    .unwrap();
    let first = registry(root);
    let workspace_id = first
        .create_workspace_with_mode("fixture".into(), root.into(), Default::default(), true)
        .await
        .unwrap()
        .id;
    let history = |enabled| ActionRequest::RecoveryHistory {
        workspace_id,
        enabled,
    };
    assert!(!list(&first, workspace_id).await.history_enabled);
    person(&first, history(true)).await.unwrap();
    let session = Uuid::new_v4();
    let mut setup = Vec::new();
    for role in PaneRole::ALL {
        let mut argv = vec![executable.to_str().unwrap().to_owned(), role.label().into()];
        if role == PaneRole::Agent {
            argv = vec![
                executable.to_str().unwrap().into(),
                "--session-id".into(),
                session.to_string(),
                "--private-flag".into(),
            ];
        }
        setup.push(Assignment {
            id: format!("panel-{role}"),
            name: format!("Assigned {role}"),
            role,
            argv,
        });
    }
    first
        .set_project_setup(workspace_id, setup.clone())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for expected in setup {
        let pane = opened(
            person(
                &first,
                ActionRequest::LaunchAssignment {
                    workspace_id,
                    expected,
                    cols: 80,
                    rows: 24,
                },
            )
            .await
            .unwrap(),
        );
        ids.push(pane.id);
    }
    until(|| fs::read_to_string(&launches).is_ok_and(|s| s.lines().count() == 3)).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            first.refresh_recovery().await;
            let file = fs::read_to_string(root.join("private/state.json")).unwrap();
            if file.matches("Rendered output").count() == 3 {
                let state: serde_json::Value = serde_json::from_str(&file).unwrap();
                let recovery = state["workspaces"][0]["recovery"].to_string();
                assert!(!recovery.contains("--private-flag") && !recovery.contains("PATH"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let ws = second.list_workspaces().await.remove(0);
    assert!(ws.panes.is_empty() && !ws.needs_default_panes());
    let saved = list(&second, workspace_id).await;
    assert_eq!(
        saved.entries.iter().map(|p| p.pane_id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        saved.entries[0].resume,
        Some(format!("Claude Code · {session}"))
    );
    assert!(
        saved
            .entries
            .iter()
            .all(|p| p.history == "Rendered output" && p.available)
    );
    assert_eq!(fs::read_to_string(&launches).unwrap().lines().count(), 3);
    let open = |pane_id, resume| ActionRequest::RecoveryOpen {
        workspace_id,
        pane_id,
        resume,
        cols: 80,
        rows: 24,
    };
    assert!(person(&second, open(ids[1], true)).await.is_err());
    let service = opened(person(&second, open(ids[1], false)).await.unwrap());
    assert_eq!(service.assignment_id.as_deref(), Some("panel-service"));
    assert!(
        second
            .get_pane(service.id)
            .await
            .unwrap()
            .assignment()
            .is_none()
    );
    let (a, b) = tokio::join!(
        person(&second, open(ids[0], true)),
        person(&second, open(ids[0], true))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let agent = opened(a.or(b).unwrap());
    assert_ne!(agent.id, ids[0]);
    assert_eq!(agent.role, PaneRole::Agent);
    until(|| fs::read_to_string(&launches).is_ok_and(|s| s.lines().count() == 4)).await;
    assert_eq!(
        fs::read_to_string(&launches)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
        format!("--resume {session}")
    );
    second.close_pane(service.id).await.unwrap();
    person(&second, ActionRequest::RecoveryClear { workspace_id })
        .await
        .unwrap();
    second.close_all().await;
    let third = registry(root);
    third.restore_persisted_workspaces().await.unwrap();
    let saved = list(&third, workspace_id).await;
    assert_eq!(
        saved.entries.iter().map(|p| p.pane_id).collect::<Vec<_>>(),
        [agent.id, ids[2]]
    );
    assert!(saved.history_enabled && saved.entries.iter().all(|p| p.history.is_empty()));
    let discard = || ActionRequest::RecoveryDiscard {
        workspace_id,
        pane_id: ids[2],
    };
    person(&third, discard()).await.unwrap();
    assert!(person(&third, discard()).await.is_err());
    person(&third, history(false)).await.unwrap();
    third.stop_workspace(workspace_id).await.unwrap();
    assert!(list(&third, workspace_id).await.entries.is_empty());
    assert_eq!(fs::read_to_string(&launches).unwrap().lines().count(), 4);
}

#[tokio::test]
async fn typed_terminal_actions_require_person_even_for_recovery_and_layout_reads() {
    let directory = tempfile::tempdir().unwrap();
    let registry = registry(directory.path());
    let workspace_id = WorkspaceId::new();
    let pane_id = PaneId::new();
    for request in [
        ActionRequest::TerminalTasks { workspace_id },
        ActionRequest::TerminalPlacePane {
            workspace_id,
            pane_id,
            revision: 0,
            destination: daedalus_proto::task_tree::PaneDestination::NewWorkspace {
                name: "Separate".into(),
            },
        },
        ActionRequest::TerminalSaveTasks {
            workspace_id,
            tasks: Default::default(),
        },
        ActionRequest::TerminalNewShell {
            workspace_id,
            sibling: None,
            cwd: None,
            cols: 80,
            rows: 24,
        },
        ActionRequest::TerminalPasteImage {
            workspace_id,
            pane_id,
            png: String::new(),
        },
        ActionRequest::RecoveryList { workspace_id },
        ActionRequest::RecoveryOpen {
            workspace_id,
            pane_id,
            resume: false,
            cols: 80,
            rows: 24,
        },
        ActionRequest::RecoveryHistory {
            workspace_id,
            enabled: true,
        },
        ActionRequest::RecoveryClear { workspace_id },
        ActionRequest::RecoveryDiscard {
            workspace_id,
            pane_id,
        },
    ] {
        assert!(matches!(
            execute(
                &registry,
                call(request),
                ActionOrigin::AutomationAuthenticated
            )
            .await,
            Err(ProtoError::Unauthorized(_))
        ));
    }
}

#[tokio::test]
async fn recovery_keeps_missing_directories_and_never_leaks_opted_out_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let nested = root.join("child");
    fs::create_dir(&nested).unwrap();
    let first = registry(root);
    let workspace_id = first
        .create_workspace("one".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    let other = first
        .create_workspace("two".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    person(
        &first,
        ActionRequest::RecoveryHistory {
            workspace_id: other,
            enabled: true,
        },
    )
    .await
    .unwrap();
    let command = format!(
        "printf '\\033]7;file://localhost{}\\007secret-output\\n'; exec /bin/cat",
        nested.display()
    );
    let pane_id = first
        .spawn_pane(
            workspace_id,
            PaneRole::Runner,
            Some(vec!["/bin/sh".into(), "-c".into(), command]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let handle = first.get_pane(pane_id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.summary().await.unwrap().cwd.as_ref() != Some(&nested) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    first.close_all().await;
    fs::remove_dir(&nested).unwrap();
    let raw = fs::read_to_string(root.join("private/state.json")).unwrap();
    assert!(!raw.contains("secret-output"));
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let saved = list(&second, workspace_id).await;
    assert!(!saved.history_enabled && !saved.entries[0].available);
    assert_eq!(saved.entries[0].cwd, nested.to_str().unwrap());
    assert!(list(&second, other).await.entries.is_empty());
    assert!(
        person(
            &second,
            ActionRequest::RecoveryDiscard {
                workspace_id: other,
                pane_id
            }
        )
        .await
        .is_err()
    );
    let open = || ActionRequest::RecoveryOpen {
        workspace_id,
        pane_id,
        resume: false,
        cols: 80,
        rows: 24,
    };
    assert!(person(&second, open()).await.is_err());
    assert_eq!(list(&second, workspace_id).await.entries.len(), 1);
    fs::create_dir(&nested).unwrap();
    let fresh = opened(person(&second, open()).await.unwrap());
    assert_ne!(fresh.id, pane_id);
    assert_eq!(fresh.role, PaneRole::Runner);
    second.close_all().await;
}

#[tokio::test]
async fn recovery_offers_a_fresh_shell_after_an_expired_native_session() {
    for (provider, flag) in [("codex", "resume"), ("agy", "--conversation")] {
        expired_native_session(provider, flag).await;
    }
}

async fn expired_native_session(provider: &str, flag: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let executable = root.join(provider);
    fs::write(&executable, "#!/bin/sh\nif [ -f started ]; then echo expired; exit 42; fi\n: > started\necho original\nexec /bin/cat\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join(".daedalus.toml"),
        format!("[env]\nPATH = {:?}\n", root),
    )
    .unwrap();
    let first = registry(root);
    let workspace_id = first
        .create_workspace("fixture".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    first
        .recovery_history(workspace_id, Some(true))
        .await
        .unwrap();
    let session = Uuid::new_v4();
    let original = first
        .spawn_pane(
            workspace_id,
            PaneRole::Agent,
            Some(vec![
                executable.to_str().unwrap().into(),
                flag.into(),
                session.to_string(),
            ]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap();
    let handle = first.get_pane(original.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.activity().await.unwrap().last_output.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let open = |pane_id, resume| ActionRequest::RecoveryOpen {
        workspace_id,
        pane_id,
        resume,
        cols: 80,
        rows: 24,
    };
    let failed = opened(person(&second, open(original.id, true)).await.unwrap());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            second.refresh_recovery().await;
            if list(&second, workspace_id)
                .await
                .entries
                .first()
                .is_some_and(|e| e.history == "expired")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let state = list(&second, workspace_id).await;
    assert_eq!(state.reopened.unwrap()[&failed.id.to_string()], "original");
    assert_eq!(state.entries.len(), 1);
    assert_eq!(state.entries[0].pane_id, failed.id);
    assert!(state.entries[0].resume.is_none());
    assert!(person(&second, open(failed.id, true)).await.is_err());
    let fresh = opened(person(&second, open(failed.id, false)).await.unwrap());
    assert_ne!(fresh.id, failed.id);
    let state = list(&second, workspace_id).await;
    assert!(state.entries.is_empty());
    assert_eq!(
        state.reopened.unwrap()[&fresh.id.to_string()],
        "original\nexpired"
    );
    assert_eq!(second.list_workspaces().await[0].panes.len(), 1);
    second.close_all().await;
    let third = registry(root);
    third.restore_persisted_workspaces().await.unwrap();
    let restored = list(&third, workspace_id).await;
    assert!(restored.reopened.unwrap().is_empty());
    let entries = restored.entries;
    assert!(!entries[0].history.contains("original"));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].pane_id, fresh.id);
    assert!(entries[0].resume.is_none());
}

#[tokio::test]
async fn recovery_reserves_before_spawn_and_rolls_back_a_failed_launch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let executable = root.join("codex");
    let script = "#!/bin/sh\necho launch >> starts\necho 'prior output'\nexec /bin/cat\n";
    fs::write(&executable, script).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join(".daedalus.toml"),
        format!("[env]\nPATH = {:?}\n", root),
    )
    .unwrap();
    let first = registry(root);
    let id = first
        .create_workspace("fixture".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    first.recovery_history(id, Some(true)).await.unwrap();
    let original = first
        .spawn_pane(
            id,
            PaneRole::Agent,
            Some(vec![
                executable.to_str().unwrap().into(),
                "resume".into(),
                Uuid::new_v4().to_string(),
            ]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap();
    let handle = first.get_pane(original.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.activity().await.unwrap().last_output.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let mut tasks = first.terminal_tasks(id).await.unwrap();
    tasks.parked.push(original.id);
    let tasks = first.save_terminal_tasks(id, tasks).await.unwrap();
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let before = list(&second, id).await;
    assert_eq!(before.entries[0].history, "prior output");
    let state = root.join("private/state.json");
    let backup = root.join("private/previous.json");
    fs::rename(&state, &backup).unwrap();
    fs::create_dir(&state).unwrap();
    let open = || second.recovery_open(id, original.id, true, 80, 24);
    assert!(matches!(open().await, Err(ProtoError::IoError(_))));
    assert!(second.list_workspaces().await[0].panes.is_empty());
    assert_eq!(list(&second, id).await, before);
    fs::remove_dir(&state).unwrap();
    fs::rename(&backup, &state).unwrap();
    let saved = fs::read(&state).unwrap();
    let failure = second
        .resume_during_change(id, original.id, || {
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o600)).unwrap();
        })
        .await;
    assert!(
        matches!(failure, Err(ProtoError::InvalidRequest(_))),
        "{failure:?}"
    );
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(fs::read(&state).unwrap(), saved);
    assert_eq!(second.terminal_tasks(id).await.unwrap(), tasks);
    assert_eq!(list(&second, id).await, before);
    assert_eq!(fs::read_to_string(root.join("starts")).unwrap(), "launch\n");
    let fresh = open().await.unwrap();
    assert_ne!(fresh.id, original.id);
    let updated = second.terminal_tasks(id).await.unwrap();
    assert_eq!(updated.parked, [fresh.id]);
    assert_eq!(updated.revision, tasks.revision + 1);
    let committed = fs::read_to_string(&state).unwrap();
    assert!(committed.contains(&fresh.id.to_string()));
    assert!(!committed.contains(&original.id.to_string()) && !committed.contains("prior output"));
    // Read before shutdown or any later save can supply a missing binding.
    let snapshot = StateStore::new(state).load_snapshot().unwrap().unwrap();
    let workspace = snapshot.workspaces.iter().find(|ws| ws.id == id).unwrap();
    let replacement = workspace
        .recovery
        .panes
        .iter()
        .find(|p| p.id == fresh.id)
        .unwrap();
    let session = replacement
        .verified_session(
            id,
            &workspace.root_dir,
            &std::collections::HashMap::from([("PATH".into(), root.display().to_string())]),
        )
        .unwrap();
    assert_eq!(Some(session.label()), before.entries[0].resume);
    assert!(open().await.is_err());
    second.close_all().await;
}

async fn group_fixture(root: &Path) -> (Registry, WorkspaceId, Vec<PaneId>) {
    let first = registry(root);
    let id = first
        .create_workspace("fixture".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    let mut ids = Vec::new();
    for path in [nested.as_path(), root] {
        ids.push(
            first
                .new_shell(id, None, Some(path.display().to_string()), 80, 24, None)
                .await
                .unwrap()
                .id,
        );
    }
    let mut tasks = first.terminal_tasks(id).await.unwrap();
    tasks.tabs.push(daedalus_proto::actions_v2::TerminalTask {
        id: Uuid::new_v4(),
        name: "Build".into(),
        panes: ids.clone(),
        vertical: true,
        ratio: 40,
    });
    first.save_terminal_tasks(id, tasks).await.unwrap();
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    (second, id, ids)
}

async fn group(
    registry: &Registry,
    workspace_id: WorkspaceId,
    selected: Vec<PaneId>,
) -> Vec<daedalus_proto::actions_v2::RecoveryOutcome> {
    let ActionValue::Recovered(outcomes) = person(
        registry,
        ActionRequest::RecoveryGroup {
            workspace_id,
            selected,
            cols: 80,
            rows: 24,
        },
    )
    .await
    .unwrap() else {
        panic!("expected per-pane results")
    };
    outcomes
}

#[tokio::test]
async fn phase_07_group_missing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (registry, id, ids) = group_fixture(dir.path()).await;
    let nested = dir.path().join("nested");
    fs::remove_dir(&nested).unwrap();
    let results = group(&registry, id, ids.clone()).await;
    assert!(results[0].error.as_ref().unwrap().contains("directory"));
    let opened = results[1].pane.as_ref().unwrap().id;
    let remaining = list(&registry, id).await;
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, ids[0]);
    fs::create_dir(&nested).unwrap();
    let retry = group(&registry, id, vec![ids[0]]).await;
    let tasks = registry.terminal_tasks(id).await.unwrap();
    assert_eq!(
        tasks.tabs[0].panes,
        [retry[0].pane.as_ref().unwrap().id, opened]
    );
    assert!(list(&registry, id).await.entries.is_empty());
    registry.close_all().await;
}

#[tokio::test]
async fn recovery_group_confirmation_reports_only_the_stale_target() {
    let dir = tempfile::tempdir().unwrap();
    let (registry, id, ids) = group_fixture(dir.path()).await;
    let other = registry
        .recovery_open(id, ids[0], false, 80, 24)
        .await
        .unwrap();
    let results = group(&registry, id, ids.clone()).await;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].pane_id, ids[0]);
    assert!(results[0].error.is_some() && results[0].pane.is_none());
    assert_eq!(results[1].pane_id, ids[1]);
    assert!(results[1].error.is_none());
    let opened = results[1].pane.as_ref().unwrap();
    assert_eq!(
        registry.terminal_tasks(id).await.unwrap().tabs[0].panes,
        [other.id, opened.id]
    );
    assert!(list(&registry, id).await.entries.is_empty());
    assert_eq!(registry.list_workspaces().await[0].panes.len(), 2);
    registry.close_all().await;
}

#[tokio::test]
async fn phase_07_group_concurrent_viewers() {
    let dir = tempfile::tempdir().unwrap();
    let (registry, id, ids) = group_fixture(dir.path()).await;
    let (a, b) = tokio::join!(
        group(&registry, id, ids.clone()),
        group(&registry, id, ids.clone())
    );
    for pane_id in ids {
        assert_eq!(
            a.iter()
                .chain(&b)
                .filter(|r| r.pane_id == pane_id && r.pane.is_some())
                .count(),
            1
        );
    }
    assert_eq!(registry.list_workspaces().await[0].panes.len(), 2);
    registry.close_all().await;
}

#[tokio::test]
async fn resume_provider_identity_failed_direct_resume_only_offers_a_shell_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let executable = root.join("codex");
    fs::write(&executable, "#!/bin/sh\nexit 42\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let first = registry(root);
    let id = first
        .create_workspace("fixture".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    let original = first
        .spawn_pane(
            id,
            PaneRole::Agent,
            Some(vec![
                executable.to_str().unwrap().into(),
                "resume".into(),
                Uuid::new_v4().to_string(),
            ]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap();
    let handle = first.get_pane(original.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(
            handle.summary().await.unwrap().status,
            daedalus_proto::PaneStatus::Exited { code: Some(42) }
        ) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let saved = list(&second, id).await;
    assert_eq!(saved.entries.len(), 1);
    let entry = &saved.entries[0];
    assert_eq!(entry.pane_id, original.id);
    assert!(entry.available && entry.resume.is_none());
    assert!(
        second
            .recovery_open(id, original.id, true, 80, 24)
            .await
            .is_err()
    );
    second.close_all().await;
}

#[tokio::test]
async fn resume_provider_identity_recheck_at_open() {
    check_changed_provider(true).await;
}

#[tokio::test]
async fn resume_provider_identity_rejects_replaced_executable() {
    check_changed_provider(false).await;
}

async fn check_changed_provider(change_account: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let executable = root.join("codex");
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    for bin in [&executable, &other.join("codex")] {
        fs::write(bin, "#!/bin/sh\nif [ -n \"$DAEDALUS_SESSION_TOKEN\" ]; then : > leaked; fi\necho launch >> starts\nexec /bin/cat\n").unwrap();
        fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = root.join("profile");
    fs::create_dir(&profile).unwrap();
    let account = profile.join("auth.json");
    fs::write(&account, "fixture").unwrap();
    fs::write(
        root.join(".daedalus.toml"),
        format!("[env]\nPATH = {root:?}\nCODEX_HOME = {profile:?}\n"),
    )
    .unwrap();
    let first = registry(root);
    let id = first
        .create_workspace("fixture".into(), root.into(), Default::default())
        .await
        .unwrap()
        .id;
    let spawn = |argv| {
        first.spawn_pane(
            id,
            PaneRole::Agent,
            Some(argv),
            None,
            80,
            24,
            Default::default(),
        )
    };
    let original = spawn(vec![
        executable.display().to_string(),
        "resume".into(),
        Uuid::new_v4().to_string(),
    ])
    .await
    .unwrap();
    let impostor = other.join("codex").display().to_string();
    spawn(vec![impostor.clone()]).await.unwrap();
    spawn(vec![impostor, "resume".into(), Uuid::new_v4().to_string()])
        .await
        .unwrap();
    let starts = root.join("starts");
    until(|| fs::read_to_string(&starts).is_ok_and(|s| s.lines().count() == 3)).await;
    first.close_all().await;
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let saved = list(&second, id).await;
    let offers = saved
        .entries
        .iter()
        .filter(|e| e.resume.is_some())
        .map(|e| e.pane_id)
        .collect::<Vec<_>>();
    assert!(offers.contains(&original.id));
    let resume = || second.recovery_open(id, original.id, true, 80, 24);
    if change_account {
        fs::rename(&account, profile.join("old")).unwrap();
        fs::write(&account, "changed").unwrap();
    } else {
        fs::rename(&executable, root.join("saved-program")).unwrap();
        fs::copy(other.join("codex"), &executable).unwrap();
    }
    assert!(matches!(resume().await, Err(ProtoError::InvalidRequest(_))));
    assert!(
        list(&second, id)
            .await
            .entries
            .iter()
            .all(|e| e.resume.is_none())
    );
    assert_eq!(offers, [original.id]);
    assert!(!root.join("leaked").exists());
    assert_eq!(fs::read_to_string(starts).unwrap().lines().count(), 3);
    second
        .recovery_open(id, original.id, false, 80, 24)
        .await
        .unwrap();
    second.close_all().await;
}
