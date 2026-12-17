use super::*;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Reply as BusReply, Request};
use daedalus_proto::agent_plan::{Claim, Command, Reply, TaskAccess, TaskSpec, TaskStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use uuid::Uuid;

#[derive(Default)]
struct PaneProbe {
    exited: AtomicBool,
    stopped: AtomicBool,
    summaries: AtomicUsize,
    stop_checks: AtomicUsize,
    /// Unix ms of the pane's last output, 0 while it has written nothing.
    last_output_ms: AtomicU64,
    agent_state: std::sync::Mutex<Option<daedalus_proto::AgentState>>,
    last_line: std::sync::Mutex<Option<String>>,
}

struct AvailabilityFixture {
    registry: Registry,
    workspace: WorkspaceId,
    _dir: TempDir,
}

impl AvailabilityFixture {
    async fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace("Availability".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        Self {
            registry,
            workspace,
            _dir: dir,
        }
    }

    async fn pane(&self, exited: bool) -> (PaneId, Arc<PaneProbe>) {
        self.pane_launched_as(exited, None).await
    }

    async fn pane_launched_as(
        &self,
        exited: bool,
        launch_preset: Option<&str>,
    ) -> (PaneId, Arc<PaneProbe>) {
        let pane = PaneId::new();
        let probe = Arc::new(PaneProbe {
            exited: AtomicBool::new(exited),
            ..PaneProbe::default()
        });
        let read = probe.clone();
        let verify = probe.clone();
        let output = probe.clone();
        let handle = PaneHandle::availability_fixture(
            PaneSummary {
                id: pane,
                workspace_id: self.workspace,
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
                launch_preset: launch_preset.map(str::to_owned),
                assignment_id: None,
                session_name: None,
                default_shell_fallback: None,
                pinned: false,
            },
            move || {
                read.summaries.fetch_add(1, Relaxed);
                if read.exited.load(Relaxed) {
                    PaneStatus::Exited { code: Some(0) }
                } else {
                    PaneStatus::Idle
                }
            },
            move || {
                verify.stop_checks.fetch_add(1, Relaxed);
                verify.stopped.load(Relaxed)
            },
            move || crate::pane_actor::PaneActivity {
                last_output_wall_ms: Some(output.last_output_ms.load(Relaxed)).filter(|ms| *ms > 0),
                agent_state: *output.agent_state.lock().unwrap(),
                last_line: output.last_line.lock().unwrap().clone(),
                ..Default::default()
            },
        );
        self.registry.panes.write().await.insert(pane, handle);
        self.registry
            .workspaces
            .write()
            .await
            .get_mut(&self.workspace)
            .unwrap()
            .pane_ids
            .push(pane);
        (pane, probe)
    }

    async fn bus(&self, request: Request) -> Result<BusReply, ProtoError> {
        self.registry.agent_bus(self.workspace, request).await
    }

    async fn plan(&self, command: Option<Command>) -> Result<Reply, ProtoError> {
        self.registry
            .agent_plan(
                self.workspace,
                command.map(|command| (command, ActionOrigin::DaemonRpc)),
            )
            .await
            .map(|(reply, _)| reply)
    }

    async fn start_writer(&self, pane: PaneId) -> (Uuid, Claim) {
        self.bus(Request::Join {
            name: "lead".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
        })
        .await
        .unwrap();
        let plan_id = Uuid::new_v4();
        for command in [
            Command::Create {
                plan_id,
                goal: "Update the checkout".into(),
                lead: "lead".into(),
                team: vec![],
            },
            Command::Propose {
                plan_id,
                base_revision: 0,
                lead: "lead".into(),
                tasks: vec![TaskSpec {
                    id: "write".into(),
                    assignee: "lead".into(),
                    goal: "Update the checkout".into(),
                    done_when: "Tests pass".into(),
                    dependencies: vec![],
                    access: TaskAccess::Write,
                    expected_outputs: vec![],
                }],
            },
            Command::Approve {
                plan_id,
                revision: 1,
            },
        ] {
            self.plan(Some(command)).await.unwrap();
        }
        let claim = self
            .plan(Some(Command::Claim {
                plan_id,
                assignee: "lead".into(),
            }))
            .await
            .unwrap()
            .claim
            .unwrap();
        (plan_id, claim)
    }
}

#[tokio::test]
async fn inbox_and_timeline_do_not_query_pane_summaries() {
    let fixture = AvailabilityFixture::new().await;
    let (pane, probe) = fixture.pane(false).await;
    fixture
        .bus(Request::Join {
            name: "reader".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
        })
        .await
        .unwrap();
    probe.summaries.store(0, Relaxed);

    assert!(matches!(
        fixture
            .bus(Request::Inbox {
                name: "reader".into(),
                after: 0
            })
            .await
            .unwrap(),
        BusReply::Inbox { .. }
    ));
    assert!(matches!(
        fixture.bus(Request::Timeline { after: 0 }).await.unwrap(),
        BusReply::Timeline { .. }
    ));
    assert_eq!(probe.summaries.load(Relaxed), 0);
}

#[tokio::test]
async fn joins_take_the_client_from_the_pane_launch_preset() {
    let fixture = AvailabilityFixture::new().await;
    let (claude, _) = fixture.pane_launched_as(false, Some("Claude")).await;
    let (shell, _) = fixture.pane_launched_as(false, Some("shell")).await;
    for pane in [claude, shell] {
        fixture
            .bus(Request::Join {
                name: String::new(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            })
            .await
            .unwrap();
    }
    let BusReply::Members { participants, .. } = fixture.bus(Request::List).await.unwrap() else {
        panic!("expected members");
    };
    let joined: Vec<_> = participants
        .iter()
        .map(|member| (member.name.as_str(), member.pane, member.client.as_deref()))
        .collect();
    assert_eq!(
        joined,
        [("agent", shell, None), ("claude", claude, Some("claude"))]
    );
}

#[tokio::test]
async fn participants_carry_the_wall_clock_time_of_their_panes_last_output() {
    let fixture = AvailabilityFixture::new().await;
    let (pane, probe) = fixture.pane(false).await;
    fixture
        .bus(Request::Join {
            name: "lead".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
        })
        .await
        .unwrap();
    async fn last_output(fixture: &AvailabilityFixture) -> Option<u64> {
        let BusReply::Members { participants, .. } = fixture.bus(Request::List).await.unwrap()
        else {
            panic!("expected members");
        };
        participants[0].last_output_at
    }
    assert_eq!(last_output(&fixture).await, None);
    probe.last_output_ms.store(1_700_000_000_000, Relaxed);
    assert_eq!(last_output(&fixture).await, Some(1_700_000_000_000));
}

#[tokio::test]
async fn participants_carry_their_panes_agent_state_and_last_line() {
    let fixture = AvailabilityFixture::new().await;
    let (pane, probe) = fixture.pane(false).await;
    fixture
        .bus(Request::Join {
            name: "lead".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
        })
        .await
        .unwrap();
    async fn lead(fixture: &AvailabilityFixture) -> daedalus_proto::agent_bus::Participant {
        let BusReply::Board(board) = fixture.bus(Request::Board).await.unwrap() else {
            panic!("expected a board");
        };
        board.participants.into_iter().next().unwrap()
    }
    let before = lead(&fixture).await;
    assert_eq!((before.agent_state, before.last_line), (None, None));
    *probe.agent_state.lock().unwrap() = Some(daedalus_proto::AgentState::Thinking);
    *probe.last_line.lock().unwrap() = Some("Running tests".into());
    let after = lead(&fixture).await;
    assert_eq!(
        after.agent_state,
        Some(daedalus_proto::AgentState::Thinking)
    );
    assert_eq!(after.last_line.as_deref(), Some("Running tests"));
}

#[tokio::test]
async fn timeline_rechecks_workspace_after_waiting_for_close() {
    let fixture = AvailabilityFixture::new().await;
    // Use a known primary so the first poll queues close on the lifecycle
    // mutex. An uncached root can yield for a filesystem probe before it queues.
    {
        let mut workspaces = fixture.registry.workspaces.write().await;
        let ws = workspaces.get_mut(&fixture.workspace).unwrap();
        ws.project.repository = Some(ws.canonical_root_dir.clone());
    }
    let guard = fixture
        .registry
        .lock_workspace_lifecycle(fixture.workspace)
        .await
        .unwrap();
    let close = fixture
        .registry
        .close_workspace(fixture.workspace, false, WorktreeRemoval::Keep);
    let timeline = fixture.bus(Request::Timeline { after: 0 });
    tokio::pin!(close, timeline);
    std::future::poll_fn(|cx| {
        assert!(close.as_mut().poll(cx).is_pending());
        assert!(timeline.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(guard);

    close.await.unwrap();
    assert!(matches!(
        timeline.await,
        Err(ProtoError::WorkspaceNotFound(id)) if id == fixture.workspace
    ));
}

#[tokio::test]
async fn plan_probes_only_tracked_exited_writers() {
    let fixture = AvailabilityFixture::new().await;
    let (pane, writer) = fixture.pane(false).await;
    let (_, unrelated) = fixture.pane(true).await;
    assert!(fixture.plan(None).await.unwrap().board.active.is_none());
    let (plan_id, claim) = fixture.start_writer(pane).await;
    assert_eq!(writer.stop_checks.load(Relaxed), 0);

    writer.exited.store(true, Relaxed);
    let board = fixture.plan(None).await.unwrap().board;
    assert_eq!(
        board.active.unwrap().tasks[0].status,
        TaskStatus::Interrupted
    );
    assert_eq!(board.write_holds[0].pane, pane);
    assert!(!board.write_holds[0].can_confirm);
    assert_eq!(writer.stop_checks.load(Relaxed), 1);

    let recover = Command::Recover {
        plan_id,
        task_id: "write".into(),
        attempt_id: claim.attempt_id,
        assignee: None,
        confirm_stopped: true,
    };
    assert!(fixture.plan(Some(recover)).await.is_err());
    writer.stopped.store(true, Relaxed);
    let confirmed = fixture
        .plan(Some(Command::Recover {
            plan_id,
            task_id: "write".into(),
            attempt_id: claim.attempt_id,
            assignee: None,
            confirm_stopped: false,
        }))
        .await
        .unwrap()
        .board;
    assert!(confirmed.write_holds.is_empty());
    assert_eq!(writer.stop_checks.load(Relaxed), 3);
    assert_eq!(unrelated.stop_checks.load(Relaxed), 0);
}

#[tokio::test]
async fn plan_keeps_probing_retained_cancelled_writer_without_an_active_plan() {
    let fixture = AvailabilityFixture::new().await;
    let (pane, writer) = fixture.pane(false).await;
    let (plan_id, _) = fixture.start_writer(pane).await;
    fixture
        .plan(Some(Command::Cancel {
            plan_id,
            revision: 1,
            reason: "Review the work".into(),
        }))
        .await
        .unwrap();

    writer.exited.store(true, Relaxed);
    let board = fixture.plan(None).await.unwrap().board;
    assert!(board.active.is_none());
    assert_eq!(board.write_holds[0].pane, pane);
    assert!(!board.write_holds[0].can_confirm);
    writer.stopped.store(true, Relaxed);
    assert!(
        fixture
            .plan(None)
            .await
            .unwrap()
            .board
            .write_holds
            .is_empty()
    );
    assert_eq!(writer.stop_checks.load(Relaxed), 2);
}

#[tokio::test]
async fn agent_nudge_waits_until_the_last_inbox_page_is_read() {
    let fixture = AvailabilityFixture::new().await;
    for name in ["lead", "builder"] {
        fixture
            .bus(Request::Join {
                name: name.into(),
                pane: fixture.pane(false).await.0,
                model: None,
                client: None,
                deliver_brief: false,
            })
            .await
            .unwrap();
    }
    for _ in 0..65 {
        fixture
            .bus(Request::Send {
                from: "builder".into(),
                to: "lead".into(),
                text: "ready".into(),
            })
            .await
            .unwrap();
    }
    for remaining in [1, 0] {
        let reply = fixture
            .bus(Request::ReadInbox {
                name: "lead".into(),
            })
            .await
            .unwrap();
        assert!(matches!(reply, BusReply::Inbox { unread: Some(count), .. } if count == remaining));
        let waiting = fixture
            .registry
            .with_nudges(|n| n.waiting(std::time::Instant::now()));
        if remaining == 1 {
            assert_eq!(waiting, [(fixture.workspace, "lead".into())]);
        } else {
            assert!(waiting.is_empty());
        }
    }
}

#[tokio::test]
async fn bus_writes_feed_the_nudger() {
    let fixture = AvailabilityFixture::new().await;
    let (lead, _) = fixture.pane(false).await;
    let (builder, _) = fixture.pane(false).await;
    let join = |name: &str, pane, deliver_brief| Request::Join {
        name: name.into(),
        pane,
        model: None,
        client: None,
        deliver_brief,
    };
    let waiting = || {
        fixture.registry.with_nudges(|nudges| {
            let mut names: Vec<_> = nudges
                .waiting(std::time::Instant::now())
                .into_iter()
                .map(|(_, name)| name)
                .collect();
            names.sort();
            names
        })
    };
    fixture.bus(join("lead", lead, false)).await.unwrap();
    assert!(waiting().is_empty());
    fixture.bus(join("builder", builder, true)).await.unwrap();
    assert_eq!(waiting(), ["builder"]);

    fixture
        .bus(Request::Send {
            from: "builder".into(),
            to: "lead".into(),
            text: "ready".into(),
        })
        .await
        .unwrap();
    assert_eq!(waiting(), ["builder", "lead"]);
    fixture
        .bus(Request::ReadInbox {
            name: "lead".into(),
        })
        .await
        .unwrap();
    assert_eq!(waiting(), ["builder"]);

    let (pane, view) = fixture
        .registry
        .agent_nudge_target(fixture.workspace, "builder")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((pane.id(), view.pane), (builder, builder));
    // No detected agent state is not Idle.
    assert!(!view.idle);

    fixture
        .registry
        .agent_brief_undelivered(fixture.workspace, "builder".into(), "the brief".into())
        .await
        .unwrap();
    let BusReply::Timeline { page } = fixture.bus(Request::Timeline { after: 0 }).await.unwrap()
    else {
        panic!("expected a timeline");
    };
    assert!(page.events.iter().any(|event| matches!(
        &event.kind,
        daedalus_proto::agent_bus::EventKind::BriefUndelivered { name, brief }
            if name == "builder" && brief.starts_with("the brief")
    )));
}
