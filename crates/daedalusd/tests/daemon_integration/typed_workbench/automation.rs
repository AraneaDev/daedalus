use super::*;
use daedalus_proto::actions_v2::AutomationRule;

#[tokio::test]
async fn typed_automation_forwards_one_failure_across_reconnect_and_respects_disable() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario =
        Some("typed_automation_forwards_one_failure_across_reconnect_and_respects_disable");
    let workspace_id = daemon.workspace().await;
    let spawn = |role, script| Action::SpawnPane {
        workspace_id,
        role,
        shell: None,
        command: Some(shell(script)),
        cols: 120,
        rows: 24,
        env: Default::default(),
    };
    let agent = spawned(
        daemon
            .rpc(spawn(
                PaneRole::Agent,
                "echo READY; read answer; echo SENT_BY_MISTAKE; exec sleep 60",
            ))
            .await,
    )
    .id;
    let other = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    daemon.wait_for_text(agent, "READY").await;
    // Printing READY marks the agent as active until the detector observes quiet.
    tokio::time::timeout(Duration::from_secs(8), async {
        while !daemon
            .state(workspace_id)
            .await
            .panes
            .iter()
            .any(|pane| pane.id == agent && pane.agent_state == Some(AgentState::Idle))
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("agent never reached idle before the failure");
    let status = || Action::AutomationStatus { workspace_id };
    for enabled in [true, false] {
        let runner = spawned(
            daemon
                .rpc(spawn(
                    PaneRole::Runner,
                    "read go; echo AUTO_IPC_''MARKER; exit 17",
                ))
                .await,
        )
        .id;
        let mut rule = AutomationRule {
            saved: None,
            id: Uuid::new_v4(),
            source: runner,
            trigger: "runner_failed".into(),
            action: "forward_failure".into(),
            target: Some(agent),
            enabled: true,
        };
        let edit = |rule| Action::AutomationRule { workspace_id, rule };
        let call = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: Some(daemon.session),
            request: edit(rule.clone()),
        };
        daemon.call(call.clone()).await.unwrap();
        if !enabled {
            rule.enabled = false;
            daemon.action(edit(rule.clone())).await.unwrap();
        }
        let cursor = daemon.events(None).await.cursor;
        daemon
            .rpc(Action::TerminalBytes {
                pane_id: runner,
                data: b"go\r".to_vec(),
            })
            .await;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Reply::FailureTrace(Some(_)) =
                    daemon.rpc(Action::FailureTrace { pane_id: runner }).await
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        if enabled {
            daemon.wait_for_text(agent, "AUTO_IPC_MARKER").await;
        }
        daemon.client = IpcStream::connect(&daemon.directory.path().join("control.sock"))
            .await
            .unwrap();
        // Reconnecting clients reread events and may retry a confirmed request ID.
        daemon.events(Some(cursor)).await;
        daemon.events(Some(cursor)).await;
        daemon.call(call).await.unwrap();
        let ActionValue::Automation(state) = daemon.action(status()).await.unwrap() else {
            panic!()
        };
        assert_eq!(
            state
                .rules
                .iter()
                .filter(|r| r.id == rule.id)
                .collect::<Vec<_>>(),
            [&rule]
        );
        assert_eq!(state.reports.len(), 1);
        assert!(
            state.reports[0].message.contains("without Enter"),
            "{:?}",
            state.reports
        );
        for (pane_id, query, expected) in [
            (agent, "AUTO_IPC_MARKER", 1),
            (agent, "SENT_BY_MISTAKE", 0),
            (other, "AUTO_IPC_MARKER", 0),
        ] {
            let Reply::SearchMatches { matches, .. } = daemon
                .rpc(Action::SearchPane {
                    pane_id,
                    query: query.into(),
                    case_sensitive: true,
                })
                .await
            else {
                panic!()
            };
            assert_eq!(matches.len(), expected, "{query}");
        }
    }
    daemon.finish().await;
}

#[tokio::test]
async fn typed_saved_rules_are_hidden_from_legacy_readers() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_saved_rules_are_hidden_from_legacy_readers");
    let workspace_id = daemon.workspace().await;
    let source = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    let rule = AutomationRule {
        id: Uuid::new_v4(),
        source,
        trigger: "runner_failed".into(),
        action: "record".into(),
        target: None,
        enabled: true,
        saved: Some(daedalus_proto::actions_v2::SavedScope {
            provider: None,
            condition: "always".into(),
        }),
    };
    daemon
        .action(Action::AutomationRule {
            workspace_id,
            rule: rule.clone(),
        })
        .await
        .unwrap();
    let ActionValue::Automation(legacy) = daemon
        .action(Action::AutomationStatus { workspace_id })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!legacy.saving_available && legacy.rules.is_empty());
    let ActionValue::Automation(saved) = daemon
        .action(Action::AutomationSaved { workspace_id })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(saved.saving_available);
    assert_eq!(saved.rules, [rule]);
    daemon.finish().await;
}
