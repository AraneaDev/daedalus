use super::*;
use daedalus_proto::actions_v2::RecoveryState;

pub(super) async fn restart(daemon: TypedFixture) -> TypedFixture {
    restart_with_state(daemon, false).await
}

pub(super) async fn restart_legacy(daemon: TypedFixture) -> TypedFixture {
    restart_with_state(daemon, true).await
}

async fn restart_with_state(daemon: TypedFixture, legacy: bool) -> TypedFixture {
    drop(daemon.client);
    daemon.shutdown.send(()).unwrap();
    daemon.task.await.unwrap().unwrap();
    if legacy {
        let path = daemon.directory.path().join("state.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for ws in state["workspaces"].as_array_mut().unwrap() {
            if let Some(panes) = ws
                .get_mut("recovery")
                .and_then(|r| r.get_mut("panes"))
                .and_then(|p| p.as_array_mut())
            {
                for pane in panes {
                    pane.as_object_mut().unwrap().remove("auto_shell");
                }
            }
        }
        std::fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    }
    let mut next = TypedFixture::bind_at(daemon.directory, None, None, None).await;
    next.evidence_scenario = daemon.evidence_scenario;
    next
}

async fn recovery(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> RecoveryState {
    let ActionValue::Recovery(state) = daemon
        .action(Action::RecoveryList { workspace_id })
        .await
        .unwrap()
    else {
        panic!("expected a recovery snapshot");
    };
    state
}

#[tokio::test]
async fn typed_recovery_opens_only_the_chosen_shell_once() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_recovery_opens_only_the_chosen_shell_once");
    let workspace_id = daemon.workspace().await;
    assert!(!recovery(&mut daemon, workspace_id).await.history_enabled);
    assert_eq!(
        daemon
            .rpc(Action::RecoveryHistory {
                workspace_id,
                enabled: true
            })
            .await,
        Reply::Ok
    );
    let agent = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let service = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    let closed = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    assert_eq!(
        daemon.rpc(Action::ClosePane { pane_id: closed }).await,
        Reply::Ok
    );
    let mut daemon = restart_legacy(daemon).await;
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let saved = recovery(&mut daemon, workspace_id).await;
    assert!(saved.history_enabled);
    assert_eq!(
        saved.entries.iter().map(|e| e.pane_id).collect::<Vec<_>>(),
        [agent, service]
    );
    assert!(
        saved
            .entries
            .iter()
            .all(|e| e.available && e.resume.is_none())
    );
    let open = |resume| Action::RecoveryOpen {
        workspace_id,
        pane_id: agent,
        resume,
        cols: 80,
        rows: 24,
    };
    assert!(daemon.action(open(true)).await.is_err());
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(daemon.session),
        request: open(false),
    };
    let reply = daemon.call(call.clone()).await.unwrap();
    assert_eq!(daemon.call(call).await.unwrap(), reply);
    let ActionValue::Rpc(value) = reply.result else {
        panic!("expected a shell");
    };
    let pane = spawned(*value);
    assert_ne!(pane.id, agent);
    assert_eq!(pane.role, PaneRole::Agent);
    assert_eq!(pane.workspace_id, workspace_id);
    assert!(daemon.action(open(false)).await.is_err());
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 1);
    assert_eq!(
        daemon.rpc(Action::RecoveryClear { workspace_id }).await,
        Reply::Ok
    );
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, service);
    assert!(remaining.entries[0].history.is_empty());
    let discard = Action::RecoveryDiscard {
        workspace_id,
        pane_id: service,
    };
    assert_eq!(daemon.rpc(discard.clone()).await, Reply::Ok);
    assert!(daemon.action(discard).await.is_err());
    assert_eq!(
        daemon
            .rpc(Action::RecoveryHistory {
                workspace_id,
                enabled: false
            })
            .await,
        Reply::Ok
    );
    let mut daemon = restart_legacy(daemon).await;
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert!(!remaining.history_enabled);
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, pane.id);
    assert!(remaining.entries[0].history.is_empty());
    daemon.finish().await;
}

#[tokio::test]
async fn automated_callers_cannot_discover_or_act_on_private_recovery_entries() {
    let mut daemon =
        TypedFixture::bind(Some("shared-fixture"), None, Some("automation-fixture")).await;
    daemon
        .wire(ClientMessage::Authenticate {
            token: "automation-fixture".into(),
        })
        .await
        .unwrap();
    let workspace_id = WorkspaceId::new();
    let pane_id = daedalus_proto::PaneId::new();
    for request in [
        Action::RecoveryList { workspace_id },
        Action::RecoveryHistory {
            workspace_id,
            enabled: true,
        },
        Action::RecoveryClear { workspace_id },
        Action::RecoveryDiscard {
            workspace_id,
            pane_id,
        },
        Action::RecoveryGroup {
            workspace_id,
            selected: vec![pane_id],
            cols: 80,
            rows: 24,
        },
        Action::RecoveryOpen {
            workspace_id,
            pane_id,
            resume: true,
            cols: 80,
            rows: 24,
        },
    ] {
        let id = request.id();
        assert!(
            matches!(
                daemon.action(request).await,
                Err(ProtoError::Unauthorized(_))
            ),
            "{id}"
        );
    }
    daemon.finish().await;
}

#[tokio::test]
async fn typed_recovery_group_opens_only_selected_shells() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_recovery_group_opens_only_selected_shells");
    let workspace_id = daemon.workspace().await;
    let agent = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let service = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    let runner = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    let mut daemon = restart_legacy(daemon).await;
    let group = |selected| Action::RecoveryGroup {
        workspace_id,
        selected,
        cols: 80,
        rows: 24,
    };
    assert!(daemon.action(group(vec![agent, agent])).await.is_err());
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let ActionValue::Recovered(results) = daemon.action(group(vec![service, agent])).await.unwrap()
    else {
        panic!("expected per-pane results")
    };
    assert_eq!(
        results.iter().map(|r| r.pane_id).collect::<Vec<_>>(),
        [service, agent]
    );
    assert!(
        results
            .iter()
            .all(|r| r.pane.is_some() && r.error.is_none())
    );
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, runner);
    daemon.finish().await;
}

#[cfg(target_os = "linux")]
mod cold {
    use super::*;
    use daedalus_proto::actions_v2::TerminalTask;
    use daedalus_proto::task_tree::from_flat;
    use std::fs;

    async fn killable_daemon(shell: &str) -> TypedFixture {
        killable_daemon_at(TempDir::new().unwrap(), shell).await
    }

    async fn killable_daemon_at(directory: TempDir, shell: &str) -> TypedFixture {
        let project = directory.path().join("project");
        fs::create_dir_all(&project).unwrap();
        let socket = directory.path().join("control.sock");
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
            .arg("--socket")
            .arg(&socket)
            .arg("--runtime-dir")
            .arg(directory.path().join("runtime"))
            .arg("--events-socket")
            .arg(directory.path().join("events.sock"))
            .arg("--state-file")
            .arg(directory.path().join("state.json"))
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .env("HOME", directory.path())
            .env("SHELL", shell)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let client = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(stream) = IpcStream::connect(&socket).await {
                    break stream;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let (shutdown, done) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = done.await;
            child.kill().await
        });
        TypedFixture {
            directory,
            project,
            client,
            shutdown,
            task,
            next_id: 0,
            session: Uuid::new_v4(),
            evidence_scenario: None,
        }
    }

    async fn exercise(mut daemon: TypedFixture, force: bool) {
        let workspace_id = daemon.workspace().await;
        let a = daemon.project.join("a");
        let b = daemon.project.join("b");
        let marker = daemon.project.join("replayed");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let first = daemon.spawn(workspace_id, PaneRole::Service).await.id;
        let second = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
        let mut manual = vec![];
        for role in [PaneRole::Agent, PaneRole::Runner] {
            manual.push(
                spawned(
                    daemon
                        .rpc(Action::SpawnPane {
                            workspace_id,
                            role,
                            shell: None,
                            cols: 80,
                            rows: 24,
                            env: Default::default(),
                            command: Some(vec![
                                "/bin/sh".into(),
                                "-c".into(),
                                "touch replayed; exec /bin/cat".into(),
                            ]),
                        })
                        .await,
                )
                .id,
            );
        }
        let read = Action::TerminalTaskTrees { workspace_id };
        let ActionValue::TaskTrees(mut layout) = daemon.action(read.clone()).await.unwrap() else {
            panic!()
        };
        for (name, panes, ratio) in [
            ("Build", vec![first, manual[0]], 35),
            ("Test", vec![manual[1], second], 60),
        ] {
            let tab = TerminalTask {
                id: Uuid::new_v4(),
                name: name.into(),
                panes,
                vertical: ratio == 60,
                ratio,
            };
            layout
                .trees
                .insert(tab.id.to_string(), from_flat(&tab).unwrap());
            layout.tasks.tabs.push(tab);
        }
        daemon
            .action(Action::TerminalSaveTaskTrees {
                workspace_id,
                layout: layout.clone(),
            })
            .await
            .unwrap();
        for (pane_id, dir) in [(first, "a"), (second, "b")] {
            daemon
                .rpc(Action::TerminalBytes {
                    pane_id,
                    data: format!("touch replayed; cd {dir}\r").into_bytes(),
                })
                .await;
        }
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let state = daemon.state(workspace_id).await;
                let saved = fs::read_to_string(daemon.directory.path().join("state.json")).unwrap();
                if state.panes[0].cwd.as_ref() == Some(&a)
                    && state.panes[1].cwd.as_ref() == Some(&b)
                    && (!force
                        || (saved.contains(a.to_str().unwrap())
                            && saved.contains(b.to_str().unwrap())))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("shell directory change was not captured");
        fs::remove_file(&marker).unwrap();
        let mut daemon = restart(daemon).await;
        let panes = daemon.state(workspace_id).await.panes;
        assert_eq!(panes.len(), 2);
        let shell_cwds = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let panes = daemon.state(workspace_id).await.panes;
                if let Some(paths) = panes.into_iter().map(|p| p.cwd).collect::<Option<Vec<_>>>() {
                    break paths;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(shell_cwds, [a, b]);
        assert!(!marker.exists());
        for path in &shell_cwds {
            assert!(!path.join("replayed").exists());
        }
        assert_eq!(
            recovery(&mut daemon, workspace_id)
                .await
                .entries
                .iter()
                .map(|e| e.pane_id)
                .collect::<Vec<_>>(),
            manual
        );
        let ActionValue::TaskTrees(restored) = daemon.action(read).await.unwrap() else {
            panic!()
        };
        // Focus is viewer-local. Its tab ID and leaf position must still resolve.
        for (index, old) in [first, second].into_iter().enumerate() {
            assert_ne!(panes[index].id, old);
            let tab = &mut layout.tasks.tabs[index];
            tab.panes[index] = panes[index].id;
            layout
                .trees
                .insert(tab.id.to_string(), from_flat(tab).unwrap());
        }
        assert_eq!(restored.tasks.tabs, layout.tasks.tabs);
        assert_eq!(restored.trees, layout.trees);
        daemon.finish().await;
    }

    #[tokio::test]
    async fn recovery_cold_start_shell_without_directory_integration() {
        let mut daemon = killable_daemon("/bin/sh").await;
        let workspace_id = daemon.workspace().await;
        let folder = daemon.project.join("nested");
        fs::create_dir(&folder).unwrap();
        let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
        daemon
            .rpc(Action::TerminalBytes {
                pane_id,
                data: b"cd nested\r".to_vec(),
            })
            .await;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let state = fs::read_to_string(daemon.directory.path().join("state.json")).unwrap();
                if state.contains(folder.to_str().unwrap()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the shell process directory was not saved");
        let mut daemon = restart(daemon).await;
        let panes = daemon.state(workspace_id).await.panes;
        assert_eq!(panes.len(), 1);
        daemon
            .rpc(Action::TerminalBytes {
                pane_id: panes[0].id,
                data: b"touch resumed\r".to_vec(),
            })
            .await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !folder.join("resumed").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        daemon.finish().await;
    }

    #[tokio::test]
    async fn recovery_cold_start_relative_default_does_not_run_project_shell() {
        let mut daemon = killable_daemon("/bin/bash").await;
        let workspace_id = daemon.workspace().await;
        let nested = daemon.project.join("nested");
        fs::create_dir(&nested).unwrap();
        std::os::unix::fs::symlink("/bin/bash", nested.join("bash")).unwrap();
        let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
        daemon
            .rpc(Action::TerminalBytes {
                pane_id,
                data: b"cd nested\r".to_vec(),
            })
            .await;
        tokio::time::timeout(Duration::from_secs(8), async {
            while !fs::read_to_string(daemon.directory.path().join("state.json"))
                .unwrap()
                .contains(nested.to_str().unwrap())
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        drop(daemon.client);
        daemon.shutdown.send(()).unwrap();
        daemon.task.await.unwrap().unwrap();
        let mut daemon = killable_daemon_at(daemon.directory, "./bash").await;
        assert!(daemon.state(workspace_id).await.panes.is_empty());
        assert_eq!(
            recovery(&mut daemon, workspace_id).await.entries[0].pane_id,
            pane_id
        );
        daemon.finish().await;
    }

    #[tokio::test]
    async fn recovery_cold_start_deleted_directory_never_selects_sibling() {
        let mut daemon = TypedFixture::start().await;
        let workspace_id = daemon.workspace().await;
        let old = daemon.project.join("work");
        fs::create_dir(&old).unwrap();
        fs::create_dir(daemon.project.join("work (deleted)")).unwrap();
        let pane_id = spawned(
            daemon
                .rpc(Action::TerminalNewShell {
                    workspace_id,
                    sibling: None,
                    cwd: Some(old.display().to_string()),
                    cols: 80,
                    rows: 24,
                })
                .await,
        )
        .id;
        fs::remove_dir(&old).unwrap();
        let mut daemon = restart(daemon).await;
        assert!(daemon.state(workspace_id).await.panes.is_empty());
        let saved = recovery(&mut daemon, workspace_id).await;
        assert_eq!(saved.entries[0].pane_id, pane_id);
        assert_eq!(saved.entries[0].cwd, old.display().to_string());
        assert!(!saved.entries[0].available);
        daemon.finish().await;
    }

    #[tokio::test]
    async fn recovery_cold_start_shutdown() {
        exercise(TypedFixture::start().await, false).await;
    }

    #[tokio::test]
    async fn recovery_cold_start_killed_after_directory_save() {
        exercise(killable_daemon("/bin/bash").await, true).await;
    }
}

#[tokio::test]
async fn recovery_cold_start_missing_directory_keeps_manual_choice() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let missing = daemon.project.join("gone");
    std::fs::create_dir(&missing).unwrap();
    let old = spawned(
        daemon
            .rpc(Action::TerminalNewShell {
                workspace_id,
                sibling: None,
                cwd: Some(missing.display().to_string()),
                cols: 80,
                rows: 24,
            })
            .await,
    )
    .id;
    let closed = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    daemon.rpc(Action::ClosePane { pane_id: closed }).await;
    drop(daemon.client);
    daemon.shutdown.send(()).unwrap();
    daemon.task.await.unwrap().unwrap();
    std::fs::remove_dir(&missing).unwrap();
    let mut daemon = TypedFixture::bind_at(daemon.directory, None, None, None).await;
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let saved = recovery(&mut daemon, workspace_id).await;
    assert_eq!(saved.entries.len(), 1);
    assert_eq!(saved.entries[0].pane_id, old);
    assert!(!saved.entries[0].available);
    std::fs::create_dir(&missing).unwrap();
    daemon
        .rpc(Action::RecoveryOpen {
            workspace_id,
            pane_id: old,
            resume: false,
            cols: 80,
            rows: 24,
        })
        .await;
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 1);
    daemon.finish().await;
}

#[tokio::test]
async fn handoff_refusal_keeps_job_until_explicit_restart_restores_only_shell() {
    async fn marker(project: &std::path::Path, name: &str) -> Vec<u8> {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(value) = std::fs::read(project.join(name))
                    && !value.is_empty()
                {
                    break value;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("missing marker {name}"))
    }

    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let old_shell = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    // The command reports its own PID on both sides of the refused attempt.
    #[cfg(unix)]
    let command = [
        "/bin/sh",
        "-c",
        "echo $$ > started; read line; echo $$ > alive; exec cat",
    ]
    .map(String::from);
    #[cfg(windows)]
    let command = [
        "powershell.exe", "-NoProfile", "-Command",
        "Set-Content started $PID; [Console]::ReadLine(); Set-Content alive $PID; [Console]::ReadLine()",
    ].map(String::from);
    let job = spawned(
        daemon
            .rpc(Action::SpawnPane {
                workspace_id,
                role: PaneRole::Runner,
                shell: None,
                cols: 80,
                rows: 24,
                env: Default::default(),
                command: Some(command.into()),
            })
            .await,
    )
    .id;
    let pid = marker(&daemon.project, "started").await;
    assert!(
        std::str::from_utf8(&pid)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap()
            > 0
    );
    // Unsupported hosts must reject even a valid request. On supported hosts force the
    // equivalent refusal by requesting zero panes.
    let jobs = if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        "[]"
    } else {
        r#"[{"role":"runner","argv":["daedalusd","--version"]}]"#
    };
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .arg("--socket")
        .arg(daemon.directory.path().join("control.sock"))
        .args(["--live-panes", jobs])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reason = String::from_utf8_lossy(&output.stderr);
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert!(reason.contains("Explicit restart"), "{reason}");
    } else {
        assert!(
            reason.contains("unexpected argument '--live-panes'"),
            "{reason}"
        );
        let local = daedalusd::supervisor::LiveCapabilities::probe();
        assert!(
            local
                .negotiate(local, 2)
                .unwrap_err()
                .to_string()
                .contains("Explicit restart")
        );
    }
    daemon
        .rpc(Action::TerminalBytes {
            pane_id: job,
            data: b"continue\r".to_vec(),
        })
        .await;
    assert_eq!(marker(&daemon.project, "alive").await, pid);
    std::fs::remove_file(daemon.project.join("started")).unwrap();

    let mut daemon = restart(daemon).await;
    let panes = daemon.state(workspace_id).await.panes;
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].role, PaneRole::Service);
    assert_ne!(panes[0].id, old_shell);
    daemon
        .rpc(Action::TerminalBytes {
            pane_id: panes[0].id,
            data: b"echo resumed > resumed\r".to_vec(),
        })
        .await;
    marker(&daemon.project, "resumed").await;
    let manual = recovery(&mut daemon, workspace_id).await.entries;
    assert_eq!(manual.len(), 1);
    assert_eq!(manual[0].pane_id, job);
    assert!(!daemon.project.join("started").exists());
    daemon.finish().await;
}
