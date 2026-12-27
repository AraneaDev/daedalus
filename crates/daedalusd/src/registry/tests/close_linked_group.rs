use super::*;

fn git(repo: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_repo(repo: &std::path::Path) {
    git(repo, &["init", "-b", "main"]);
    git(
        repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    );
}

#[tokio::test]
async fn close_linked_group_requires_current_review_and_preserves_checkouts() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("primary");
    let other = dir.path().join("other");
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&other).unwrap();
    init_repo(&repo);
    let state_path = dir.path().join("state.json");
    let open = || {
        Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(state_path.clone())),
        )
    };
    let registry = open();
    registry.set_worktrees_dir(dir.path().join("worktrees"));
    let primary = registry
        .create_workspace("primary".into(), repo.clone(), HashMap::new())
        .await
        .unwrap();
    let unrelated = registry
        .create_workspace("other".into(), other, HashMap::new())
        .await
        .unwrap();
    assert!(
        registry
            .preview_close_group(primary.id)
            .await
            .unwrap()
            .is_none()
    );
    let link = registry
        .create_worktree_workspace(repo.clone(), "topic".into(), true, HashMap::new())
        .await
        .unwrap();
    registry.with_nudges(|nudges| {
        for id in [primary.id, link.id, unrelated.id] {
            nudges.seed_idle_task(id);
        }
        assert!(nudges.waiting(std::time::Instant::now()).is_empty());
    });
    let assert_group_nudges = |present| {
        registry.with_nudges(|nudges| {
            nudges.assert_idle_task(primary.id, present);
            nudges.assert_idle_task(link.id, present);
            nudges.assert_idle_task(unrelated.id, true);
        })
    };
    let dirty = link.root_dir.join("unsaved");
    std::fs::write(&dirty, "keep").unwrap();
    assert!(
        registry
            .preview_close_group(link.id)
            .await
            .unwrap()
            .is_none()
    );
    let (result, committed) = registry
        .close_workspace_with_team(primary.id, false, WorktreeRemoval::Keep, false, None)
        .await;
    assert!(!committed);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains(&link.id.to_string())
    );
    assert!(
        registry
            .close_workspace(primary.id, false, WorktreeRemoval::Keep)
            .await
            .is_err()
    );

    assert_group_nudges(true);
    let review = || async {
        registry
            .preview_close_group(primary.id)
            .await
            .unwrap()
            .unwrap()
    };
    let before = review().await;
    assert_eq!(before.members.len(), 2);
    let extra = registry
        .create_worktree_workspace(repo.clone(), "second".into(), true, HashMap::new())
        .await
        .unwrap();
    assert!(registry.close_workspace_group(&before).await.is_err());
    let deferred = registry
        .workspaces
        .write()
        .await
        .remove(&extra.id)
        .unwrap()
        .to_persisted();
    registry.deferred_workspaces.write().await.push(deferred);
    let before = review().await;
    assert!(
        before
            .members
            .iter()
            .any(|member| member.id == extra.id && member.deferred)
    );
    let duplicate = registry
        .create_workspace("duplicate".into(), link.root_dir.clone(), HashMap::new())
        .await
        .unwrap();
    assert!(registry.close_workspace_group(&before).await.is_err());
    registry.with_nudges(|nudges| nudges.seed_idle_task(duplicate.id));
    registry
        .close_workspace(duplicate.id, false, WorktreeRemoval::Keep)
        .await
        .unwrap();
    registry.with_nudges(|nudges| nudges.assert_idle_task(duplicate.id, false));
    assert_group_nudges(true);
    let pane = registry
        .spawn_pane(
            link.id,
            PaneRole::Runner,
            Some(interactive_shell_command()),
            None,
            80,
            24,
            HashMap::new(),
        )
        .await
        .unwrap();
    assert!(registry.close_workspace_group(&before).await.is_err());
    let mut stale = review().await;
    stale
        .members
        .iter_mut()
        .find(|member| member.id == link.id)
        .unwrap()
        .panes[0]
        .root_pid = Some(0);
    assert!(registry.close_workspace_group(&stale).await.is_err());

    let backup = dir.path().join("state.saved");
    std::fs::rename(&state_path, &backup).unwrap();
    std::fs::create_dir(&state_path).unwrap();
    assert!(matches!(
        registry.close_workspace_group(&review().await).await,
        Err(ProtoError::IoError(_))
    ));
    assert_eq!(registry.list_workspaces().await.len(), 3);
    assert_eq!(registry.deferred_workspaces.read().await.len(), 1);
    assert!(registry.get_pane(pane.id).await.is_ok());
    assert_group_nudges(true);
    std::fs::remove_dir(&state_path).unwrap();
    std::fs::rename(&backup, &state_path).unwrap();
    registry
        .close_workspace_group(&review().await)
        .await
        .unwrap();
    assert_group_nudges(false);
    assert!(registry.get_pane(pane.id).await.is_err());
    assert!(registry.deferred_workspaces.read().await.is_empty());
    assert_eq!(registry.list_workspaces().await.len(), 1);
    registry.close_all().await;
    let restored = open();
    assert_eq!(restored.restore_persisted_workspaces().await.unwrap(), 1);
    assert_eq!(restored.list_workspaces().await[0].id, unrelated.id);
    assert_eq!(std::fs::read_to_string(dirty).unwrap(), "keep");
    assert_eq!(worktree::discover_worktrees(&repo).unwrap().len(), 3);
    git(&repo, &["show-ref", "--verify", "refs/heads/topic"]);
    git(&repo, &["show-ref", "--verify", "refs/heads/second"]);
}

#[tokio::test]
async fn close_linked_group_protects_late_git_init_and_releases_a_redundant_primary() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let registry = test_registry(dir.path());
    registry.set_worktrees_dir(dir.path().join("worktrees"));
    let primary = registry
        .create_workspace("primary".into(), repo.clone(), HashMap::new())
        .await
        .unwrap();
    assert!(primary.project.repository.is_none());
    init_repo(&repo);
    let linked = registry
        .create_worktree_workspace(repo.clone(), "linked".into(), true, HashMap::new())
        .await
        .unwrap();
    let review = registry
        .preview_close_group(primary.id)
        .await
        .unwrap()
        .unwrap();
    assert!(review.members.iter().any(|member| member.id == linked.id));
    let (result, committed) = registry
        .close_workspace_with_team(primary.id, false, WorktreeRemoval::Keep, false, None)
        .await;
    assert!(!committed);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains(&linked.id.to_string())
    );

    let duplicate = registry
        .create_workspace("duplicate".into(), repo.clone(), HashMap::new())
        .await
        .unwrap();
    assert!(registry.close_workspace_group(&review).await.is_err());
    for id in [primary.id, duplicate.id] {
        assert!(registry.preview_close_group(id).await.unwrap().is_none());
        let (result, committed) = registry
            .close_workspace_with_team(id, false, WorktreeRemoval::Keep, true, None)
            .await;
        assert!(result.is_err());
        assert!(!committed);
    }
    registry
        .close_workspace(duplicate.id, false, WorktreeRemoval::Keep)
        .await
        .unwrap();
    assert!(
        registry
            .close_workspace(primary.id, false, WorktreeRemoval::Keep)
            .await
            .is_err()
    );
    assert_eq!(
        registry
            .preview_close_group(primary.id)
            .await
            .unwrap()
            .unwrap(),
        review
    );
    assert!(
        registry
            .close_workspace_group(&review)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn close_linked_group_reprobes_a_subdirectory_that_became_a_repository() {
    let dir = TempDir::new().unwrap();
    let outer = dir.path().join("outer");
    let nested = outer.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    init_repo(&outer);
    let registry = test_registry(dir.path());
    registry.set_worktrees_dir(dir.path().join("worktrees"));
    let parent = registry
        .create_workspace("outer".into(), outer, HashMap::new())
        .await
        .unwrap();
    let primary = registry
        .create_workspace("nested".into(), nested.clone(), HashMap::new())
        .await
        .unwrap();
    assert!(parent.project.repository.is_some());
    assert_eq!(primary.project.repository, parent.project.repository);
    assert!(
        registry
            .preview_close_group(primary.id)
            .await
            .unwrap()
            .is_none()
    );

    init_repo(&nested);
    let linked = registry
        .create_worktree_workspace(nested, "nested-topic".into(), true, HashMap::new())
        .await
        .unwrap();
    let (result, committed) = registry
        .close_workspace_with_team(primary.id, false, WorktreeRemoval::Keep, false, None)
        .await;
    assert!(!committed);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains(&linked.id.to_string())
    );
    assert!(
        registry
            .close_workspace(primary.id, false, WorktreeRemoval::Keep)
            .await
            .is_err()
    );
    let review = registry
        .preview_close_group(primary.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(review.members.len(), 2);
    assert!(review.members.iter().any(|member| member.id == linked.id));
    assert!(
        registry
            .close_workspace_group(&review)
            .await
            .unwrap()
            .is_empty()
    );
    let remaining = registry.list_workspaces().await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, parent.id);
    assert!(linked.root_dir.is_dir());
}

#[cfg(unix)]
#[tokio::test]
async fn close_linked_group_rechecks_legacy_alias_after_restart() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let linked = dir.path().join("linked");
    let alias = repo.join("legacy");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    git(
        &repo,
        &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
    );
    std::os::unix::fs::symlink(&linked, &alias).unwrap();
    let store = StateStore::new(dir.path().join("state.json"));
    let open = || {
        Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(16).0,
            Some(store.clone()),
        )
    };
    let registry = open();
    let primary = registry
        .create_workspace("primary".into(), repo, HashMap::new())
        .await
        .unwrap();
    let link = registry
        .create_workspace("topic".into(), alias, HashMap::new())
        .await
        .unwrap();
    let before = registry
        .preview_close_group(primary.id)
        .await
        .unwrap()
        .unwrap();
    registry.close_all().await;
    drop(registry);
    let mut snapshot = store.load().unwrap();
    snapshot
        .workspaces
        .iter_mut()
        .find(|entry| entry.id == link.id)
        .unwrap()
        .registered_checkout_root = None;
    store.save(&snapshot).unwrap();

    let registry = open();
    assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 2);
    assert!(registry.close_workspace_group(&before).await.is_err());
    assert!(registry.preview_close_group(primary.id).await.is_err());
    assert!(
        registry
            .close_workspace(primary.id, false, WorktreeRemoval::Keep)
            .await
            .is_err()
    );
    assert_eq!(store.load().unwrap().workspaces.len(), 2);
    assert!(linked.is_dir());
}

#[tokio::test]
async fn close_linked_group_reports_unverified_stops_after_commit() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    let store = StateStore::new(dir.path().join("state.json"));
    let registry = Registry::new_with_state_store(
        test_supervisor(),
        ShellIntegration::prepare(dir.path()).unwrap(),
        broadcast::channel(16).0,
        Some(store.clone()),
    );
    registry.set_worktrees_dir(dir.path().join("worktrees"));
    let primary = registry
        .create_workspace("primary".into(), repo.clone(), HashMap::new())
        .await
        .unwrap();
    let link = registry
        .create_worktree_workspace(repo, "topic".into(), true, HashMap::new())
        .await
        .unwrap();
    let pane = PaneId::new();
    let handle = PaneHandle::availability_fixture(
        PaneSummary {
            id: pane,
            workspace_id: link.id,
            role: PaneRole::Agent,
            status: PaneStatus::Idle,
            cols: 80,
            rows: 24,
            cwd: None,
            last_exit_code: None,
            has_failure_trace: false,
            agent_state: None,
            program_status: None,
            tab_activity: None,
            launch_preset: None,
            assignment_id: None,
            session_name: None,
            default_shell_fallback: None,
            pinned: false,
        },
        || PaneStatus::Idle,
        || false,
        Default::default,
    );
    registry.panes.write().await.insert(pane, handle);
    registry
        .workspaces
        .write()
        .await
        .get_mut(&link.id)
        .unwrap()
        .pane_ids
        .push(pane);
    let review = registry
        .preview_close_group(primary.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        registry.close_workspace_group(&review).await.unwrap(),
        [pane]
    );
    assert!(registry.list_workspaces().await.is_empty());
    assert!(store.load().unwrap().workspaces.is_empty());
    assert!(registry.close_workspace_group(&review).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn job_group_close_stops_both_members_only_after_save() {
    use crate::registry::jobs::JobOwner;
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("primary");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    let state_path = dir.path().join("state.json");
    let registry = Registry::new_with_state_store(
        test_supervisor(),
        ShellIntegration::prepare(dir.path()).unwrap(),
        broadcast::channel(16).0,
        Some(StateStore::new(state_path.clone())),
    );
    registry.set_worktrees_dir(dir.path().join("worktrees"));
    let primary = registry
        .create_workspace("primary".into(), repo.clone(), HashMap::new())
        .await
        .unwrap();
    let link = registry
        .create_worktree_workspace(repo, "topic".into(), true, HashMap::new())
        .await
        .unwrap();
    let owner = JobOwner::Local;
    let mut keys = Vec::new();
    for workspace in [primary.id, link.id] {
        keys.push(
            registry
                .run_job(workspace, vec!["/bin/sleep".into(), "30".into()], || {
                    Ok(owner)
                })
                .await
                .unwrap(),
        );
    }
    let review = registry
        .preview_close_group(primary.id)
        .await
        .unwrap()
        .unwrap();
    let backup = dir.path().join("backup");
    std::fs::rename(&state_path, &backup).unwrap();
    std::fs::create_dir(&state_path).unwrap();
    assert!(matches!(
        registry.close_workspace_group(&review).await,
        Err(ProtoError::IoError(_))
    ));
    assert_eq!(registry.list_workspaces().await.len(), 2);
    for &key in &keys {
        assert_eq!(registry.jobs.read(key, owner, 0).unwrap().exit, None);
    }
    std::fs::remove_dir(&state_path).unwrap();
    std::fs::rename(backup, &state_path).unwrap();
    registry.close_workspace_group(&review).await.unwrap();
    assert!(registry.list_workspaces().await.is_empty());
    for key in keys {
        assert_eq!(registry.jobs.read(key, owner, 0).unwrap().exit, Some(None));
    }
}
