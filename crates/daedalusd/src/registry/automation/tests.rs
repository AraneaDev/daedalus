use super::*;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use std::time::Duration;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

async fn fixture() -> (
    tempfile::TempDir,
    Arc<Registry>,
    WorkspaceId,
    AutomationRule,
) {
    let dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(Registry::new(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(dir.path()).unwrap(),
        tokio::sync::broadcast::channel(16).0,
    ));
    registry.start_automation();
    let id = registry
        .create_workspace("Rules".into(), dir.path().into(), Default::default())
        .await
        .unwrap()
        .id;
    let spawn = |role, command: &str| {
        registry.spawn_pane(
            id,
            role,
            Some(vec!["/bin/sh".into(), "-c".into(), command.into()]),
            None,
            120,
            24,
            Default::default(),
        )
    };
    let agent = spawn(
        PaneRole::Agent,
        "IFS= read -r line; printf '%s' \"$line\" > received",
    )
    .await
    .unwrap();
    let runner = spawn(
        PaneRole::Runner,
        "read x; echo SECRET_TRACE; echo SECOND_LINE; exit 7",
    )
    .await
    .unwrap();
    (
        dir,
        registry,
        id,
        AutomationRule {
            saved: None,
            id: Uuid::new_v4(),
            source: runner.id,
            trigger: "runner_failed".into(),
            action: "forward_failure".into(),
            target: Some(agent.id),
            enabled: true,
        },
    )
}

async fn wait_for_report(registry: &Registry, id: WorkspaceId) -> AutomationState {
    timeout(Duration::from_secs(5), async {
        loop {
            let state = registry.automation_status(id).await.unwrap();
            if !state.reports.is_empty() {
                break state;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn one_live_failure_pastes_once_and_waits_for_enter() {
    let (dir, registry, id, rule) = fixture().await;
    registry.start_automation();
    let _clients = [registry.subscribe_events(), registry.subscribe_events()];
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    let duplicate = AutomationRule {
        id: Uuid::new_v4(),
        ..rule.clone()
    };
    assert!(registry.set_automation_rule(id, duplicate).await.is_err());
    let agent = registry.get_pane(rule.target.unwrap()).await.unwrap();
    registry
        .get_pane(rule.source)
        .await
        .unwrap()
        .send_input(vec![13])
        .await
        .unwrap();
    let state = wait_for_report(&registry, id).await;
    assert_eq!(state.reports.len(), 1);
    assert!(!format!("{state:?}").contains("SECRET_TRACE"));
    let file = dir.path().join("received");
    timeout(Duration::from_secs(5), async {
        while agent
            .search("Exit code".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(agent.guarded_prompt("nudge".into()).await.is_err());
    assert!(!file.exists());
    agent.send_input(vec![13]).await.unwrap();
    timeout(Duration::from_secs(5), async {
        while !matches!(
            agent.summary().await.unwrap().status,
            PaneStatus::Exited { .. }
        ) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let text = std::fs::read_to_string(file).unwrap();
    assert_eq!(text.matches("Exit code: 7").count(), 1);
    assert!(text.contains("SECRET_TRACE"));
    assert!(text.contains("SECOND_LINE"));
    registry.close_all().await;
}

#[tokio::test]
async fn stale_targets_are_skipped_and_can_still_be_disabled() {
    let (_dir, registry, id, mut rule) = fixture().await;
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry.close_pane(rule.target.unwrap()).await.unwrap();
    registry
        .get_pane(rule.source)
        .await
        .unwrap()
        .send_input(vec![13])
        .await
        .unwrap();
    assert!(
        wait_for_report(&registry, id).await.reports[0]
            .message
            .contains("unavailable")
    );
    rule.enabled = false;
    registry.set_automation_rule(id, rule).await.unwrap();
    assert!(!registry.automation_status(id).await.unwrap().rules[0].enabled);
    registry.close_all().await;
}

#[tokio::test]
async fn reject_unsupported_routes_and_ignore_disabled_or_previous_observations() {
    let (_dir, registry, id, mut rule) = fixture().await;
    let other_dir = tempfile::tempdir().unwrap();
    let other = registry
        .create_workspace("Other".into(), other_dir.path().into(), Default::default())
        .await
        .unwrap()
        .id;
    assert!(
        registry
            .set_automation_rule(other, rule.clone())
            .await
            .is_err()
    );
    for invalid in [
        AutomationRule {
            source: rule.target.unwrap(),
            ..rule.clone()
        },
        AutomationRule {
            target: Some(rule.source),
            ..rule.clone()
        },
        AutomationRule {
            action: "approve".into(),
            ..rule.clone()
        },
        AutomationRule {
            trigger: "done".into(),
            ..rule.clone()
        },
        AutomationRule {
            trigger: "unknown".into(),
            ..rule.clone()
        },
    ] {
        assert!(registry.set_automation_rule(id, invalid).await.is_err());
    }
    rule.trigger = "done".into();
    rule.action = "record".into();
    rule.target = None;
    let before = Instant::now();
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry.run_rules(before, rule.source, "done", None).await;
    assert!(
        registry
            .automation_status(id)
            .await
            .unwrap()
            .reports
            .is_empty()
    );
    rule.enabled = false;
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry
        .run_rules(Instant::now(), rule.source, "done", None)
        .await;
    assert!(
        registry
            .automation_status(id)
            .await
            .unwrap()
            .reports
            .is_empty()
    );
    rule.enabled = true;
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry
        .event_tx
        .observe(Observation::Program(rule.source, ProgramState::Done));
    assert_eq!(
        wait_for_report(&registry, id).await.reports[0].rule,
        rule.id
    );
    registry.close_all().await;
}

#[tokio::test]
async fn waiting_for_approval_blocks_automatic_paste() {
    let (_dir, registry, id, rule) = fixture().await;
    let agent = registry.get_pane(rule.target.unwrap()).await.unwrap();
    agent
        .set_agent_state_tracked(AgentState::WaitingForApproval)
        .await
        .unwrap();
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry
        .get_pane(rule.source)
        .await
        .unwrap()
        .send_input(vec![13])
        .await
        .unwrap();
    let state = wait_for_report(&registry, id).await;
    assert!(state.reports[0].message.contains("needs a reply"));
    assert!(agent.guarded_prompt("nudge".into()).await.is_err());
    assert_eq!(
        agent.summary().await.unwrap().agent_state,
        Some(AgentState::WaitingForApproval)
    );
    assert!(
        agent
            .search("SECRET_TRACE".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
    );
    registry.close_all().await;
}

#[tokio::test]
async fn a_cancelled_writer_still_holds_the_target() {
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::agent_bus::Request;
    use daedalus_proto::agent_plan::{Command, TaskAccess, TaskSpec};

    let (_dir, registry, id, rule) = fixture().await;
    let pane = rule.target.unwrap();
    registry
        .agent_bus(
            id,
            Request::Join {
                name: "lead".into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            },
        )
        .await
        .unwrap();
    let plan_id = Uuid::new_v4();
    for command in [
        Command::Create {
            plan_id,
            goal: "Build".into(),
            lead: "lead".into(),
            team: vec![],
        },
        Command::Propose {
            plan_id,
            base_revision: 0,
            lead: "lead".into(),
            tasks: vec![TaskSpec {
                id: "patch".into(),
                assignee: "lead".into(),
                goal: "Build".into(),
                done_when: "Reviewed".into(),
                dependencies: vec![],
                access: TaskAccess::Write,
                expected_outputs: vec![],
            }],
        },
        Command::Approve {
            plan_id,
            revision: 1,
        },
        Command::Claim {
            plan_id,
            assignee: "lead".into(),
        },
        Command::Cancel {
            plan_id,
            revision: 1,
            reason: "Stop".into(),
        },
    ] {
        registry
            .agent_plan(id, Some((command, ActionOrigin::HumanAuthenticated)))
            .await
            .unwrap();
    }
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    registry
        .get_pane(rule.source)
        .await
        .unwrap()
        .send_input(vec![13])
        .await
        .unwrap();
    let state = wait_for_report(&registry, id).await;
    assert!(state.reports[0].message.contains("write task"));
    let (plan, _) = registry.agent_plan(id, None).await.unwrap();
    assert_eq!(plan.board.write_holds.len(), 1);
    registry.close_all().await;
}

#[tokio::test]
async fn helper_reports_reach_the_inbox_without_queuing_input() {
    use crate::agent_bus::TeamOp;
    use daedalus_proto::agent_bus::{EventKind, Reply, Request};
    let (_dir, registry, id, rule) = fixture().await;
    let parent = rule.target.unwrap();
    registry
        .agent_bus(
            id,
            Request::Join {
                name: "lead".into(),
                pane: parent,
                model: None,
                client: None,
                deliver_brief: false,
            },
        )
        .await
        .unwrap();
    registry
        .agent_team_op(
            id,
            TeamOp::HelperReport {
                parent,
                to: "lead".into(),
                text: "Helper exited.".into(),
            },
        )
        .await
        .unwrap();
    let Reply::Board(board) = registry.agent_bus(id, Request::Board).await.unwrap() else {
        panic!()
    };
    assert!(board.recent.iter().any(|e| matches!(&e.kind, EventKind::Message { to, text, .. } if to == "lead" && text == "Helper exited.")));
    assert!(
        registry
            .with_nudges(|n| n.waiting(Instant::now()))
            .is_empty()
    );
    registry.close_all().await;
}

#[tokio::test]
async fn blocked_program_prevents_unattended_submission_even_with_an_idle_detector() {
    use daedalus_proto::agent_bus::Request;
    let (_dir, registry, id, _rule) = fixture().await;
    let pane = registry
        .spawn_pane(
            id,
            PaneRole::Agent,
            Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                r"printf '\033]7501;state=blocked\007'; read x".into(),
            ]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let agent = registry.get_pane(pane).await.unwrap();
    registry
        .agent_bus(
            id,
            Request::Join {
                name: "lead".into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            },
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while agent
            .summary()
            .await
            .unwrap()
            .program_status
            .is_none_or(|p| p.state != ProgramState::Blocked)
        {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        agent.activity().await.unwrap().agent_state,
        Some(AgentState::Idle)
    );
    let (_, view) = registry
        .agent_nudge_target(id, "lead")
        .await
        .unwrap()
        .unwrap();
    assert!(!view.idle);
    assert!(agent.guarded_prompt("nudge".into()).await.is_err());
    agent
        .set_agent_state_tracked(AgentState::Idle)
        .await
        .unwrap();
    assert!(agent.guarded_prompt("nudge".into()).await.is_err());
    registry.close_all().await;
}

#[tokio::test]
async fn overflow_warns_enabled_rules_and_survives_the_next_success() {
    let (_dir, registry, id, mut rule) = fixture().await;
    rule.trigger = "done".into();
    rule.action = "record".into();
    rule.target = None;
    registry
        .set_automation_rule(id, rule.clone())
        .await
        .unwrap();
    let disabled = AutomationRule {
        id: Uuid::new_v4(),
        enabled: false,
        ..rule.clone()
    };
    registry.set_automation_rule(id, disabled).await.unwrap();
    // Flood this current-thread runtime before the listener can make progress.
    for _ in 0..512 {
        registry
            .event_tx
            .observe(Observation::Program(rule.source, ProgramState::Idle));
    }
    let state = wait_for_report(&registry, id).await;
    assert_eq!(state.reports.len(), 1);
    assert_eq!(state.reports[0].rule, rule.id);
    assert!(state.reports[0].message.contains("missed"));
    registry
        .run_rules(Instant::now(), rule.source, "done", None)
        .await;
    let message = &registry.automation_status(id).await.unwrap().reports[0].message;
    assert!(message.contains("Recorded done") && message.contains("missed"));
    registry.close_all().await;
}

#[tokio::test]
async fn saved_rules_follow_only_explicit_recovery_and_deduplicate_replay() {
    use crate::persistence::StateStore;
    use crate::registry::panes::{PaneInstallKind, PaneLaunch};
    use daedalus_proto::actions_v2::SavedScope;
    let dir = tempfile::tempdir().unwrap();
    let registry = || {
        Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
            Some(StateStore::new(dir.path().join("private/state.json"))),
        )
    };
    let first = registry();
    let id = first
        .create_workspace("Rules".into(), dir.path().into(), Default::default())
        .await
        .unwrap()
        .id;
    let runner = first
        .spawn_pane(id, PaneRole::Runner, None, None, 80, 24, Default::default())
        .await
        .unwrap()
        .id;
    let agent = || {
        let mut launch = PaneLaunch::new(
            id,
            PaneRole::Agent,
            Some(vec!["/bin/cat".into()]),
            120,
            24,
            PaneInstallKind::Extra,
        );
        launch.preset = Some("codex");
        launch
    };
    let original = first.install_pane(agent()).await.unwrap().id;
    let mut rule = AutomationRule {
        id: Uuid::new_v4(),
        source: runner,
        target: Some(original),
        action: "submit_failure".into(),
        trigger: "runner_failed".into(),
        enabled: true,
        saved: Some(SavedScope {
            provider: Some("claude".into()),
            condition: "idle_empty".into(),
        }),
    };
    assert!(first.set_automation_rule(id, rule.clone()).await.is_err());
    rule.saved.as_mut().unwrap().provider = Some("codex".into());
    first.set_automation_rule(id, rule.clone()).await.unwrap();
    first.close_all().await;
    let second = registry();
    second.restore_persisted_workspaces().await.unwrap();
    assert_eq!(
        second.saved_automation_status(id).await.unwrap().rules,
        [rule.clone()]
    );
    let source = second
        .recovery_open(id, runner, false, 80, 24)
        .await
        .unwrap()
        .id;
    let trace = FailureTrace {
        pane_id: source,
        command: None,
        exit_code: 17,
        cwd: None,
        output: "TEST_MARKER".into(),
        captured_at_ms: 42,
        git_branch: None,
        git_diff_stat: None,
        runner_assignment: None,
    };
    let other = second.install_pane(agent()).await.unwrap().id;
    second
        .run_rules(Instant::now(), source, "runner_failed", Some(&trace))
        .await;
    let stale = second.saved_automation_status(id).await.unwrap();
    assert!(stale.reports[0].message.contains("unavailable"));
    assert!(
        second
            .get_pane(other)
            .await
            .unwrap()
            .search("TEST_MARKER".into(), true)
            .await
            .unwrap()
            .1
            .is_empty()
    );

    // Simulate an explicit resume using a fake client, independent of installed CLIs.
    let mut launch = agent();
    launch.recovery = second.workspaces.read().await[&id]
        .recovery
        .panes
        .iter()
        .find(|p| p.id == original)
        .cloned();
    let target = second
        .commit_recovery_launch(launch, original)
        .await
        .unwrap()
        .id;
    let at = Instant::now();
    second
        .run_rules(at, source, "runner_failed", Some(&trace))
        .await;
    let sent = second.saved_automation_status(id).await.unwrap();
    assert_eq!(sent.reports.len(), 1);
    assert!(
        sent.reports[0].message.contains("Submitted failure"),
        "{sent:?}"
    );
    second
        .run_rules(at, source, "runner_failed", Some(&trace))
        .await;
    second
        .run_rules(Instant::now(), source, "runner_failed", Some(&trace))
        .await;
    second.run_rules(Instant::now(), target, "done", None).await;
    assert_eq!(second.saved_automation_status(id).await.unwrap(), sent);
    rule.source = source;
    rule.target = Some(target);
    rule.enabled = false;
    second.set_automation_rule(id, rule.clone()).await.unwrap();
    second
        .run_rules(Instant::now(), source, "runner_failed", Some(&trace))
        .await;
    assert_eq!(
        second.saved_automation_status(id).await.unwrap().reports,
        sent.reports
    );
    second.close_all().await;
    let third = registry();
    third.restore_persisted_workspaces().await.unwrap();
    let disabled = third.saved_automation_status(id).await.unwrap();
    assert_eq!(disabled.rules, [rule]);
    assert!(disabled.reports.is_empty());
}

#[tokio::test]
async fn shutdown_waits_for_exit_save_and_captures_queued_exits() {
    use crate::persistence::StateStore;

    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path().join("private/state.json"));
    let registry = Arc::new(Registry::new_with_state_store(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(dir.path()).unwrap(),
        tokio::sync::broadcast::channel(16).0,
        Some(store.clone()),
    ));
    registry.start_automation();
    let id = registry
        .create_workspace("Exits".into(), dir.path().into(), Default::default())
        .await
        .unwrap()
        .id;
    let runner = || async {
        let pane = registry
            .spawn_pane(
                id,
                PaneRole::Runner,
                Some(vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "read line; exit 0".into(),
                ]),
                None,
                80,
                24,
                Default::default(),
            )
            .await
            .unwrap();
        registry.get_pane(pane.id).await.unwrap()
    };
    let first = runner().await;
    let second = runner().await;

    // Block the observer between marking the first exit in memory and saving it.
    let writer = registry.persist_lock.lock().await;
    timeout(Duration::from_secs(5), async {
        first.send_input(vec![13]).await.unwrap();
        while registry
            .terminal_records(id)
            .await
            .unwrap()
            .finished
            .is_empty()
        {
            tokio::task::yield_now().await;
        }
        second.send_input(vec![13]).await.unwrap();
        while second.exit_status().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let finished = registry.terminal_records(id).await.unwrap().finished;
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].pane_id, first.id());

    // Poll shutdown up to the join, without relying on a delay to win the race.
    let shutdown = registry.close_all();
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        _ = &mut shutdown => panic!("shutdown passed a blocked exit save"),
        _ = std::future::ready(()) => {}
    }
    assert!(
        registry
            .automation_observer
            .get()
            .unwrap()
            .try_lock()
            .is_err()
    );
    drop(writer);
    timeout(Duration::from_secs(5), shutdown).await.unwrap();

    let state = store.load_snapshot().unwrap().unwrap();
    assert_eq!(state.workspaces.len(), 1);
    let workspace = &state.workspaces[0];
    assert_eq!(workspace.id, id);
    let finished = &workspace.recovery.records.finished;
    assert_eq!(finished.len(), 2);
    for pane in [first.id(), second.id()] {
        assert!(finished.iter().any(|entry| entry.pane_id == pane));
    }
}
