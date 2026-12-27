use super::*;

#[cfg(unix)]
#[test]
fn shell_agent_alias_quotes_literal_arguments_and_rejects_terminal_controls() {
    let line = command_line(&["exec".into(), "a'b".into(), "$(exit)".into(), "".into()]).unwrap();
    assert_eq!(line, r#"'/usr/bin/env' '--' 'exec' 'a'\''b' '$(exit)' ''"#);
    for arg in ["\r", "\n", "\x1b", "\t", "\0"] {
        assert!(command_line(&["app".into(), arg.into()]).is_err());
    }
    for program in ["", "A=B", "--help", "-"] {
        assert!(command_line(&[program.into()]).is_err());
    }
}

#[cfg(windows)]
#[tokio::test]
async fn shell_agent_alias_windows_preserves_integrated_prompt_and_draft() {
    use crate::{shell_integration::ShellIntegration, supervisor::Supervisor};
    use daedalus_proto::PaneRole;
    use std::collections::HashMap;

    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new(
        Supervisor::detect(),
        ShellIntegration::prepare(dir.path()).unwrap(),
        tokio::sync::broadcast::channel(64).0,
    );
    let workspace = registry
        .create_workspace("shell".into(), dir.path().into(), HashMap::new())
        .await
        .unwrap();
    let summary = registry
        .spawn_pane(
            workspace.id,
            PaneRole::Agent,
            None,
            Some("powershell.exe".into()),
            240,
            24,
            HashMap::new(),
        )
        .await
        .unwrap();
    let pane = registry.get_pane(summary.id).await.unwrap();
    // The integrated prompt announces its working directory over OSC 7.
    timeout(Duration::from_secs(15), async {
        while pane.summary().await.unwrap().cwd.is_none() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("PowerShell did not report its working directory");

    let wait_for_text = async |text: &str| {
        timeout(Duration::from_secs(15), async {
            while pane.search(text.into(), true).await.unwrap().1.is_empty() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("PowerShell did not display the expected text");
    };
    for draft in [false, true] {
        if draft {
            pane.send_input(b"'manual-' + ".to_vec()).await.unwrap();
            wait_for_text("'manual-' +").await;
        }
        // Refuse even before reserving a name or looking up the pane.
        let aliases = registry.shell_aliases.lock().await;
        let result = registry
            .start_shell_agent(
                pane.id(),
                "review".into(),
                vec![
                    std::env::var("ComSpec").unwrap(),
                    "forbidden a'b $;λ".into(),
                ],
                1000,
            )
            .await;
        assert!(matches!(result, Err(ProtoError::InvalidRequest(message))
            if message.contains("Windows") && message.contains("manually")));
        assert!(aliases.is_empty());
    }
    pane.send_input(b"'ok'\r".to_vec()).await.unwrap();
    wait_for_text("manual-ok").await;
    assert!(
        pane.search("forbidden".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    registry.close_all().await;
}

#[cfg(target_os = "linux")]
mod live {
    use super::*;
    use crate::persistence::StateStore;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::{PaneRole, WorkspaceId};
    use std::collections::HashMap;
    use tempfile::TempDir;

    struct Fixture {
        registry: Registry,
        source: WorkspaceId,
        destination: WorkspaceId,
        dir: TempDir,
    }

    impl Fixture {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let registry = Registry::new_with_state_store(
                Supervisor::with_mode(IsolationMode::PgidFallback),
                ShellIntegration::prepare(root).unwrap(),
                tokio::sync::broadcast::channel(64).0,
                Some(StateStore::new(root.join("private/state.json"))),
            );
            std::fs::write(root.join(".bashrc"), "PS1='fixture_ready> '\n").unwrap();
            let create = |name: &str| {
                registry.create_workspace(name.to_owned(), root.into(), HashMap::new())
            };
            let source = create("source").await.unwrap().id;
            let destination = create("destination").await.unwrap().id;
            Self {
                registry,
                source,
                destination,
                dir,
            }
        }

        async fn shell(&self) -> PaneHandle {
            let pane = self
                .registry
                .spawn_pane(
                    self.source,
                    PaneRole::Agent,
                    None,
                    Some("/bin/bash".into()),
                    100,
                    24,
                    HashMap::from([("HOME".into(), self.dir.path().display().to_string())]),
                )
                .await
                .unwrap();
            let handle = self.registry.get_pane(pane.id).await.unwrap();
            timeout(Duration::from_secs(5), async {
                loop {
                    let screen = handle.snapshot().await.unwrap();
                    if screen.rows_data.iter().any(|row| {
                        row.cells
                            .iter()
                            .map(|c| c.text.as_str())
                            .collect::<String>()
                            .contains("fixture_ready>")
                    }) {
                        break;
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            handle
        }

        async fn launch(
            &self,
            pane: PaneId,
            script: &str,
            budget: u64,
        ) -> Result<ResponsePayload, ProtoError> {
            self.registry
                .start_shell_agent(
                    pane,
                    "review".into(),
                    vec!["/bin/sh".into(), "-c".into(), script.into()],
                    budget,
                )
                .await
        }
    }

    const READY: &str = r"printf '\033]7501;state=idle\007'; read x; :";

    #[tokio::test]
    async fn shell_agent_alias_follows_move_expires_on_exit_and_rejects_stale_input() {
        let f = Fixture::new().await;
        let pane = f.shell().await;
        let other = f.shell().await;
        let reg = &f.registry;
        let launched = f.launch(pane.id(), READY, 3000).await.unwrap();
        let ResponsePayload::ShellAgent { generation, .. } = launched else {
            panic!()
        };
        assert!(
            matches!(f.launch(other.id(), READY, 3000).await, Err(ProtoError::InvalidRequest(s)) if s.contains("already in use"))
        );
        reg.move_pane(f.source, pane.id(), 0, f.destination, 0)
            .await
            .unwrap();
        assert_eq!(reg.resolve_shell_agent("review").await.unwrap(), launched);
        assert_eq!(pane.workspace_id(), f.destination);
        pane.send_input(b"\r".to_vec()).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while reg.resolve_shell_agent("review").await.is_ok() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            pane.send_observed(AgentState::Idle, "stale".into(), vec![], Some(generation))
                .await
                .is_err()
        );
        f.launch(other.id(), READY, 3000).await.unwrap();
        assert_eq!(reg.panes.read().await.len(), 2);
        reg.close_all().await;
    }

    #[tokio::test]
    async fn shell_agent_alias_refuses_draft_unknown_prompt_busy_and_failed_startup() {
        let f = Fixture::new().await;
        let draft = f.shell().await;
        draft.send_input(b"unfinished".to_vec()).await.unwrap();
        assert!(f.launch(draft.id(), READY, 500).await.is_err());
        let direct = f
            .registry
            .spawn_pane(
                f.source,
                PaneRole::Agent,
                Some(vec!["/bin/cat".into()]),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();
        assert!(f.launch(direct.id, READY, 500).await.is_err());
        let blocked = f.shell().await;
        let script = r"printf '\033]7501;state=blocked:kind=permission:msg=eWVz\007'; read x; :";
        assert!(
            matches!(f.launch(blocked.id(), script, 3000).await, Err(ProtoError::InvalidRequest(s)) if s.contains("blocked"))
        );
        assert!(f.launch(blocked.id(), READY, 500).await.is_err());
        let silent = f.shell().await;
        assert!(
            matches!(f.launch(silent.id(), "read x; :", 250).await, Err(ProtoError::InvalidRequest(s)) if s.contains("timed out"))
        );
        assert!(f.registry.resolve_shell_agent("review").await.is_err());
        f.registry.close_all().await;
    }

    #[tokio::test]
    async fn shell_agent_alias_pending_is_private_and_cancelled_start_frees_name() {
        let f = Fixture::new().await;
        let pending = f.shell().await;
        let other = f.shell().await;
        let mut launch = Box::pin(f.launch(pending.id(), "read x; :", 5000));
        let reg = &f.registry;
        let wait_live = async {
            loop {
                let binding = reg
                    .shell_aliases
                    .lock()
                    .await
                    .get("review")
                    .map(|entry| entry.binding);
                if let Some(binding) = binding
                    && pending.shell_generation(binding.generation).await.unwrap()
                {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = &mut launch => panic!("unexpected startup result {result:?}"),
            () = wait_live => {}
        }
        assert!(reg.resolve_shell_agent("review").await.is_err());
        assert!(
            matches!(f.launch(other.id(), READY, 1000).await, Err(ProtoError::InvalidRequest(s)) if s.contains("already in use"))
        );
        drop(launch);
        f.launch(other.id(), READY, 3000).await.unwrap();
        reg.close_all().await;
    }

    #[tokio::test]
    async fn shell_agent_alias_timeout_includes_reservation_before_submission() {
        let f = Fixture::new().await;
        let pane = f.shell().await;
        let lock = f.registry.shell_aliases.lock().await;
        let result = timeout(Duration::from_secs(2), f.launch(pane.id(), READY, 30))
            .await
            .unwrap()
            .unwrap_err();
        assert!(result.to_string().contains("timed out"));
        drop(lock);
        assert!(f.registry.resolve_shell_agent("review").await.is_err());
        f.launch(pane.id(), READY, 3000).await.unwrap();
        f.registry.close_all().await;
    }

    #[tokio::test]
    async fn shell_agent_alias_rejects_replacement_before_first_ready_poll() {
        let f = Fixture::new().await;
        let pane = f.shell().await;
        let script = r"printf '\033]7501;state=idle\007'; exec /bin/cat";
        assert!(f.launch(pane.id(), script, 3000).await.is_err());
        assert!(f.registry.resolve_shell_agent("review").await.is_err());
        assert!(pane.exit_status().is_none());
        f.registry.close_all().await;
    }

    #[tokio::test]
    async fn shell_agent_alias_replacement_in_same_process_releases_alias() {
        let f = Fixture::new().await;
        let pane = f.shell().await;
        let script = r"printf '\033]7501;state=idle\007'; read x; exec /bin/cat";
        let launched = f.launch(pane.id(), script, 3000).await.unwrap();
        let ResponsePayload::ShellAgent { generation, .. } = launched else {
            panic!()
        };
        pane.send_input(b"\r".to_vec()).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while f.registry.resolve_shell_agent("review").await.is_ok() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            pane.send_observed(AgentState::Idle, "stale".into(), vec![], Some(generation))
                .await
                .is_err()
        );
        assert!(pane.exit_status().is_none());
        f.registry.close_all().await;
    }
}

#[cfg(windows)]
#[tokio::test]
async fn codex_link_starts_in_existing_powershell_pane_and_expires_on_close() {
    use crate::{shell_integration::ShellIntegration, supervisor::Supervisor};
    use daedalus_proto::{AgentState, ObservedTurn, PaneRole};
    use std::{collections::HashMap, path::Path};

    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new(
        Supervisor::detect(),
        ShellIntegration::prepare(dir.path()).unwrap(),
        tokio::sync::broadcast::channel(64).0,
    );
    let workspace = registry
        .create_workspace("shell".into(), dir.path().to_owned(), HashMap::new())
        .await
        .unwrap();
    let summary = registry
        .spawn_pane(
            workspace.id,
            PaneRole::Agent,
            None,
            Some(
                std::env::split_paths(&std::env::var_os("PATH").unwrap())
                    .map(|dir| dir.join("pwsh.exe"))
                    .find(|path| path.is_absolute() && path.is_file())
                    .expect("PowerShell 7")
                    .to_string_lossy()
                    .into_owned(),
            ),
            240,
            24,
            HashMap::new(),
        )
        .await
        .unwrap();
    let pane = registry.get_pane(summary.id).await.unwrap();
    let start =
        || registry.start_shell_agent(pane.id(), "review".into(), vec!["codex".into()], 30_000);
    timeout(Duration::from_secs(20), async {
        while pane.summary().await.unwrap().cwd.is_none() {
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert!(start().await.is_err());
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tests/codex-link.ps1");
    let script = fixture.to_string_lossy().replace('\'', "''");
    pane.send_input(
        format!("$env:DAEDALUS_TEST_EXIT='yes'; & '{script}' -Serve; echo ('back-'+'in-shell')\r")
            .into_bytes(),
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(30), async {
        while pane
            .search("Waiting for a Codex alias".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
        {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    let launched = start().await.unwrap();
    let ResponsePayload::ShellAgent {
        pane_id,
        generation,
    } = launched
    else {
        panic!("expected alias")
    };
    assert_eq!(pane_id, pane.id());
    assert_eq!(
        registry.resolve_shell_agent("review").await.unwrap(),
        launched
    );
    assert!(start().await.is_err());
    let turn = pane
        .send_observed(
            AgentState::Idle,
            "literal $(exit 1)".into(),
            vec![],
            Some(generation),
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(10), async {
        while pane.observed_turn(turn).await.unwrap() == ObservedTurn::Pending {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        pane.observed_turn(turn).await.unwrap(),
        ObservedTurn::Complete
    );
    timeout(Duration::from_secs(10), async {
        while pane
            .search("back-in-shell".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
            || registry.resolve_shell_agent("review").await.is_ok()
        {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        pane.send_observed(AgentState::Idle, "stale".into(), vec![], Some(generation))
            .await
            .is_err()
    );
    registry.close_all().await;
}
