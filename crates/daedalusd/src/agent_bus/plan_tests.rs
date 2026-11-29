use super::*;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{ApprovalMode, Outcome};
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
