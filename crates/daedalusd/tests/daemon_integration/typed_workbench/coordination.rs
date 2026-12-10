use super::*;
use daedalus_proto::agent_bus::{Board, Event, EventPage as AgentEventPage, Task};

async fn participants(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> PaneSummary {
    let lead = daemon.spawn(workspace_id, PaneRole::Agent).await;
    let worker = daemon.spawn(workspace_id, PaneRole::Agent).await;
    for (name, pane) in [("lead", lead.id), ("worker", worker.id)] {
        daemon
            .agent(Action::AgentJoin {
                workspace_id,
                name: name.into(),
                pane,
                model: None,
                client: None,
                deliver_brief: None,
            })
            .await;
    }
    daemon
        .agent(Action::AgentSelectOrchestrator {
            workspace_id,
            name: "lead".into(),
        })
        .await;
    worker
}

fn dispatch(workspace_id: WorkspaceId, goal: &str) -> Action {
    Action::AgentDispatch {
        workspace_id,
        from: "lead".into(),
        to: "worker".into(),
        goal: goal.into(),
        done_when: "Report saved".into(),
        artifacts: vec!["report.txt".into()],
    }
}

async fn propose(daemon: &mut TypedFixture, workspace_id: WorkspaceId, goal: &str) -> Task {
    let AgentReply::Proposed { task } = daemon.agent(dispatch(workspace_id, goal)).await else {
        panic!("expected task proposal");
    };
    task
}

async fn board(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> Board {
    let AgentReply::Board(board) = daemon.agent(Action::AgentBoard { workspace_id }).await else {
        panic!("expected agent board");
    };
    board
}

/// The board without what the panes' own output changes while a test runs: the time of each
/// pane's last output, its detected state and its last line. Everything a refused action could
/// change is kept.
fn settled(mut board: Board) -> Board {
    for participant in &mut board.participants {
        participant.last_output_at = None;
        participant.agent_state = None;
        participant.last_line = None;
    }
    board
}

/// Types into `pane` until the board shows output newer than `before`.
async fn output_after(
    daemon: &mut TypedFixture,
    workspace_id: WorkspaceId,
    pane: daedalus_proto::PaneId,
    before: &Board,
) {
    let last_output = |board: &Board| {
        board
            .participants
            .iter()
            .find(|participant| participant.pane == pane)
            .and_then(|participant| participant.last_output_at)
    };
    let was = last_output(before);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = daemon
                .rpc(Action::TerminalBytes {
                    pane_id: pane,
                    data: b"echo settled\r".to_vec(),
                })
                .await;
            assert_eq!(reply, Reply::Ok);
            tokio::time::sleep(Duration::from_millis(50)).await;
            if last_output(&board(daemon, workspace_id).await) > was {
                break;
            }
        }
    })
    .await
    .expect("the pane printed nothing");
}

async fn timeline(
    daemon: &mut TypedFixture,
    workspace_id: WorkspaceId,
    after: u64,
) -> AgentEventPage {
    let AgentReply::Timeline { page } = daemon
        .agent(Action::AgentTimeline {
            workspace_id,
            after,
        })
        .await
    else {
        panic!("expected agent timeline");
    };
    page
}

#[tokio::test]
async fn approved_tasks_claim_in_enqueue_order_and_survive_offline_reconnect() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let worker = participants(&mut daemon, workspace_id).await;
    let proposed_first = propose(&mut daemon, workspace_id, "Review the summary").await;
    let proposed_second = propose(&mut daemon, workspace_id, "Review the evidence").await;

    for task in [&proposed_second, &proposed_first] {
        assert_eq!(
            daemon
                .agent(Action::AgentApprove {
                    workspace_id,
                    task: task.id,
                })
                .await,
            AgentReply::Dispatched { task: task.clone() }
        );
    }

    let claim = || Action::AgentClaim {
        workspace_id,
        name: "worker".into(),
    };
    let AgentReply::Claimed {
        task: Some(claimed_second),
    } = daemon.agent(claim()).await
    else {
        panic!("expected a claim");
    };
    // The claim stamps its time and changes nothing else; claiming again resumes it unchanged.
    assert!(claimed_second.claimed_at_ms.is_some());
    assert_eq!(
        Task {
            claimed: false,
            claimed_at_ms: None,
            ..claimed_second.clone()
        },
        proposed_second
    );
    let claimed_reply = AgentReply::Claimed {
        task: Some(claimed_second.clone()),
    };
    assert_eq!(daemon.agent(claim()).await, claimed_reply);

    assert_eq!(
        daemon.rpc(Action::ClosePane { pane_id: worker.id }).await,
        Reply::Ok
    );
    let offline = board(&mut daemon, workspace_id).await;
    assert_eq!(
        offline.tasks,
        [claimed_second.clone(), proposed_first.clone()]
    );
    let offline_worker = offline
        .participants
        .iter()
        .find(|p| p.name == "worker")
        .unwrap();
    assert_eq!(offline_worker.pane, worker.id);
    assert!(!offline_worker.online);
    assert!(matches!(
        daemon.action(claim()).await,
        Err(ProtoError::InvalidRequest(_))
    ));

    let replacement = daemon.spawn(workspace_id, PaneRole::Agent).await;
    daemon
        .agent(Action::AgentJoin {
            workspace_id,
            name: "worker".into(),
            pane: replacement.id,
            model: None,
            client: None,
            deliver_brief: None,
        })
        .await;
    let recovered = board(&mut daemon, workspace_id).await;
    assert_eq!(recovered.tasks, offline.tasks);
    let rebound = recovered
        .participants
        .iter()
        .find(|p| p.name == "worker")
        .unwrap();
    assert_eq!(rebound.pane, replacement.id);
    assert!(rebound.online);

    let report = |task, outcome, result: &str| Action::AgentFinish {
        workspace_id,
        name: "worker".into(),
        task,
        outcome,
        result: result.into(),
    };
    daemon
        .agent(report(
            claimed_second.id,
            Outcome::Blocked,
            "Need source data",
        ))
        .await;
    let AgentReply::Claimed {
        task: Some(claimed_first),
    } = daemon.agent(claim()).await
    else {
        panic!("expected a claim");
    };
    assert!(claimed_first.claimed_at_ms.is_some());
    assert_eq!(
        claimed_first,
        Task {
            claimed: true,
            claimed_at_ms: claimed_first.claimed_at_ms,
            ..proposed_first.clone()
        }
    );
    daemon
        .agent(report(
            proposed_first.id,
            Outcome::Completed,
            "Summary saved",
        ))
        .await;
    assert_eq!(
        daemon.agent(claim()).await,
        AgentReply::Claimed { task: None }
    );

    let events = timeline(&mut daemon, workspace_id, 0).await.events;
    assert!(events.iter().any(|event| matches!(
        &event.kind, EventKind::TaskDispatched { task } if *task == proposed_second
    )));
    let outcomes: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::TaskFinished {
                task,
                outcome,
                result,
                ..
            } => Some((*task, *outcome, result.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (proposed_second.id, Outcome::Blocked, "Need source data"),
            (proposed_first.id, Outcome::Completed, "Summary saved"),
        ]
    );
    daemon.finish().await;
}

async fn peer_action(
    client: &mut IpcStream,
    id: u64,
    request: Action,
) -> Result<Reply, ProtoError> {
    let message = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(Uuid::new_v4()),
        request,
    }));
    tokio::time::timeout(
        Duration::from_secs(10),
        send_rpc_result(client, id, message),
    )
    .await
    .expect("timed out waiting for the daemon's reply to the competing action")
}

#[tokio::test]
async fn checked_dispatch_rejects_policy_changes_without_recording_a_task() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let worker = participants(&mut daemon, workspace_id).await;
    let mut peer = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();

    let checked = |expected_mode, goal| {
        serde_json::from_value::<Action>(serde_json::json!({
            "action": "agent.dispatch_checked",
            "workspace_id": workspace_id,
            "from": "lead",
            "to": "worker",
            "goal": goal,
            "done_when": "Report saved",
            "artifacts": ["report.txt"],
            "expected_mode": expected_mode,
        }))
        .expect("checked dispatch wire action")
    };
    for (peer_id, mode, goal) in [
        (
            1,
            ApprovalMode::AutoStart,
            "Review policy before dispatching",
        ),
        (
            2,
            ApprovalMode::RequireApproval,
            "Review policy before proposing",
        ),
    ] {
        let reviewed = board(&mut daemon, workspace_id).await.mode;
        assert_ne!(mode, reviewed);
        peer_action(
            &mut peer,
            peer_id,
            Action::AgentSetApprovalMode { workspace_id, mode },
        )
        .await
        .unwrap();
        let read = board(&mut daemon, workspace_id).await;
        let before = settled(read.clone());
        // A shell keeps printing for a while after it starts, and the board carries the time of
        // each pane's last output. Make that happen here on purpose, so the comparison below
        // cannot depend on timing.
        output_after(&mut daemon, workspace_id, worker.id, &read).await;
        let cursor = daemon.events(None).await.cursor;

        let result = daemon.action(checked(reviewed, goal)).await;
        assert!(matches!(result, Err(ProtoError::InvalidRequest(message))
            if message.contains("approval policy changed")));
        assert_eq!(settled(board(&mut daemon, workspace_id).await), before);
        assert!(daemon.events(Some(cursor)).await.events.is_empty());

        let result = daemon.agent(checked(mode, goal)).await;
        let task = match (mode, result) {
            (ApprovalMode::AutoStart, AgentReply::Dispatched { task })
            | (ApprovalMode::RequireApproval, AgentReply::Proposed { task }) => task,
            (_, other) => panic!("unexpected checked dispatch reply {other:?}"),
        };
        assert_eq!(task.goal, goal);
        assert_eq!(task.artifacts, ["report.txt"]);
        let journal = daemon.events(Some(cursor)).await;
        assert_eq!(journal.events.len(), 1);
        assert_eq!(journal.events[0].action, "agent.dispatch_checked");
        assert!(matches!(
            (
                mode,
                daemon
                    .agent(dispatch(workspace_id, "Original typed dispatch"))
                    .await
            ),
            (ApprovalMode::AutoStart, AgentReply::Dispatched { .. })
                | (ApprovalMode::RequireApproval, AgentReply::Proposed { .. })
        ));
        let legacy = daemon
            .wire(ClientMessage::AgentBus {
                workspace_id,
                request: daedalus_proto::agent_bus::Request::Dispatch {
                    from: "lead".into(),
                    to: "worker".into(),
                    goal: "Legacy dispatch".into(),
                    done_when: "Report saved".into(),
                    artifacts: Vec::new(),
                },
            })
            .await
            .unwrap();
        assert!(matches!(
            (mode, legacy),
            (
                ApprovalMode::AutoStart,
                Reply::AgentBus(AgentReply::Dispatched { .. })
            ) | (
                ApprovalMode::RequireApproval,
                Reply::AgentBus(AgentReply::Proposed { .. })
            )
        ));
    }
    drop(peer);
    daemon.finish().await;
}

#[tokio::test]
async fn competing_decisions_leave_one_daemon_transition() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    participants(&mut daemon, workspace_id).await;
    let mut peer = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();
    let proposed = propose(&mut daemon, workspace_id, "Choose once").await;
    let (approved, rejected) = tokio::join!(
        daemon.action(Action::AgentApprove {
            workspace_id,
            task: proposed.id
        }),
        peer_action(
            &mut peer,
            1,
            Action::AgentReject {
                workspace_id,
                task: proposed.id
            }
        ),
    );
    assert_ne!(approved.is_ok(), rejected.is_ok());
    assert!(matches!(
        approved.as_ref().err().or(rejected.as_ref().err()),
        Some(ProtoError::InvalidRequest(_))
    ));
    let after_decision = board(&mut daemon, workspace_id).await;
    assert!(after_decision.proposals.is_empty());
    assert_eq!(after_decision.tasks.len(), usize::from(approved.is_ok()));

    let next = propose(&mut daemon, workspace_id, "Cancel once").await;
    let cancel = || Action::AgentCancel {
        workspace_id,
        from: "lead".into(),
        task: next.id,
    };
    let (left, right) = tokio::join!(daemon.action(cancel()), peer_action(&mut peer, 2, cancel()));
    assert_ne!(left.is_ok(), right.is_ok());
    assert!(matches!(
        left.as_ref().err().or(right.as_ref().err()),
        Some(ProtoError::InvalidRequest(_))
    ));
    let events = timeline(&mut daemon, workspace_id, 0).await.events;
    let decisions: Vec<_> = events
        .iter()
        .filter(|Event { kind, .. }| match kind {
            EventKind::TaskDispatched { task } => task.id == proposed.id,
            EventKind::TaskRejected { task, .. } => *task == proposed.id,
            _ => false,
        })
        .collect();
    assert_eq!(decisions.len(), 1);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event.kind,
            EventKind::TaskCancelled { task, .. } if task == next.id))
            .count(),
        1
    );
    drop(peer);
    daemon.finish().await;
}

#[tokio::test]
async fn retained_board_history_reports_outcome_after_its_brief_expires() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    participants(&mut daemon, workspace_id).await;
    let proposed = propose(&mut daemon, workspace_id, "Write a summary").await;
    daemon
        .agent(Action::AgentApprove {
            workspace_id,
            task: proposed.id,
        })
        .await;
    daemon
        .agent(Action::AgentClaim {
            workspace_id,
            name: "worker".into(),
        })
        .await;
    let message = || Action::AgentSend {
        workspace_id,
        from: "lead".into(),
        to: "worker".into(),
        text: "Update".into(),
    };
    // Keep the result recent while generating enough events to expire its original brief.
    for _ in 0..512 {
        daemon.agent(message()).await;
    }
    let outcome = EventKind::TaskFinished {
        name: "worker".into(),
        task: proposed.id,
        outcome: Outcome::Completed,
        result: "Summary saved".into(),
    };
    daemon
        .agent(Action::AgentFinish {
            workspace_id,
            name: "worker".into(),
            task: proposed.id,
            outcome: Outcome::Completed,
            result: "Summary saved".into(),
        })
        .await;
    let snapshot = board(&mut daemon, workspace_id).await;
    assert_eq!(snapshot.recent.len(), 64);
    assert!(snapshot.tasks.is_empty());
    assert_eq!(snapshot.recent.last().unwrap().kind, outcome);
    let mut page = timeline(&mut daemon, workspace_id, 0).await;
    assert!(page.gap);
    let mut retained = Vec::new();
    for _ in 0..8 {
        assert_eq!(page.events.len(), 64);
        retained.append(&mut page.events);
        let after = page.cursor;
        page = timeline(&mut daemon, workspace_id, after).await;
        assert!(!page.gap);
        assert!(page.events.is_empty() || page.cursor > after);
    }
    assert!(page.events.is_empty());
    assert_eq!(retained.len(), 512);
    assert_eq!(retained.last().unwrap().kind, outcome);
    assert!(retained.iter().all(|event| !matches!(
        event.kind,
        EventKind::TaskDispatched { .. } | EventKind::TaskProposed { .. }
    )));
    daemon.finish().await;
}
