use super::*;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{ApprovalMode, EventKind, Outcome};
use daedalus_proto::agent_plan::{
    Artifact, ArtifactKind, Claim, Command, PlanStatus, Reply as PlanReply, TaskAccess, TaskResult,
    TaskSpec, TaskStatus,
};
use uuid::Uuid;

struct Fixture {
    store: Store,
    workspace: WorkspaceId,
    id: Uuid,
    builder: PaneId,
    reviewer: PaneId,
    online: HashSet<PaneId>,
}

impl Fixture {
    fn new(directory: Option<PathBuf>) -> Self {
        let (lead, builder, reviewer) = (PaneId::new(), PaneId::new(), PaneId::new());
        let fixture = Self {
            store: Store::new(directory),
            workspace: WorkspaceId::new(),
            id: Uuid::new_v4(),
            builder,
            reviewer,
            online: [lead, builder, reviewer].into(),
        };
        for (name, pane) in [("lead", lead), ("builder", builder), ("reviewer", reviewer)] {
            fixture.bus(Request::Join {
                name: name.into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            });
        }
        fixture.bus(Request::SelectOrchestrator {
            name: "lead".into(),
        });
        fixture
    }

    fn bus(&self, request: Request) -> Reply {
        self.store
            .apply(self.workspace, request, &self.online)
            .unwrap()
    }

    fn plan(&self, command: Command) -> Result<PlanReply, ProtoError> {
        self.as_origin(command, ActionOrigin::DaemonRpc)
    }

    fn as_origin(&self, command: Command, origin: ActionOrigin) -> Result<PlanReply, ProtoError> {
        self.store
            .apply_plan(
                self.workspace,
                Some((command, origin)),
                &self.online,
                &HashSet::new(),
            )
            .map(|(reply, _)| reply)
    }

    fn board(&self) -> PlanReply {
        self.store
            .apply_plan(self.workspace, None, &self.online, &HashSet::new())
            .unwrap()
            .0
    }

    fn create(&self) -> Command {
        Command::Create {
            plan_id: self.id,
            goal: "Produce and review a patch".into(),
            lead: "lead".into(),
            team: vec!["builder".into(), "reviewer".into()],
        }
    }

    fn proposal(&self, base_revision: u64, tasks: Vec<TaskSpec>) -> Command {
        Command::Propose {
            plan_id: self.id,
            base_revision,
            lead: "lead".into(),
            tasks,
        }
    }

    fn approve(&self, revision: u64) -> Command {
        Command::Approve {
            plan_id: self.id,
            revision,
        }
    }

    fn start(&self, tasks: Vec<TaskSpec>) {
        self.plan(self.create()).unwrap();
        self.plan(self.proposal(0, tasks)).unwrap();
        self.plan(self.approve(1)).unwrap();
    }

    fn claim(&self, assignee: &str) -> Option<Claim> {
        self.plan(Command::Claim {
            plan_id: self.id,
            assignee: assignee.into(),
        })
        .unwrap()
        .claim
    }

    fn report(&self, claim: &Claim, outcome: Outcome) -> Command {
        Command::Report {
            plan_id: self.id,
            task_id: claim.task.id.clone(),
            attempt_id: claim.attempt_id,
            assignee: claim.task.assignee.clone(),
            outcome,
            result: TaskResult {
                summary: "Checked relevant tests".into(),
                artifacts: vec![Artifact {
                    kind: ArtifactKind::GitCommit,
                    value: "c".repeat(40),
                }],
            },
        }
    }
}

fn task(id: &str, assignee: &str, access: TaskAccess, dependencies: &[&str]) -> TaskSpec {
    TaskSpec {
        id: id.into(),
        assignee: assignee.into(),
        goal: format!("Perform {id}"),
        done_when: "Tests pass".into(),
        dependencies: dependencies.iter().map(|name| (*name).into()).collect(),
        access,
        expected_outputs: vec![],
    }
}

#[test]
fn identical_replay_after_restart_returns_accepted_reply_and_stale_approval_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = Fixture::new(Some(dir.path().into()));
    let create = f.create();
    let created = f.plan(create.clone()).unwrap();
    let proposal = f.proposal(0, vec![task("patch", "builder", TaskAccess::Write, &[])]);
    let proposed = f.plan(proposal.clone()).unwrap();
    f.plan(Command::SendBack {
        plan_id: f.id,
        revision: 1,
        note: "Include review".into(),
    })
    .unwrap();
    assert!(f.plan(f.approve(1)).is_err());
    f.plan(f.proposal(1, vec![task("review", "reviewer", TaskAccess::Read, &[])]))
        .unwrap();
    f.store = Store::new(Some(dir.path().into()));
    assert_eq!(f.plan(create).unwrap(), created);
    assert_eq!(f.plan(proposal).unwrap(), proposed);
    assert!(
        f.plan(f.proposal(0, vec![task("new", "builder", TaskAccess::Write, &[])]))
            .is_err()
    );
    assert!(f.plan(f.approve(1)).is_err());
    let active = f.board().board.active.unwrap();
    assert_eq!(active.revision, 2);
    assert_eq!(active.status, PlanStatus::AwaitingApproval);
}

#[test]
fn a_new_revision_keeps_the_previous_tasks() {
    let f = Fixture::new(None);
    f.plan(f.create()).unwrap();
    let first = vec![task("patch", "builder", TaskAccess::Write, &[])];
    f.plan(f.proposal(0, first.clone())).unwrap();
    assert!(f.board().board.active.unwrap().previous_tasks.is_empty());
    f.plan(Command::SendBack {
        plan_id: f.id,
        revision: 1,
        note: "Include review".into(),
    })
    .unwrap();
    let second = vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["patch"]),
    ];
    f.plan(f.proposal(1, second.clone())).unwrap();
    let active = f.board().board.active.unwrap();
    assert_eq!(active.revision, 2);
    assert_eq!(active.previous_tasks, first);
    let current: Vec<_> = active.tasks.iter().map(|task| task.spec.clone()).collect();
    assert_eq!(current, second);
}

#[test]
fn an_attempt_carries_the_time_it_started() {
    let f = Fixture::new(None);
    f.start(vec![task("patch", "builder", TaskAccess::Write, &[])]);
    let claim = f.claim("builder").unwrap();
    let active = f.board().board.active.unwrap();
    let attempt = active.tasks[0].attempts.last().unwrap();
    assert_eq!(attempt.id, claim.attempt_id);
    assert!(attempt.started_at_ms > 0);
    // Claiming again resumes the attempt and keeps its start.
    f.claim("builder").unwrap();
    let again = f.board().board.active.unwrap();
    assert_eq!(again.tasks[0].attempts.last().unwrap(), attempt);
}

#[test]
fn invalid_graphs_cannot_replace_the_pending_proposal() {
    let f = Fixture::new(None);
    f.plan(f.create()).unwrap();
    for invalid in [
        vec![task("a", "builder", TaskAccess::Write, &["missing"])],
        vec![
            task("a", "builder", TaskAccess::Write, &["b"]),
            task("b", "reviewer", TaskAccess::Read, &["a"]),
        ],
        vec![
            task("a", "builder", TaskAccess::Write, &[]),
            task("a", "reviewer", TaskAccess::Read, &[]),
        ],
        vec![task("a", "other", TaskAccess::Write, &[])],
    ] {
        assert!(f.plan(f.proposal(0, invalid)).is_err());
    }
    assert_eq!(f.board().board.active.unwrap().revision, 0);
}

#[test]
fn completed_prerequisite_hands_the_exact_result_to_the_reviewer() {
    let f = Fixture::new(None);
    f.start(vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["patch"]),
    ]);
    assert!(f.claim("reviewer").is_none());
    let builder = f.claim("builder").unwrap();
    assert_eq!(f.claim("builder").unwrap(), builder);
    let report = f.report(&builder, Outcome::Completed);
    let Command::Report { result, .. } = &report else {
        unreachable!()
    };
    f.plan(report.clone()).unwrap();
    let review = f.claim("reviewer").unwrap();
    assert_eq!(review.prerequisites.len(), 1);
    assert_eq!(review.prerequisites[0].task_id, "patch");
    assert_eq!(&review.prerequisites[0].result, result);
    f.plan(f.report(&review, Outcome::Completed)).unwrap();
    let board = f.board().board;
    assert!(board.active.is_none());
    assert_eq!(board.history[0].status, PlanStatus::Completed);
}

#[test]
fn simultaneous_standalone_and_managed_claims_cannot_occupy_the_same_participant() {
    let f = Fixture::new(None);
    f.start(vec![task("patch", "builder", TaskAccess::Write, &[])]);
    f.bus(Request::SetApprovalMode {
        mode: ApprovalMode::AutoStart,
    });
    f.bus(Request::Dispatch {
        from: "lead".into(),
        to: "builder".into(),
        goal: "Independent".into(),
        done_when: "Verified".into(),
        artifacts: vec![],
    });
    let ready = std::sync::Barrier::new(2);
    let (managed, standalone) = std::thread::scope(|scope| {
        let managed = scope.spawn(|| {
            ready.wait();
            f.claim("builder").is_some()
        });
        let standalone = scope.spawn(|| {
            ready.wait();
            matches!(
                f.bus(Request::Claim {
                    name: "builder".into()
                }),
                Reply::Claimed { task: Some(_) }
            )
        });
        (managed.join().unwrap(), standalone.join().unwrap())
    });
    assert_ne!(managed, standalone);
}

#[test]
fn standalone_board_reports_managed_occupancy_until_the_attempt_is_released() {
    let mut f = Fixture::new(None);
    f.start(vec![task("patch", "builder", TaskAccess::Read, &[])]);
    f.bus(Request::SetApprovalMode {
        mode: ApprovalMode::AutoStart,
    });
    f.bus(Request::Dispatch {
        from: "lead".into(),
        to: "builder".into(),
        goal: "Independent".into(),
        done_when: "Verified".into(),
        artifacts: vec![],
    });
    assert!(f.claim("builder").is_some());
    let occupancy = |f: &Fixture| serde_json::to_value(f.bus(Request::Board)).unwrap();
    assert_eq!(
        occupancy(&f)["managed_busy"],
        serde_json::json!(["builder"])
    );

    f.online.remove(&f.builder);
    let replacement = PaneId::new();
    f.online.insert(replacement);
    f.bus(Request::Join {
        name: "builder".into(),
        pane: replacement,
        model: None,
        client: None,
        deliver_brief: false,
    });
    assert_eq!(
        f.board().board.active.unwrap().tasks[0].status,
        TaskStatus::Interrupted
    );
    assert_eq!(
        occupancy(&f)["managed_busy"],
        serde_json::json!(["builder"])
    );
    let standalone_claim = || Request::Claim {
        name: "builder".into(),
    };
    assert_eq!(f.bus(standalone_claim()), Reply::Claimed { task: None });

    f.plan(Command::Cancel {
        plan_id: f.id,
        revision: 1,
        reason: "Stop managed work".into(),
    })
    .unwrap();
    assert!(occupancy(&f).get("managed_busy").is_none());
    assert!(matches!(
        f.bus(standalone_claim()),
        Reply::Claimed { task: Some(task) } if task.goal == "Independent"
    ));
}

#[test]
fn restart_interrupts_unrecognized_pane_and_recovery_invalidates_only_the_old_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = Fixture::new(Some(dir.path().into()));
    f.start(vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["patch"]),
    ]);
    let old = f.claim("builder").unwrap();
    f.online.remove(&f.builder);
    f.store = Store::new(Some(dir.path().into()));
    let board = f.board().board;
    assert_eq!(
        board.active.unwrap().tasks[0].status,
        TaskStatus::Interrupted
    );
    assert!(f.claim("reviewer").is_none());
    let replacement = PaneId::new();
    f.online.insert(replacement);
    f.bus(Request::Join {
        name: "builder".into(),
        pane: replacement,
        model: None,
        client: None,
        deliver_brief: false,
    });
    let recover = |confirm_stopped| Command::Recover {
        plan_id: f.id,
        task_id: "patch".into(),
        attempt_id: old.attempt_id,
        assignee: None,
        confirm_stopped,
    };
    assert!(f.plan(recover(false)).is_err());
    f.plan(recover(true)).unwrap();
    let new = f.claim("builder").unwrap();
    assert_ne!(old.attempt_id, new.attempt_id);
    assert!(f.plan(f.report(&old, Outcome::Completed)).is_err());
    assert!(f.claim("reviewer").is_none());
    f.plan(f.report(&new, Outcome::Completed)).unwrap();
    assert!(f.claim("reviewer").is_some());
}

#[test]
fn cancelled_writer_holds_successor_until_offline_disposition_is_confirmed() {
    let mut f = Fixture::new(None);
    f.start(vec![task("patch", "builder", TaskAccess::Write, &[])]);
    let writer = f.claim("builder").unwrap();
    f.plan(Command::Cancel {
        plan_id: f.id,
        revision: 1,
        reason: "Use successor".into(),
    })
    .unwrap();
    assert!(f.plan(f.report(&writer, Outcome::Completed)).is_err());
    f.bus(Request::Leave {
        name: "builder".into(),
    });
    let confirm = Command::ConfirmStopped { pane: f.builder };
    assert!(f.plan(confirm.clone()).is_err());
    f.bus(Request::Join {
        name: "builder".into(),
        pane: f.builder,
        model: None,
        client: None,
        deliver_brief: false,
    });
    f.id = Uuid::new_v4();
    f.start(vec![task("rewrite", "reviewer", TaskAccess::Write, &[])]);
    assert!(f.claim("reviewer").is_none());
    f.online.remove(&f.builder);
    assert!(f.board().board.write_holds[0].can_confirm);
    f.plan(confirm).unwrap();
    assert!(f.claim("reviewer").is_some());
}

#[test]
fn automation_cannot_create_or_approve_plans() {
    let f = Fixture::new(None);
    let automation = ActionOrigin::AutomationAuthenticated;
    assert!(matches!(
        f.as_origin(f.create(), automation),
        Err(ProtoError::Unauthorized(_))
    ));
    f.plan(f.create()).unwrap();
    f.as_origin(
        f.proposal(0, vec![task("patch", "builder", TaskAccess::Write, &[])]),
        automation,
    )
    .unwrap();
    assert!(matches!(
        f.as_origin(f.approve(1), automation),
        Err(ProtoError::Unauthorized(_))
    ));
    f.as_origin(f.approve(1), ActionOrigin::HumanAuthenticated)
        .unwrap();
    assert_eq!(
        f.board().board.active.unwrap().approval.unwrap().origin,
        ActionOrigin::HumanAuthenticated
    );
}

#[test]
fn failed_persistence_preserves_board_and_allows_the_same_create_to_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus");
    let f = Fixture::new(Some(path.clone()));
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::write(&path, b"blocked").unwrap();
    assert!(matches!(f.plan(f.create()), Err(ProtoError::IoError(_))));
    assert!(f.board().board.active.is_none());
    std::fs::remove_file(path).unwrap();
    assert!(f.plan(f.create()).unwrap().board.active.is_some());
}

#[test]
fn older_bus_snapshot_loads_with_an_empty_plan_board() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = WorkspaceId::new();
    let lead = PaneId::new();
    std::fs::write(dir.path().join(format!("{workspace}.json")), serde_json::to_vec(
        &serde_json::json!({ "sequence": 0, "participants": {"lead": lead}, "orchestrator": "lead", "tasks": [], "events": [] })
    ).unwrap()).unwrap();
    let store = Store::new(Some(dir.path().into()));
    let board = store
        .apply_plan(workspace, None, &[lead].into(), &HashSet::new())
        .unwrap()
        .0
        .board;
    assert!(board.active.is_none());
    assert!(board.history.is_empty());
    assert_eq!(board.lead.as_deref(), Some("lead"));
    assert!(board.participants[0].online);
}

#[test]
fn writer_claims_are_exclusive_while_an_independent_read_can_run() {
    let f = Fixture::new(None);
    f.start(vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("other", "lead", TaskAccess::Write, &[]),
        task("read", "reviewer", TaskAccess::Read, &[]),
    ]);
    let ready = std::sync::Barrier::new(2);
    let writers = std::thread::scope(|scope| {
        let builder = scope.spawn(|| {
            ready.wait();
            f.claim("builder")
        });
        let lead = scope.spawn(|| {
            ready.wait();
            f.claim("lead")
        });
        [builder.join().unwrap(), lead.join().unwrap()]
    });
    let mut claims = writers.into_iter().flatten();
    let writer = claims.next().unwrap();
    assert!(claims.next().is_none());
    let active = f.board().board.active.unwrap();
    assert_eq!(
        active
            .tasks
            .iter()
            .filter(|task| task.status == TaskStatus::WaitingForWriter)
            .count(),
        1
    );
    assert_eq!(f.claim("reviewer").unwrap().task.id, "read");
    f.plan(f.report(&writer, Outcome::Blocked)).unwrap();
    let other = if writer.task.assignee == "builder" {
        "lead"
    } else {
        "builder"
    };
    assert!(f.claim(other).is_some());
}

#[test]
fn ready_projection_accounts_for_offline_and_standalone_occupied_assignees() {
    let mut f = Fixture::new(None);
    f.start(vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["patch"]),
        task("read", "reviewer", TaskAccess::Read, &[]),
    ]);
    f.online.remove(&f.reviewer);
    let active = f.board().board.active.unwrap();
    assert_eq!(active.tasks[1].status, TaskStatus::WaitingOnPrerequisites);
    assert_eq!(active.tasks[2].status, TaskStatus::WaitingForAssignee);

    f.online.insert(f.reviewer);
    f.bus(Request::SetApprovalMode {
        mode: ApprovalMode::AutoStart,
    });
    f.bus(Request::Dispatch {
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Independent".into(),
        done_when: "Verified".into(),
        artifacts: vec![],
    });
    let Reply::Claimed { task: Some(claim) } = f.bus(Request::Claim {
        name: "reviewer".into(),
    }) else {
        panic!("reviewer should take standalone task");
    };
    assert_eq!(
        f.board().board.active.unwrap().tasks[2].status,
        TaskStatus::WaitingForAssignee
    );
    f.bus(Request::Finish {
        name: "reviewer".into(),
        task: claim.id,
        outcome: Outcome::Completed,
        result: "Checked".into(),
    });
    assert_eq!(
        f.board().board.active.unwrap().tasks[2].status,
        TaskStatus::Ready
    );
}

#[tokio::test]
async fn a_stopped_writer_needs_no_operator_confirmation_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = Fixture::new(Some(dir.path().into()));
    f.start(vec![task("patch", "builder", TaskAccess::Write, &[])]);
    let claim = f.claim("builder").unwrap();
    f.online.remove(&f.builder);
    f.store
        .note_pane_stopped(f.workspace, f.builder)
        .await
        .unwrap();
    f.store = Store::new(Some(dir.path().into()));
    assert!(f.board().board.write_holds.is_empty());
    f.plan(Command::Recover {
        plan_id: f.id,
        task_id: "patch".into(),
        attempt_id: claim.attempt_id,
        confirm_stopped: false,
        assignee: Some("reviewer".into()),
    })
    .unwrap();
    let recovered = f.claim("reviewer").unwrap();
    assert_ne!(recovered.attempt_id, claim.attempt_id);
    let records = &f.board().board.active.unwrap().tasks[0].recoveries;
    assert_eq!(records[0].assignee, "reviewer");
}

#[test]
fn retained_receipt_replays_history_that_has_rolled_out_of_the_board() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = Fixture::new(Some(dir.path().into()));
    let first = f.create();
    let mut receipts = Vec::new();
    for _ in 0..12 {
        let create = f.create();
        receipts.push((create.clone(), f.plan(create).unwrap()));
        f.plan(Command::Cancel {
            plan_id: f.id,
            revision: 0,
            reason: "Close this goal".into(),
        })
        .unwrap();
        f.id = Uuid::new_v4();
    }
    f.store = Store::new(Some(dir.path().into()));
    assert_eq!(f.board().board.history.len(), 8);
    let (still_retained, original_reply) = receipts.remove(4);
    assert_eq!(f.plan(still_retained).unwrap(), original_reply);
    assert!(f.plan(first).is_err());
    assert!(f.board().board.active.is_none());
}

#[test]
fn blocked_attempt_retains_evidence_and_recovery_rejects_its_late_result() {
    let f = Fixture::new(None);
    f.start(vec![
        task("patch", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["patch"]),
    ]);
    let builder = f.claim("builder").unwrap();
    let blocked = f.report(&builder, Outcome::Blocked);
    let board = f.plan(blocked.clone()).unwrap();
    assert_eq!(f.plan(blocked).unwrap(), board);
    let plan = board.board.active.unwrap();
    assert_eq!(plan.tasks[0].status, TaskStatus::Blocked);
    assert_eq!(plan.tasks[1].status, TaskStatus::WaitingOnPrerequisites);
    assert!(f.claim("reviewer").is_none());

    let recovery = |attempt_id, assignee| Command::Recover {
        plan_id: f.id,
        task_id: "patch".into(),
        attempt_id,
        assignee,
        confirm_stopped: false,
    };
    assert!(f.plan(recovery(Uuid::new_v4(), None)).is_err());
    assert!(
        f.plan(recovery(builder.attempt_id, Some("outsider".into())))
            .is_err()
    );
    let recovered = f.plan(recovery(builder.attempt_id, None)).unwrap();
    let plan = recovered.board.active.unwrap();
    assert_eq!(plan.tasks[0].status, TaskStatus::Ready);
    assert_eq!(plan.tasks[0].attempts[0].outcome, Some(Outcome::Blocked));
    assert_eq!(plan.tasks[0].recoveries[0].attempt_id, builder.attempt_id);
    let fresh = f.claim("builder").unwrap();
    assert_ne!(builder.attempt_id, fresh.attempt_id);
    assert!(f.plan(f.report(&builder, Outcome::Completed)).is_err());
    f.plan(f.report(&fresh, Outcome::Completed)).unwrap();
    let reviewer = f.claim("reviewer").unwrap();
    assert_eq!(reviewer.prerequisites[0].task_id, "patch");
}

#[test]
fn malformed_handoff_references_leave_the_attempt_claimed_for_a_corrected_report() {
    let f = Fixture::new(None);
    f.start(vec![
        task("build", "builder", TaskAccess::Write, &[]),
        task("review", "reviewer", TaskAccess::Read, &["build"]),
    ]);
    let claimed = f.claim("builder").unwrap();
    let report = |artifacts| Command::Report {
        plan_id: f.id,
        task_id: claimed.task.id.clone(),
        attempt_id: claimed.attempt_id,
        assignee: claimed.task.assignee.clone(),
        outcome: Outcome::Completed,
        result: TaskResult {
            summary: "Ready to review".into(),
            artifacts,
        },
    };
    let artifact = |kind, value: &str| Artifact {
        kind,
        value: value.into(),
    };
    for reference in [
        artifact(ArtifactKind::GitCommit, "cafebabe"),
        artifact(ArtifactKind::WorkspacePath, "../other/report.txt"),
        artifact(ArtifactKind::WorkspacePath, "C:/other/report.txt"),
        artifact(ArtifactKind::WorkspacePath, "."),
    ] {
        assert!(f.plan(report(vec![reference])).is_err());
    }
    assert!(
        f.plan(report(vec![
            artifact(ArtifactKind::TestSummary, "Passed");
            9
        ]))
        .is_err()
    );
    assert_eq!(f.claim("builder").as_ref(), Some(&claimed));
    assert!(f.claim("reviewer").is_none());
    let references = vec![
        artifact(ArtifactKind::WorkspacePath, "tests/results.txt"),
        artifact(ArtifactKind::TestSummary, "All tests passed"),
    ];
    f.plan(report(references.clone())).unwrap();
    let review = f.claim("reviewer").unwrap();
    assert_eq!(review.prerequisites[0].result.artifacts, references);
}

#[test]
fn invalid_task_fields_cannot_displace_an_accepted_proposal() {
    let f = Fixture::new(None);
    f.plan(f.create()).unwrap();
    let valid = task("patch", "builder", TaskAccess::Write, &[]);
    let accepted = f.plan(f.proposal(0, vec![valid.clone()])).unwrap();

    let bad_id = TaskSpec {
        id: "contains space".into(),
        ..valid.clone()
    };
    let oversized_outputs = TaskSpec {
        expected_outputs: vec!["Patch".into(); 9],
        ..valid.clone()
    };
    let oversized_graph = (0..17)
        .map(|index| TaskSpec {
            id: format!("patch-{index}"),
            ..valid.clone()
        })
        .collect();
    for invalid in [
        vec![],
        vec![bad_id],
        vec![oversized_outputs],
        oversized_graph,
    ] {
        assert!(f.plan(f.proposal(1, invalid)).is_err());
    }
    assert_eq!(f.board().board, accepted.board);
    f.plan(f.approve(1)).unwrap();
    assert!(f.plan(f.proposal(1, vec![valid])).is_err());
    assert_eq!(f.board().board.active.unwrap().status, PlanStatus::Running);
}

fn plan_events(f: &Fixture) -> Vec<EventKind> {
    let Reply::Timeline { page } = f.bus(Request::Timeline { after: 0 }) else {
        panic!("expected a timeline");
    };
    page.events
        .into_iter()
        .map(|event| event.kind)
        .filter(|kind| {
            matches!(
                kind,
                EventKind::PlanTaskReady { .. }
                    | EventKind::PlanSentBack { .. }
                    | EventKind::PlanTaskReported { .. }
            )
        })
        .collect()
}

#[test]
fn approving_a_plan_records_ready_tasks_for_their_assignees() {
    let f = Fixture::new(None);
    f.start(vec![
        task("a", "builder", TaskAccess::Write, &[]),
        task("b", "reviewer", TaskAccess::Read, &["a"]),
    ]);
    assert_eq!(
        plan_events(&f),
        vec![EventKind::PlanTaskReady {
            plan: f.id,
            task_id: "a".into(),
            assignee: "builder".into(),
        }]
    );
}

#[test]
fn reporting_a_task_records_the_report_for_the_lead_and_readies_dependants() {
    let f = Fixture::new(None);
    f.start(vec![
        task("a", "builder", TaskAccess::Write, &[]),
        task("b", "reviewer", TaskAccess::Read, &["a"]),
    ]);
    let claim = f.claim("builder").unwrap();
    f.plan(f.report(&claim, Outcome::Completed)).unwrap();
    assert_eq!(
        plan_events(&f)[1..],
        [
            EventKind::PlanTaskReported {
                plan: f.id,
                task_id: "a".into(),
                assignee: "builder".into(),
                lead: "lead".into(),
                outcome: Outcome::Completed,
            },
            EventKind::PlanTaskReady {
                plan: f.id,
                task_id: "b".into(),
                assignee: "reviewer".into(),
            },
        ]
    );
}

#[test]
fn a_recovered_task_is_ready_again_and_the_last_report_still_names_the_lead() {
    let f = Fixture::new(None);
    f.start(vec![task("a", "builder", TaskAccess::Read, &[])]);
    let claim = f.claim("builder").unwrap();
    f.plan(f.report(&claim, Outcome::Blocked)).unwrap();
    f.plan(Command::Recover {
        plan_id: f.id,
        task_id: "a".into(),
        attempt_id: claim.attempt_id,
        assignee: None,
        confirm_stopped: false,
    })
    .unwrap();
    let events = plan_events(&f);
    assert_eq!(events.len(), 3);
    assert!(matches!(
        events[1],
        EventKind::PlanTaskReported {
            outcome: Outcome::Blocked,
            ..
        }
    ));
    assert!(matches!(&events[2], EventKind::PlanTaskReady { task_id, .. } if task_id == "a"));
    // Finishing the only task closes the plan; the report still names its lead.
    let claim = f.claim("builder").unwrap();
    f.plan(f.report(&claim, Outcome::Completed)).unwrap();
    assert!(matches!(
        plan_events(&f).last(),
        Some(EventKind::PlanTaskReported { lead, .. }) if lead == "lead"
    ));
}

#[test]
fn sending_a_revision_back_records_it_for_the_lead() {
    let f = Fixture::new(None);
    f.plan(f.create()).unwrap();
    f.plan(f.proposal(0, vec![task("a", "builder", TaskAccess::Write, &[])]))
        .unwrap();
    f.plan(Command::SendBack {
        plan_id: f.id,
        revision: 1,
        note: "Include review".into(),
    })
    .unwrap();
    assert_eq!(
        plan_events(&f),
        vec![EventKind::PlanSentBack {
            plan: f.id,
            lead: "lead".into(),
        }]
    );
}
