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
    assert!(agent.paste_unattended(b"nudge".to_vec()).await.is_err());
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
    assert!(agent.paste_unattended(b"nudge".to_vec()).await.is_err());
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
    assert!(agent.paste_unattended(b"nudge".to_vec()).await.is_err());
    agent
        .set_agent_state_tracked(AgentState::Idle)
        .await
        .unwrap();
    assert!(agent.paste_unattended(b"nudge".to_vec()).await.is_err());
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
