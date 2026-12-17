use super::super::run_git;
use super::TypedFixture;
#[cfg(unix)]
use super::{shell, spawned};
#[cfg(unix)]
use daedalus_proto::PaneRole;
use daedalus_proto::actions::{ActionOrigin, DefaultAgent, PaneProvisionOptions, ProvisionState};
use daedalus_proto::actions_v2::{ActionCall, ActionRequest as Action, ActionValue, BranchIntent};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload as Reply};
#[cfg(unix)]
use std::time::Duration;
use uuid::Uuid;

#[tokio::test]
async fn typed_ipc_retries_respect_authenticated_origin_and_request_identity() {
    let mut daemon = TypedFixture::bind(
        Some("shared-fixture"),
        Some("human-fixture"),
        Some("automation-fixture"),
    )
    .await;
    let session_id = Some(daemon.session);
    let inspect = ActionCall {
        request_id: None,
        session_id,
        request: Action::InspectSession {},
    };
    let authenticate = |token: &str| ClientMessage::Authenticate {
        token: token.into(),
    };
    assert!(matches!(
        daemon.call(inspect.clone()).await,
        Err(ProtoError::Unauthorized(message)) if message.contains("authentication required")
    ));
    assert!(matches!(
        daemon.wire(authenticate("invalid-fixture")).await,
        Err(ProtoError::Unauthorized(message)) if message.contains("invalid authentication token")
    ));
    assert_eq!(
        daemon.wire(authenticate("human-fixture")).await.unwrap(),
        Reply::Ok
    );
    assert!(matches!(daemon.call(inspect.clone()).await.unwrap().result,
        ActionValue::Session(info) if Some(info.session_id) == session_id && info.origin == ActionOrigin::HumanAuthenticated
    ));
    for invalid_session in [None, Some(Uuid::nil())] {
        assert!(matches!(daemon.call(ActionCall {
            session_id: invalid_session,
            ..inspect.clone()
        }).await, Err(ProtoError::InvalidRequest(message)) if message.contains("session_id") && message.contains("non-nil")));
    }
    let start = daemon.events(None).await.cursor;
    let mut create = ActionCall {
        request_id: None,
        session_id,
        request: Action::CreateManualWorkspace {
            name: "Human-authored workspace".into(),
            root_dir: daemon.project.clone(),
        },
    };
    for invalid_id in [None, Some(Uuid::nil())] {
        assert!(matches!(
            daemon.call(ActionCall { request_id: invalid_id, ..create.clone() }).await,
            Err(ProtoError::InvalidRequest(message)) if message.contains("non-nil request_id")
        ));
    }
    assert_eq!(
        daemon.rpc(Action::WorkspaceList {}).await,
        Reply::Workspaces(Vec::new())
    );
    create.request_id = Some(Uuid::new_v4());
    let accepted = daemon.call(create.clone()).await.unwrap();
    let ActionValue::Rpc(value) = &accepted.result else {
        panic!("expected workspace creation");
    };
    let Reply::WorkspaceCreated(created) = value.as_ref() else {
        panic!("expected workspace creation");
    };
    assert_eq!(daemon.call(create.clone()).await.unwrap(), accepted);

    let mut changed = create.clone();
    let Action::CreateManualWorkspace { name, .. } = &mut changed.request else {
        unreachable!()
    };
    *name = "Changed name".into();
    assert!(matches!(
        daemon.call(changed).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("already in use")
    ));
    assert_eq!(
        daemon
            .wire(authenticate("automation-fixture"))
            .await
            .unwrap(),
        Reply::Ok
    );
    assert!(matches!(daemon.call(inspect.clone()).await.unwrap().result,
        ActionValue::Session(info) if info.origin == ActionOrigin::AutomationAuthenticated
    ));
    assert!(matches!(
        daemon.call(create).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("already in use")
    ));
    assert_eq!(
        daemon.wire(authenticate("shared-fixture")).await.unwrap(),
        Reply::Ok
    );
    assert!(matches!(daemon.call(inspect).await.unwrap().result,
        ActionValue::Session(info) if info.origin == ActionOrigin::DaemonRpc
    ));

    let Reply::Workspaces(current) = daemon.rpc(Action::WorkspaceList {}).await else {
        panic!("expected listed workspaces");
    };
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, created.id);
    assert_eq!(current[0].name, "Human-authored workspace");
    let page = daemon.events(Some(start)).await;
    let [event] = page.events.as_slice() else {
        panic!("expected one recorded mutation: {page:?}");
    };
    assert!(!page.gap);
    assert_eq!(event.cursor, accepted.cursor);
    assert_eq!(event.workspace_id, Some(created.id));
    assert_eq!(event.action, "workspace.create_manual");
    assert_eq!(event.origin, ActionOrigin::HumanAuthenticated);
    daemon.finish().await;
}

#[tokio::test]
async fn typed_worktree_lifecycle_provisions_once_and_removes_the_checkout() {
    let mut daemon = TypedFixture::start().await;
    let repo_dir = daemon.project.clone();
    run_git(&repo_dir, &["init", "-b", "main"]);
    run_git(
        &repo_dir,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    let options = PaneProvisionOptions {
        agent: DefaultAgent::Shell,
        cols: 80,
        rows: 24,
        launch_project_commands: false,
    };
    let discover = Action::DiscoverWorktrees {
        repo_dir: repo_dir.clone(),
    };
    let Reply::Worktrees(original) = daemon.rpc(discover.clone()).await else {
        panic!("expected primary worktree");
    };
    assert_eq!(original.len(), 1);
    assert!(original[0].is_primary);
    assert_eq!(original[0].branch.as_deref(), Some("main"));
    let create = |intent| Action::CreateWorktree {
        repo_dir: repo_dir.clone(),
        branch: "test/typed-worktree".into(),
        intent,
        options: options.clone(),
    };
    assert!(matches!(
        daemon.action(create(BranchIntent::Existing)).await,
        Err(ProtoError::InvalidRequest(_))
    ));
    assert_eq!(
        daemon.rpc(discover.clone()).await,
        Reply::Worktrees(original.clone())
    );
    let start = daemon.events(None).await.cursor;
    let ActionValue::Provisioned(created) =
        daemon.action(create(BranchIntent::Create)).await.unwrap()
    else {
        panic!("expected provisioned worktree");
    };
    let workspace_id = created.workspace_id;
    assert_eq!(created.outcomes.len(), 3);
    let pane_ids: Vec<_> = created
        .outcomes
        .iter()
        .map(|outcome| {
            assert_eq!(outcome.state, ProvisionState::Started);
            outcome.pane_id.unwrap()
        })
        .collect();

    let Reply::Worktrees(available) = daemon.rpc(discover.clone()).await else {
        panic!("expected linked worktree");
    };
    let branch = available
        .iter()
        .find(|entry| entry.branch.as_deref() == Some("test/typed-worktree"))
        .unwrap();
    assert!(!branch.is_primary);
    let checkout = branch.path.clone();
    assert!(checkout.is_dir());
    let state = daemon.state(workspace_id).await;
    assert_eq!(state.root_dir, checkout);
    let ActionValue::Provisioned(retried) = daemon
        .action(Action::ProvisionWorkspace {
            workspace_id,
            options,
        })
        .await
        .unwrap()
    else {
        panic!("expected idempotent provisioning");
    };
    assert_eq!(retried.workspace_id, workspace_id);
    assert_eq!(
        retried
            .outcomes
            .iter()
            .map(|outcome| {
                assert_eq!(outcome.state, ProvisionState::Existing);
                outcome.pane_id.unwrap()
            })
            .collect::<Vec<_>>(),
        pane_ids
    );
    let Reply::RecentProjects(projects) = daemon.rpc(Action::RecentProjects {}).await else {
        panic!("expected recent projects");
    };
    assert!(projects.iter().all(|project| project.root_dir != checkout));

    let close = |remove_worktree, force_remove_worktree| Action::CloseWorkspace {
        workspace_id,
        compose_down: false,
        remove_worktree,
        force_remove_worktree,
        remove_clean_team_worktrees: false,
        reviewed_team_worktrees: None,
    };
    assert!(matches!(daemon.action(close(false, true)).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("Force removal requires")));
    assert!(checkout.is_dir());
    assert_eq!(daemon.rpc(close(true, false)).await, Reply::Ok);
    assert!(!checkout.exists());
    assert_eq!(daemon.rpc(discover).await, Reply::Worktrees(original));
    assert!(
        matches!(daemon.action(Action::WorkspaceState { workspace_id }).await,
        Err(ProtoError::WorkspaceNotFound(id)) if id == workspace_id)
    );
    assert!(matches!(
        daemon.action(close(true, false)).await,
        Err(ProtoError::WorkspaceNotFound(_))
    ));
    let page = daemon.events(Some(start)).await;
    assert_eq!(
        page.events
            .iter()
            .filter(|event| event.workspace_id == Some(workspace_id))
            // Runtime observations can land at any moment, so only requested actions count.
            .filter(|event| event.origin != ActionOrigin::DaemonBackground)
            .map(|event| event.action.as_str())
            .collect::<Vec<_>>(),
        ["worktree.create", "workspace.close"]
    );
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_actions_report_their_effects_in_the_same_workspace_and_journal() {
    use daedalus_proto::actions::{ActionRequest as V1, ActionResult, ClientActionSource};

    let mut daemon = TypedFixture::bind(Some("shared-fixture"), Some("human-fixture"), None).await;
    let authenticate = |token: &str| ClientMessage::Authenticate {
        token: token.into(),
    };
    assert_eq!(
        daemon.wire(authenticate("human-fixture")).await.unwrap(),
        Reply::Ok
    );
    let mark = daemon.events(None).await.cursor;
    let options = PaneProvisionOptions {
        agent: DefaultAgent::Shell,
        cols: 80,
        rows: 24,
        launch_project_commands: false,
    };
    let Reply::Action(ActionResult::WorkspaceCreated {
        workspace_id,
        outcomes,
    }) = daemon
        .wire(ClientMessage::ExecuteActionFrom {
            request: V1::CreateWorkspace {
                name: "Legacy action fixture".into(),
                root_dir: daemon.project.clone(),
                options: options.clone(),
            },
            source: ClientActionSource::Desktop,
        })
        .await
        .unwrap()
    else {
        panic!("expected a workspace from the legacy action");
    };
    assert_eq!(outcomes.len(), 3);
    let runner = outcomes
        .iter()
        .find(|outcome| outcome.role == PaneRole::Runner)
        .unwrap()
        .pane_id
        .unwrap();
    let execute = ClientMessage::ExecuteAction;
    assert_eq!(
        daemon
            .wire(execute(V1::WorkspaceState { workspace_id }))
            .await
            .unwrap(),
        Reply::Action(ActionResult::WorkspaceState {
            workspace_id,
            name: "Legacy action fixture".into(),
            root_dir: daemon.project.clone(),
            pane_ids: outcomes
                .iter()
                .map(|outcome| outcome.pane_id.unwrap())
                .collect(),
            provision_pending: false,
        })
    );
    let Reply::Action(ActionResult::WorkspaceProvisioned {
        outcomes: again, ..
    }) = daemon
        .wire(execute(V1::ProvisionWorkspace {
            workspace_id,
            options,
        }))
        .await
        .unwrap()
    else {
        panic!("expected existing panes");
    };
    for (previous, current) in outcomes.iter().zip(again) {
        assert_eq!(current.state, ProvisionState::Existing);
        assert_eq!(current.pane_id, previous.pane_id);
    }
    assert_eq!(
        daemon
            .wire(execute(V1::TerminalInput {
                pane_id: runner,
                text: String::new(),
                submit: false
            }))
            .await
            .unwrap(),
        Reply::Action(ActionResult::TerminalInputAccepted { pane_id: runner })
    );

    assert_eq!(
        daemon.wire(authenticate("shared-fixture")).await.unwrap(),
        Reply::Ok
    );
    assert_eq!(
        daemon
            .wire(ClientMessage::ExecuteActionFrom {
                request: V1::TerminalInput {
                    pane_id: runner,
                    text: "printf '%s\\n' 'legacy-'fixture".into(),
                    submit: true,
                },
                source: ClientActionSource::Cli,
            })
            .await
            .unwrap(),
        Reply::Action(ActionResult::TerminalInputAccepted { pane_id: runner })
    );
    daemon.wait_for_text(runner, "legacy-fixture").await;
    assert!(
        matches!(daemon.wire(execute(V1::TerminalSnapshot { pane_id: runner })).await.unwrap(),
            Reply::Action(ActionResult::TerminalSnapshot { pane_id, rows })
                if pane_id == runner && rows.iter().any(|row| row == "legacy-fixture")
        )
    );
    assert!(
        matches!(daemon.wire(execute(V1::SearchPane { pane_id: runner, query: "LEGACY-FIXTURE".into(), case_sensitive: false })).await.unwrap(),
            Reply::Action(ActionResult::SearchMatches { pane_id, matches, .. }) if pane_id == runner && matches.len() == 1
        )
    );
    assert_eq!(
        daemon
            .wire(execute(V1::ClosePane { pane_id: runner }))
            .await
            .unwrap(),
        Reply::Action(ActionResult::PaneClosed { pane_id: runner })
    );
    assert!(
        daemon
            .state(workspace_id)
            .await
            .panes
            .iter()
            .all(|pane| pane.id != runner)
    );

    let modern = daemon.events(Some(mark)).await;
    let expected = [
        (
            "workspace.create_and_provision",
            ActionOrigin::HumanAuthenticated,
        ),
        ("terminal.input", ActionOrigin::CliDeclared),
        ("terminal.close", ActionOrigin::DaemonRpc),
    ];
    assert_eq!(
        modern
            .events
            .iter()
            .map(|event| {
                assert_eq!(event.workspace_id, Some(workspace_id));
                (event.action.as_str(), event.origin)
            })
            .collect::<Vec<_>>(),
        expected
    );
    let Reply::ActionEvents(legacy) = daemon
        .wire(ClientMessage::ReadActionEvents {
            after: mark.sequence,
        })
        .await
        .unwrap()
    else {
        panic!("expected the legacy action journal");
    };
    assert_eq!(legacy.cursor, modern.cursor.sequence);
    assert!(!legacy.gap);
    assert_eq!(legacy.events[0].origin, ActionOrigin::DaemonRpc);
    assert_eq!(legacy.events[1].origin, ActionOrigin::CliDeclared);
    assert_eq!(legacy.events[2].origin, ActionOrigin::DaemonRpc);
    daemon.finish().await;
}

#[cfg(unix)]
async fn launch_side_agents(
    daemon: &mut TypedFixture,
    workspace_id: daedalus_proto::WorkspaceId,
) -> [daedalus_proto::PaneId; 2] {
    use daedalus_proto::actions_v2::SettingsScope;
    use daedalus_proto::{Assignment, ProjectSetupBaseline};

    let assignments = ["review", "test"].map(|id| Assignment {
        id: id.into(),
        name: "Assistant".into(),
        role: PaneRole::Agent,
        argv: shell("echo ready; cat"),
    });
    let ActionValue::Setup(saved) = daemon
        .action(Action::SaveAndLaunch {
            workspace_id,
            expected: ProjectSetupBaseline::default(),
            assignments: assignments.to_vec(),
            launch: assignments.iter().map(|a| a.id.clone()).collect(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!("expected saved agents")
    };
    let mut ids = Vec::new();
    for assignment in assignments {
        let pane = saved
            .outcomes
            .iter()
            .find(|o| o.assignment_id == assignment.id)
            .unwrap()
            .pane
            .as_ref()
            .unwrap();
        assert_eq!(pane.assignment_id, Some(assignment.id));
        daemon.wait_for_text(pane.id, "ready").await;
        ids.push(pane.id);
    }

    // Selecting both agents and restoring the lower Runner must leave
    // all three original terminals running with the same IDs and roles.
    for lower in [Some("test".into()), None] {
        let mut current = super::workbench(daemon.rpc(Action::GetSettings { workspace_id }).await);
        current.document.layout.split_view = true;
        current.document.layout.upper_preset = Some("review".into());
        current.document.layout.lower_preset = lower;
        let saved = super::workbench(
            daemon
                .rpc(Action::UpdateSettings {
                    workspace_id,
                    revision: current.revision,
                    document: current.document.clone(),
                    scope: Some(SettingsScope::Layout),
                })
                .await,
        );
        assert_eq!(saved.document.layout, current.document.layout);
        let panes = daemon.state(workspace_id).await.panes;
        assert_eq!(panes.len(), 3);
        assert!(panes.iter().all(|pane| pane.role == PaneRole::Agent
            && !matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. })));
        assert!(ids.iter().all(|id| panes.iter().any(|pane| pane.id == *id)));
    }
    ids.try_into().unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn typed_terminal_rejects_unreviewed_input_and_keeps_failure_forwarding_targeted() {
    use daedalus_proto::PaneStatus;

    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let lead = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let [agent, other] = launch_side_agents(&mut daemon, workspace_id).await;
    let runner = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    let dead_agent = spawned(
        daemon
            .rpc(Action::SpawnPane {
                workspace_id,
                role: PaneRole::Agent,
                shell: None,
                command: Some(shell("exit 0")),
                cols: 80,
                rows: 24,
                env: Default::default(),
            })
            .await,
    )
    .id;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if daemon.state(workspace_id).await.panes.iter().any(|pane| {
                pane.id == dead_agent && pane.status == PaneStatus::Exited { code: Some(0) }
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("agent should exit");
    let mark = daemon.events(None).await.cursor;

    let claim_without_session = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: Action::TakeResizeOwnership { pane_id: agent },
    };
    assert!(matches!(daemon.call(claim_without_session).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("session ID is required")));
    for invalid in [
        Action::TerminalBytes {
            pane_id: agent,
            data: vec![b'x'; 256 * 1024 + 1],
        },
        Action::TerminalPaste {
            pane_id: agent,
            text: "x".repeat(256 * 1024 + 1),
        },
    ] {
        assert!(matches!(daemon.action(invalid).await,
            Err(ProtoError::InvalidRequest(message)) if message.contains("exceeds 256 KiB")));
    }
    assert!(matches!(daemon.action(Action::Install {
        workspace_id,
        argv: vec!["/bin/sh".into(), "argument\0with-nul".into()],
        cols: 80,
        rows: 24,
    }).await, Err(ProtoError::InvalidRequest(message)) if message.contains("valid installer command")));
    assert_eq!(
        daemon
            .rpc(Action::TerminalBytes {
                pane_id: agent,
                data: Vec::new()
            })
            .await,
        Reply::Ok
    );
    assert_eq!(
        daemon
            .rpc(Action::TerminalPaste {
                pane_id: agent,
                text: String::new()
            })
            .await,
        Reply::Ok
    );

    let forward = |runner_pane_id, agent_pane_id| Action::ForwardFailure {
        runner_pane_id,
        agent_pane_id,
    };
    assert!(matches!(daemon.action(forward(agent, runner)).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("Runner and an Agent")));
    assert!(matches!(daemon.action(forward(runner, dead_agent)).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("Agent has exited")));
    assert!(matches!(daemon.action(forward(runner, agent)).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("No failure trace captured")));
    assert_eq!(
        daemon.rpc(Action::FailureTrace { pane_id: runner }).await,
        Reply::FailureTrace(None)
    );
    let rejected = daemon.events(Some(mark)).await;
    assert!(rejected.events.is_empty());
    assert_eq!(rejected.cursor, mark);

    let failing = spawned(
        daemon
            .rpc(Action::SpawnPane {
                workspace_id,
                role: PaneRole::Runner,
                shell: None,
                command: Some(shell("echo IPC_FIXTURE_RUNNER_FAILED; exit 17")),
                cols: 80,
                rows: 24,
                env: Default::default(),
            })
            .await,
    )
    .id;
    let trace = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Reply::FailureTrace(Some(trace)) =
                daemon.rpc(Action::FailureTrace { pane_id: failing }).await
            {
                break trace;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("runner should produce a captured failure");
    assert_eq!(trace.exit_code, 17);
    assert!(trace.runner_assignment.is_none());
    assert!(trace.output.contains("IPC_FIXTURE_RUNNER_FAILED"));
    let before_forward = daemon.events(None).await.cursor;
    assert_eq!(
        daemon.action(forward(failing, agent)).await.unwrap(),
        ActionValue::Forwarded { exit_code: 17 }
    );
    daemon
        .wait_for_text(agent, "IPC_FIXTURE_RUNNER_FAILED")
        .await;
    for pane_id in [lead, other] {
        assert!(matches!(daemon.rpc(Action::SearchPane {
            pane_id,
            query: "IPC_FIXTURE_RUNNER_FAILED".into(),
            case_sensitive: true,
        }).await, Reply::SearchMatches { matches, .. } if matches.is_empty()));
    }
    let page = daemon.events(Some(before_forward)).await;
    let [event] = page.events.as_slice() else {
        panic!("expected one forwarding event: {page:?}");
    };
    assert_eq!(event.workspace_id, Some(workspace_id));
    assert_eq!(event.action, "terminal.forward_failure");
    daemon.finish().await;
}
