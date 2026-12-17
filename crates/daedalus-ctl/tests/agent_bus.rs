use daedalus_proto::agent_bus::{ApprovalMode, EventKind, Outcome, Reply, Task};
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::{IsolationMode, Supervisor};
use std::path::Path;
use std::process::Output;
use tokio::process::Command;
use tokio::sync::oneshot;

fn ctl(socket: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
    command
        .arg("--socket")
        .arg(socket)
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .kill_on_drop(true);
    command
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn agent(socket: &Path, workspace: &str, args: &[&str]) -> Command {
    let mut command = ctl(socket);
    command
        .arg("agent")
        .args(args)
        .args(["--workspace", workspace]);
    command
}

async fn request(socket: &Path, workspace: &str, args: &[&str]) -> Reply {
    let output = agent(socket, workspace, args).output().await.unwrap();
    serde_json::from_str(&stdout(output)).unwrap()
}

async fn spawn_agent(socket: &Path, workspace: &str) -> String {
    #[cfg(unix)]
    let shell = "/bin/sh";
    #[cfg(windows)]
    let shell = "cmd.exe";
    stdout(
        ctl(socket)
            .args([
                "pane", "spawn", workspace, "--role", "agent", "--shell", shell,
            ])
            .output()
            .await
            .unwrap(),
    )
}

async fn dispatch(socket: &Path, workspace: &str, args: &[&str]) -> Task {
    let Reply::Dispatched { task } = request(socket, workspace, args).await else {
        panic!("expected a dispatched task");
    };
    task
}

#[tokio::test]
async fn agent_next_wait_bounds_an_in_flight_claim() {
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{
        ClientMessage, Request, ResponsePayload, ServerMessage, WorkspaceId, read_frame,
        write_frame,
    };
    use std::time::Duration;

    let workspace = WorkspaceId::new();
    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let socket = listener.local_endpoint();
    for wait in ["0", "1"] {
        let (client, mut stream, claim_id) = tokio::time::timeout(Duration::from_secs(15), async {
            let mut command = agent(
                &socket,
                &workspace.to_string(),
                &["next", "worker", "--wait", wait],
            );
            let client = command
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stream = listener.accept().await.unwrap();
            let request: Request = read_frame(&mut stream).await.unwrap().unwrap();
            assert!(matches!(
                request.payload,
                ClientMessage::AgentBus {
                    request: daedalus_proto::agent_bus::Request::Claim { .. },
                    ..
                }
            ));
            (client, stream, request.id)
        })
        .await
        .expect("CLI must connect and send its initial claim");

        if wait == "0" {
            tokio::time::timeout(Duration::from_secs(15), async {
                let empty = Reply::Claimed { task: None };
                write_frame(
                    &mut stream,
                    &ServerMessage::Response {
                        id: claim_id,
                        result: Ok(ResponsePayload::AgentBus(empty.clone())),
                    },
                )
                .await
                .unwrap();
                assert!(
                    read_frame::<_, Request>(&mut stream)
                        .await
                        .unwrap()
                        .is_none()
                );
                let output = client.wait_with_output().await.unwrap();
                assert_eq!(
                    serde_json::from_str::<Reply>(&stdout(output)).unwrap(),
                    empty
                );
            })
            .await
            .expect("CLI must exit after a single claim with --wait 0");
        } else {
            // Hold the first claim open. The wait budget is shorter than the
            // default request timeout, even with room for process teardown.
            let output = tokio::time::timeout(Duration::from_secs(4), client.wait_with_output())
                .await
                .expect("in-flight claim must finish within its wait budget")
                .unwrap();
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains("may have claimed a task"));
        }
    }
}

#[tokio::test]
async fn orchestrator_dispatches_to_already_open_panes_and_workers_report_back() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("daemon.sock");
    #[cfg(windows)]
    let isolation = IsolationMode::WindowsProcessTree;
    #[cfg(not(windows))]
    let isolation = IsolationMode::PgidFallback;
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(isolation),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));

    let workspace = stdout(
        ctl(&socket)
            .args(["workspace", "create", "Agent bridge", "--dir"])
            .arg(directory.path())
            .output()
            .await
            .unwrap(),
    );
    let lead = spawn_agent(&socket, &workspace).await;
    let builder = spawn_agent(&socket, &workspace).await;
    let reviewer = spawn_agent(&socket, &workspace).await;

    for (name, pane) in [("lead", &lead), ("builder", &builder)] {
        assert!(matches!(
            request(&socket, &workspace, &["join", name, pane]).await,
            Reply::Updated { .. }
        ));
    }
    let output = ctl(&socket)
        .env("DAEDALUS_PANE_ID", &reviewer)
        .env("DAEDALUS_WORKSPACE_ID", &workspace)
        .args(["agent", "join", "reviewer"])
        .output()
        .await
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<Reply>(&stdout(output)).unwrap(),
        Reply::Updated { .. }
    ));
    request(&socket, &workspace, &["orchestrator", "lead"]).await;
    let Reply::Members {
        orchestrator,
        participants,
    } = request(&socket, &workspace, &["list"]).await
    else {
        panic!("expected workspace participants");
    };
    assert_eq!(orchestrator.as_deref(), Some("lead"));
    assert_eq!(participants.len(), 3);
    assert!(participants.iter().all(|participant| participant.online));

    let rejected = agent(
        &socket,
        &workspace,
        &[
            "dispatch",
            "builder",
            "reviewer",
            "Premature review",
            "--done-when",
            "Reviewed",
        ],
    )
    .output()
    .await
    .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("orchestrator"));

    let Reply::Proposed { task } = request(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "builder",
            "Fix the report",
            "--done-when",
            "Checks pass",
            "--artifact",
            "src/report.rs",
        ],
    )
    .await
    else {
        panic!("dispatch should require approval by default");
    };
    let Reply::Proposed { task: rejected } = request(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "reviewer",
            "Discard this proposal",
            "--done-when",
            "Reviewed",
        ],
    )
    .await
    else {
        panic!("expected a second proposal");
    };
    let Reply::Board(board) = request(&socket, &workspace, &["board"]).await else {
        panic!("expected a task board");
    };
    assert_eq!(board.mode, ApprovalMode::RequireApproval);
    assert_eq!(board.proposals, [task.clone(), rejected.clone()]);
    assert!(board.tasks.is_empty());
    assert_eq!(
        request(&socket, &workspace, &["next", "builder"]).await,
        Reply::Claimed { task: None }
    );

    request(&socket, &workspace, &["reject", &rejected.id.to_string()]).await;
    request(&socket, &workspace, &["approval-mode", "auto-start"]).await;
    let Reply::Board(board) = request(&socket, &workspace, &["board"]).await else {
        panic!("expected a task board");
    };
    assert_eq!(board.mode, ApprovalMode::AutoStart);
    assert_eq!(board.proposals, std::slice::from_ref(&task));
    assert_eq!(
        request(&socket, &workspace, &["approve", &task.id.to_string()]).await,
        Reply::Dispatched { task: task.clone() }
    );

    let queued = dispatch(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "builder",
            "Update examples",
            "--done-when",
            "Examples run",
        ],
    )
    .await;
    assert_eq!(task.artifacts, ["src/report.rs"]);
    assert!(!task.claimed);
    let Reply::Claimed {
        task: Some(claimed),
    } = request(&socket, &workspace, &["next", "builder"]).await
    else {
        panic!("expected the first task");
    };
    assert_eq!(claimed.id, task.id);
    assert!(claimed.claimed);
    let Reply::Inbox { tasks, .. } = request(&socket, &workspace, &["inbox", "builder"]).await
    else {
        panic!("expected the builder inbox");
    };
    assert_eq!(tasks, [claimed, queued.clone()]);

    let task_id = task.id.to_string();
    request(
        &socket,
        &workspace,
        &[
            "finish",
            "builder",
            &task_id,
            "completed",
            "Checks passed at fixture commit abc123",
        ],
    )
    .await;
    request(
        &socket,
        &workspace,
        &["send", "builder", "reviewer", "Ready for review at abc123"],
    )
    .await;
    assert!(matches!(
        request(&socket, &workspace, &["next", "builder"]).await,
        Reply::Claimed { task: Some(next) } if next.id == queued.id
    ));
    let review = dispatch(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "reviewer",
            "Review the patch",
            "--done-when",
            "Review posted",
            "--artifact",
            "abc123",
        ],
    )
    .await;
    let Reply::Inbox {
        tasks, messages, ..
    } = request(&socket, &workspace, &["inbox", "reviewer"]).await
    else {
        panic!("expected the reviewer inbox");
    };
    assert_eq!(tasks, std::slice::from_ref(&review));
    assert!(matches!(
        messages.events.as_slice(),
        [event] if matches!(&event.kind, EventKind::Message { from, to, text }
            if from == "builder" && to == "reviewer" && text == "Ready for review at abc123")
    ));
    assert!(matches!(
        request(&socket, &workspace, &["next", "reviewer"]).await,
        Reply::Claimed { task: Some(task) } if task.id == review.id && task.artifacts == ["abc123"]
    ));
    request(
        &socket,
        &workspace,
        &[
            "finish",
            "reviewer",
            &review.id.to_string(),
            "completed",
            "Approved fixture commit abc123",
        ],
    )
    .await;

    let Reply::Timeline { page } = request(&socket, &workspace, &["timeline"]).await else {
        panic!("expected the workspace timeline");
    };
    assert!(!page.gap);
    assert!(
        page.events
            .windows(2)
            .all(|events| events[0].sequence < events[1].sequence)
    );
    assert!(page.events.iter().any(|event| matches!(
        &event.kind,
        EventKind::TaskFinished { name, task: id, outcome: Outcome::Completed, result }
            if name == "builder" && *id == task.id && result.ends_with("abc123")
    )));
    assert!(page.events.iter().any(|event| matches!(
        &event.kind,
        EventKind::TaskFinished { name, task: id, outcome: Outcome::Completed, result }
            if name == "reviewer" && *id == review.id && result.ends_with("abc123")
    )));
    assert!(!page.events.iter().any(|event| matches!(
        &event.kind,
        EventKind::TaskDispatched { task } if task.goal == "Premature review"
    )));
    assert!(matches!(
        request(&socket, &workspace, &["timeline", "--after", &page.cursor.to_string()]).await,
        Reply::Timeline { page } if page.events.is_empty() && !page.gap
    ));

    shutdown.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn agent_plan_cli_hands_a_builder_commit_to_the_reviewer() {
    use daedalus_proto::agent_plan::{PlanStatus, Reply as PlanReply, TaskStatus};
    use serde_json::json;

    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("plans.sock");
    #[cfg(windows)]
    let isolation = IsolationMode::WindowsProcessTree;
    #[cfg(not(windows))]
    let isolation = IsolationMode::PgidFallback;
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(isolation),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let workspace = stdout(
        ctl(&socket)
            .args(["workspace", "create", "Plan handoff", "--dir"])
            .arg(directory.path())
            .output()
            .await
            .unwrap(),
    );
    let lead = spawn_agent(&socket, &workspace).await;
    let builder = spawn_agent(&socket, &workspace).await;
    let reviewer = spawn_agent(&socket, &workspace).await;
    for (name, pane) in [
        ("lead", &lead),
        ("builder", &builder),
        ("reviewer", &reviewer),
    ] {
        request(&socket, &workspace, &["join", name, pane]).await;
    }
    request(&socket, &workspace, &["orchestrator", "lead"]).await;

    fn json_file(folder: &Path, name: &str, contents: serde_json::Value) -> String {
        let path = folder.join(name);
        std::fs::write(&path, serde_json::to_vec(&contents).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }
    async fn plan(socket: &Path, workspace: &str, args: &[&str]) -> PlanReply {
        let args: Vec<_> = std::iter::once("plan")
            .chain(args.iter().copied())
            .collect();
        let output = agent(socket, workspace, &args).output().await.unwrap();
        serde_json::from_str(&stdout(output)).unwrap()
    }

    let created = plan(
        &socket,
        &workspace,
        &[
            "goal",
            "Improve readiness",
            "--lead",
            "lead",
            "--team",
            "builder",
            "--team",
            "reviewer",
        ],
    )
    .await;
    let goal = created.board.active.unwrap();
    assert_eq!(goal.status, PlanStatus::WaitingForPlan);
    let id = goal.id.to_string();
    let proposal = json_file(
        directory.path(),
        "tasks.json",
        json!([
            {"id":"build", "assignee":"builder", "goal":"Implement readiness",
             "done_when":"Commit and tests", "dependencies":[], "access":"write",
             "expected_outputs":["commit", "tests"]},
            {"id":"review", "assignee":"reviewer", "goal":"Review the implementation",
             "done_when":"Verdict recorded", "dependencies":["build"], "access":"read",
             "expected_outputs":["verdict"]}
        ]),
    );
    let proposed = plan(
        &socket,
        &workspace,
        &["propose", &id, "0", "lead", "--file", &proposal],
    )
    .await;
    let revision = proposed.revision.unwrap().to_string();
    assert_eq!(
        proposed.board.active.unwrap().status,
        PlanStatus::AwaitingApproval
    );
    assert!(
        plan(
            &socket,
            &workspace,
            &["claim", &id, "builder", "--wait", "1"]
        )
        .await
        .claim
        .is_none()
    );

    let feedback = "Record the test result with the build commit";
    let returned = plan(
        &socket,
        &workspace,
        &["send-back", &id, &revision, feedback],
    )
    .await;
    let returned = returned.board.active.unwrap();
    assert_eq!(returned.status, PlanStatus::WaitingForPlan);
    assert_eq!(returned.feedback.as_deref(), Some(feedback));

    let revised = plan(
        &socket,
        &workspace,
        &["propose", &id, &revision, "lead", "--file", &proposal],
    )
    .await;
    let revised_revision = revised.revision.unwrap();
    assert_eq!(revised_revision, proposed.revision.unwrap() + 1);
    let stale_approval = agent(&socket, &workspace, &["plan", "approve", &id, &revision])
        .output()
        .await
        .unwrap();
    assert!(!stale_approval.status.success());

    let approved = plan(
        &socket,
        &workspace,
        &["approve", &id, &revised_revision.to_string()],
    )
    .await;
    let approved = approved.board.active.unwrap();
    assert_eq!(approved.tasks[0].status, TaskStatus::Ready);
    assert_eq!(approved.tasks[1].status, TaskStatus::WaitingOnPrerequisites);
    let claim = plan(&socket, &workspace, &["claim", &id, "builder"])
        .await
        .claim
        .unwrap();
    assert!(
        plan(&socket, &workspace, &["claim", &id, "reviewer"])
            .await
            .claim
            .is_none()
    );
    stdout(
        ctl(&socket)
            .args(["pane", "close", &builder])
            .output()
            .await
            .unwrap(),
    );
    let interrupted = plan(&socket, &workspace, &["status"])
        .await
        .board
        .active
        .unwrap();
    assert_eq!(interrupted.tasks[0].status, TaskStatus::Interrupted);
    assert_eq!(
        interrupted.tasks[1].status,
        TaskStatus::WaitingOnPrerequisites
    );
    let replacement = spawn_agent(&socket, &workspace).await;
    request(&socket, &workspace, &["join", "builder", &replacement]).await;
    let old_attempt = claim.attempt_id;
    let old_attempt_id = old_attempt.to_string();
    let recover = ["plan", "recover", &id, "build", &old_attempt_id];
    let output = agent(&socket, &workspace, &recover).output().await.unwrap();
    if output.status.success() {
        let recovered: PlanReply = serde_json::from_str(&stdout(output)).unwrap();
        assert_eq!(
            recovered.board.active.unwrap().tasks[0].status,
            TaskStatus::Ready
        );
    } else {
        // Closing a pane may leave its process tree unverified, especially on Windows.
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(
                "Confirm that the previous writer has stopped before recovering this task"
            ),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let recovered = plan(
            &socket,
            &workspace,
            &[
                "recover",
                &id,
                "build",
                &old_attempt_id,
                "--confirm-stopped",
            ],
        )
        .await;
        assert_eq!(
            recovered.board.active.unwrap().tasks[0].status,
            TaskStatus::Ready
        );
    }
    let claim = plan(&socket, &workspace, &["claim", &id, "builder"])
        .await
        .claim
        .unwrap();
    assert_ne!(claim.attempt_id, old_attempt);

    let commit = "9ac39bd99881b38be12772b82bd3b46ac487ed72";
    let result = json_file(
        directory.path(),
        "result.json",
        json!({
            "summary":"Tests pass",
            "artifacts":[{"kind":"git_commit", "value":commit}]
        }),
    );
    plan(
        &socket,
        &workspace,
        &[
            "report",
            &id,
            "build",
            &claim.attempt_id.to_string(),
            "builder",
            "completed",
            "--file",
            &result,
        ],
    )
    .await;
    let review = plan(&socket, &workspace, &["claim", &id, "reviewer"])
        .await
        .claim
        .unwrap();
    assert_eq!(review.prerequisites.len(), 1);
    assert_eq!(review.prerequisites[0].task_id, "build");
    assert_eq!(review.prerequisites[0].result.artifacts[0].value, commit);
    let verdict = json_file(
        directory.path(),
        "verdict.json",
        json!({
            "summary":"Approved",
            "artifacts":[]
        }),
    );
    let finished = plan(
        &socket,
        &workspace,
        &[
            "report",
            &id,
            "review",
            &review.attempt_id.to_string(),
            "reviewer",
            "completed",
            "--file",
            &verdict,
        ],
    )
    .await;
    assert!(finished.board.active.is_none());
    assert_eq!(finished.board.history[0].status, PlanStatus::Completed);
    assert_eq!(
        finished.board.history[0].tasks[1].attempts[0]
            .result
            .as_ref()
            .unwrap()
            .summary,
        "Approved"
    );

    let successor = plan(
        &socket,
        &workspace,
        &["goal", "Review another change", "--lead", "lead"],
    )
    .await
    .board
    .active
    .unwrap();
    let reason = "Change withdrawn";
    let archived = plan(
        &socket,
        &workspace,
        &["cancel", &successor.id.to_string(), "0", reason],
    )
    .await
    .board;
    assert!(archived.active.is_none());
    let cancelled = archived
        .history
        .iter()
        .find(|plan| plan.id == successor.id)
        .unwrap();
    assert_eq!(cancelled.status, PlanStatus::Cancelled);
    assert_eq!(cancelled.cancellation_reason.as_deref(), Some(reason));

    shutdown.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn dae_short_forms_resolve_the_workspace_and_participant_from_the_pane() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("daemon.sock");
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(IsolationMode::PgidFallback),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let workspace = stdout(
        ctl(&socket)
            .args(["workspace", "create", "Dae", "--dir"])
            .arg(directory.path())
            .output()
            .await
            .unwrap(),
    );
    let [lead, builder] = [
        spawn_agent(&socket, &workspace).await,
        spawn_agent(&socket, &workspace).await,
    ];
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let program = bin.join("dae");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_daedalus-ctl"), &program).unwrap();
    let dae = |pane: Option<&str>, args: &[&str]| {
        let mut command = Command::new(&program);
        command
            .arg("--socket")
            .arg(&socket)
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .env_remove("DAEDALUS_PANE_ID")
            .env("DAEDALUS_WORKSPACE_ID", &workspace)
            .kill_on_drop(true);
        command.args(args);
        if let Some(pane) = pane {
            command.env("DAEDALUS_PANE_ID", pane);
        }
        command
    };
    // `dae agent --socket S ...`: the socket flag is global, so it parses after `agent`.
    let run = |pane: &str, args: &[&str]| dae(Some(pane), args).output();

    let joined = stdout(
        run(&builder, &["join", "builder", "--model", "Sonnet 5.5"])
            .await
            .unwrap(),
    );
    assert!(joined.ends_with("Joined as builder."), "{joined}");
    assert!(stdout(run(&lead, &["join", "lead"]).await.unwrap()).ends_with("Joined as lead."));
    request(&socket, &workspace, &["orchestrator", "lead"]).await;
    request(&socket, &workspace, &["approval-mode", "auto-start"]).await;
    request(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "builder",
            "Pin the drag anchor",
            "--done-when",
            "it holds",
        ],
    )
    .await;

    let team = stdout(run(&lead, &["team"]).await.unwrap());
    assert!(
        team.contains("builder  Agent · Sonnet 5.5     online"),
        "{team}"
    );
    let next = stdout(run(&builder, &["next"]).await.unwrap());
    assert!(next.contains("from lead: Pin the drag anchor"), "{next}");
    assert_eq!(
        stdout(
            run(&builder, &["done", "Anchored", "--path", "a.rs"])
                .await
                .unwrap()
        ),
        "Reported the task as completed."
    );
    let again = run(&builder, &["done", "Twice"]).await.unwrap();
    assert!(!again.status.success());
    assert_eq!(
        String::from_utf8_lossy(&again.stderr).trim(),
        "Nothing is claimed. Run: dae next"
    );

    assert_eq!(
        stdout(run(&lead, &["send", "builder", "hello"]).await.unwrap()),
        "Sent to builder."
    );
    // Already queued messages wake the wait without acknowledging them.
    assert_eq!(
        stdout(run(&builder, &["inbox", "--wait", "2"]).await.unwrap()),
        "lead: hello"
    );
    assert_eq!(
        stdout(run(&builder, &["inbox"]).await.unwrap()),
        "lead: hello"
    );
    assert_eq!(
        stdout(run(&builder, &["inbox"]).await.unwrap()),
        "No new messages."
    );
    assert_eq!(
        stdout(run(&builder, &["nudges", "off"]).await.unwrap()),
        "Nudges off for builder."
    );
    let named = run(&builder, &["nudges", "off", "lead"]).await.unwrap();
    assert!(!named.status.success());
    assert!(String::from_utf8_lossy(&named.stderr).contains("only its own nudges"));

    let outside = dae(None, &["team"]).output().await.unwrap();
    assert_eq!(outside.status.code(), Some(1));
    let message = String::from_utf8_lossy(&outside.stderr);
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(
        message.contains("inside a Daedalus agent terminal"),
        "{message}"
    );
    assert!(message.contains("daedalus-ctl agent"), "{message}");

    shutdown.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn dae_ask_team_and_person_reach_the_team_and_the_person() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("daemon.sock");
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(IsolationMode::PgidFallback),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let workspace = stdout(
        ctl(&socket)
            .args(["workspace", "create", "Ask", "--dir"])
            .arg(directory.path())
            .output()
            .await
            .unwrap(),
    );
    let [lead, builder, docs] = [
        spawn_agent(&socket, &workspace).await,
        spawn_agent(&socket, &workspace).await,
        spawn_agent(&socket, &workspace).await,
    ];
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let program = bin.join("dae");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_daedalus-ctl"), &program).unwrap();
    let run = |pane: &str, args: &[&str]| {
        let mut command = Command::new(&program);
        command
            .arg("--socket")
            .arg(&socket)
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .env("DAEDALUS_WORKSPACE_ID", &workspace)
            .env("DAEDALUS_PANE_ID", pane)
            .kill_on_drop(true)
            .args(args);
        command.output()
    };
    for (pane, name) in [(&lead, "lead"), (&builder, "builder"), (&docs, "docs")] {
        stdout(run(pane, &["join", name]).await.unwrap());
    }

    assert_eq!(
        stdout(
            run(&lead, &["ask", "team", "Standup in five"])
                .await
                .unwrap()
        ),
        "Sent to the team."
    );
    for pane in [&builder, &docs] {
        assert_eq!(
            stdout(run(pane, &["inbox"]).await.unwrap()),
            "lead → team: Standup in five"
        );
    }
    assert_eq!(
        stdout(run(&lead, &["inbox"]).await.unwrap()),
        "No new messages."
    );

    assert_eq!(
        stdout(
            run(&docs, &["ask", "person", "Which docs folder?"])
                .await
                .unwrap()
        ),
        "Sent to the person."
    );
    let Reply::Timeline { page } = request(&socket, &workspace, &["timeline"]).await else {
        panic!("expected a timeline");
    };
    assert!(
        page.events.iter().any(|event| matches!(
            &event.kind,
            EventKind::Message { from, to, text }
                if from == "docs" && to == daedalus_proto::agent_bus::PERSON && text == "Which docs folder?"
        )),
        "{page:?}"
    );

    // The person answers from outside the agent terminals.
    request(
        &socket,
        &workspace,
        &["send", "person", "docs", "Use docs/guide"],
    )
    .await;
    assert_eq!(
        stdout(run(&docs, &["inbox"]).await.unwrap()),
        "the person: Use docs/guide"
    );

    shutdown.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_person_starts_a_team_from_the_cli_and_the_lead_requests_an_agent() {
    use daedalus_proto::WorkspaceId;
    use daedalus_proto::agent_bus::Board;
    use daedalus_proto::agent_team::{Reply as TeamReply, Team};
    use daedalusd::agent_token::AgentKey;
    use std::os::unix::fs::PermissionsExt;

    const SHARED: &str = "shared-cli-teams-fixture";
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("daemon.sock");
    let server = DaemonServer::bind_with_auth(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(IsolationMode::PgidFallback),
        Some(SHARED.to_owned()),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));

    // A fake `claude` on the workspace's PATH, which the team's lead runs.
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let claude = bin.join("claude");
    // The fake records its pid before it becomes `sleep`, so a drop guard can kill it when an
    // assertion fails before the daemon's shutdown runs.
    let pid_file = directory.path().join("claude.pid");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 60\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    struct KillFakeClient(std::path::PathBuf);
    impl Drop for KillFakeClient {
        fn drop(&mut self) {
            if let Ok(pid) = std::fs::read_to_string(&self.0) {
                let _ = std::process::Command::new("kill").arg(pid.trim()).status();
            }
        }
    }
    let _kill_fake_client = KillFakeClient(pid_file);
    let person = |args: &[&str]| {
        let mut command = ctl(&socket);
        command.args(["--auth-token", SHARED]).args(args);
        command
    };
    let workspace = stdout(
        person(&["workspace", "create", "Team", "--dir"])
            .arg(directory.path())
            .arg("--env")
            .arg(format!("PATH={}:/usr/bin:/bin", bin.display()))
            .output()
            .await
            .unwrap(),
    );

    let started = stdout(
        person(&[
            "agent", "team", "start", "--shape", "Solo", "--goal", "Ship it",
        ])
        .args(["--workspace", &workspace])
        .output()
        .await
        .unwrap(),
    );
    assert_eq!(started, "lead  started");
    let Reply::Board(board) = serde_json::from_str::<Reply>(&stdout(
        person(&["agent", "board", "--workspace", &workspace])
            .output()
            .await
            .unwrap(),
    ))
    .unwrap() else {
        panic!("expected the board");
    };
    let Board {
        team, participants, ..
    } = board;
    let Some(Team { members, .. }) = team else {
        panic!("the team should be on the board");
    };
    assert_eq!(members, ["lead"]);
    let lead = participants
        .iter()
        .find(|member| member.name == "lead")
        .unwrap();

    // The lead, with the token and the pane its terminal gets.
    let token = AgentKey::from_daemon_token(Some(SHARED))
        .unwrap()
        .token(WorkspaceId(workspace.parse().unwrap()));
    let as_lead = |args: &[&str]| {
        let mut command = ctl(&socket);
        command
            .args(["--auth-token", &token])
            .env("DAEDALUS_PANE_ID", lead.pane.0.to_string())
            .env("DAEDALUS_WORKSPACE_ID", &workspace)
            .arg("agent")
            .args(args);
        command
    };
    // The lead's token reaches the person under its own name, never as the person.
    let impersonated = as_lead(&["send", "person", "lead", "Approved"])
        .output()
        .await
        .unwrap();
    assert!(!impersonated.status.success());
    assert!(
        String::from_utf8_lossy(&impersonated.stderr)
            .contains("Only the person can send as the person."),
        "{}",
        String::from_utf8_lossy(&impersonated.stderr)
    );
    assert_eq!(
        stdout(
            as_lead(&["ask", "person", "Which branch?"])
                .output()
                .await
                .unwrap()
        ),
        "Sent to the person."
    );
    let asked = stdout(
        as_lead(&[
            "request-agent",
            "--role",
            "Docs",
            "--client",
            "claude",
            "--reason",
            "Needs docs.",
        ])
        .output()
        .await
        .unwrap(),
    );
    assert_eq!(
        asked,
        "Asked the person for Docs (Claude). You will get a message when they answer."
    );
    // Under --json the lead gets the daemon's bus reply, like every other agent command.
    let asked = stdout(
        as_lead(&[
            "request-agent",
            "--role",
            "Tests",
            "--client",
            "codex",
            "--model",
            "gpt-6.2-sol",
            "--reason",
            "Needs tests.",
            "--json",
        ])
        .output()
        .await
        .unwrap(),
    );
    assert!(
        matches!(
            serde_json::from_str::<Reply>(&asked),
            Ok(Reply::Updated { .. })
        ),
        "{asked}"
    );
    let requests = stdout(
        person(&["agent", "team", "requests", "--workspace", &workspace])
            .output()
            .await
            .unwrap(),
    );
    assert!(
        requests.contains("lead wants another agent: Claude as Docs (1 of 2 extra)")
            && requests.contains("Reason: Needs docs."),
        "{requests}"
    );

    // Every --json team listing is one labeled object on stdout.
    let json = |args: &[&str]| {
        let mut command = person(&["agent", "team"]);
        command
            .args(args)
            .args(["--workspace", &workspace, "--json"]);
        command
    };
    let listed: serde_json::Value =
        serde_json::from_str(&stdout(json(&["requests"]).output().await.unwrap())).unwrap();
    assert_eq!(listed["kind"], "agent_requests");
    assert_eq!(listed["team"]["name"], "Solo");
    assert_eq!(listed["agent_requests"].as_array().unwrap().len(), 2);
    assert_eq!(listed["agent_requests"][1]["model"], "gpt-6.2-sol");
    let shapes = stdout(json(&["shapes"]).output().await.unwrap());
    assert!(
        matches!(
            serde_json::from_str::<TeamReply>(&shapes),
            Ok(TeamReply::Shapes { ref builtin, .. }) if builtin.len() == 3
        ),
        "{shapes}"
    );
    let worktrees = stdout(json(&["worktrees"]).output().await.unwrap());
    assert_eq!(
        serde_json::from_str::<TeamReply>(&worktrees).unwrap(),
        TeamReply::Worktrees {
            worktrees: Vec::new()
        }
    );
    // There is no prompt to answer under --json, so stop asks for --yes and prints nothing.
    let unconfirmed = json(&["stop"]).output().await.unwrap();
    assert_eq!(unconfirmed.status.code(), Some(1));
    assert!(unconfirmed.stdout.is_empty(), "{:?}", unconfirmed.stdout);
    assert!(
        String::from_utf8_lossy(&unconfirmed.stderr)
            .contains("With --json there is no prompt to answer. Pass --yes to stop the team."),
        "{}",
        String::from_utf8_lossy(&unconfirmed.stderr)
    );

    // --extra is bounded before anything reaches the daemon, with the daemon's own message.
    let too_many = person(&["agent", "team", "start", "--shape", "Solo", "--extra", "9"])
        .args(["--workspace", &workspace])
        .output()
        .await
        .unwrap();
    assert_eq!(too_many.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&too_many.stderr)
            .contains("A team may request at most 4 extra agents."),
        "{}",
        String::from_utf8_lossy(&too_many.stderr)
    );

    // Starting a team is the person's. The daemon refuses the token on the first lookup, and the
    // client no longer repeats that refusal in its own words.
    let refused = as_lead(&["team", "start", "--shape", "Solo"])
        .output()
        .await
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("This agent token only reaches agent and plan actions in its own workspace."),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );

    let stopped = stdout(
        person(&["agent", "team", "stop", "--yes", "--workspace", &workspace])
            .output()
            .await
            .unwrap(),
    );
    // The goal made a plan, and the lead stays on the board until the plan is cancelled.
    assert_eq!(
        stopped,
        "lead  kept on the board  Close the active plan before removing one of its participants"
    );
    let _ = shutdown.send(());
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn helper_wait_watches_the_original_group_and_reports_unfinished_members() {
    use daedalus_proto::{
        ClientMessage, PaneId, Request, ResponsePayload, ServerMessage, WorkspaceId,
        actions_v2::{
            ActionReply, ActionRequest, ActionValue, AutomationState, EventCursor, HelperLink,
        },
        read_frame,
        transport::IpcListener,
        write_frame,
    };
    use std::time::Duration;
    let workspace = WorkspaceId::new();
    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let parent = PaneId::new();
    let member = |name: &str| HelperLink {
        parent,
        parent_name: "lead".into(),
        helper: PaneId::new(),
        name: name.into(),
        stop_with_parent: false,
        status: "running".into(),
    };
    for (wait, mode) in [
        ("5", "all"),
        ("1", "timeout"),
        ("5", "first"),
        ("5", "cancel"),
    ] {
        let mut group = vec![member("first"), member("second")];
        let mut args = vec!["helpers", "--wait", wait, "--json"];
        let parent_id = parent.0.to_string();
        if mode == "first" {
            args.extend(["--first", "--report", "completed"]);
        } else if mode == "cancel" {
            args.extend(["--parent", &parent_id]);
        }
        let client = agent(&listener.local_endpoint(), &workspace.to_string(), &args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(12), async {
            let mut stream = listener.accept().await.unwrap();
            let cursor = EventCursor {
                epoch: uuid::Uuid::new_v4(),
                sequence: 0,
            };
            let mut reads = 0;
            while let Some(call) = read_frame::<_, Request>(&mut stream).await.unwrap() {
                if matches!(&call.payload, ClientMessage::AgentBus {
                    workspace_id, request: daedalus_proto::agent_bus::Request::List,
                } if *workspace_id == workspace)
                {
                    assert_eq!(mode, "cancel");
                    write_frame(
                        &mut stream,
                        &ServerMessage::Response {
                            id: call.id,
                            result: Ok(ResponsePayload::AgentBus(Reply::Members {
                                participants: Vec::new(),
                                orchestrator: None,
                            })),
                        },
                    )
                    .await
                    .unwrap();
                    continue;
                }
                let ClientMessage::ExecuteActionV2(call_data) = call.payload else {
                    panic!()
                };
                assert_eq!(
                    call_data.request,
                    ActionRequest::AutomationStatus {
                        workspace_id: workspace
                    }
                );
                assert_eq!(call_data.request_id, None);
                if reads == 1 {
                    group[0].status = "exited".into();
                    group[1].status = "attention".into();
                    group.push(member("late"));
                }
                if reads == 2 && wait == "5" {
                    group[1].status = "done".into();
                }
                reads += 1;
                write_frame(
                    &mut stream,
                    &ServerMessage::Response {
                        id: call.id,
                        result: Ok(ResponsePayload::ActionV2(Box::new(ActionReply {
                            cursor,
                            result: ActionValue::Automation(AutomationState {
                                helpers: group.clone(),
                                ..Default::default()
                            }),
                        }))),
                    },
                )
                .await
                .unwrap();
            }
            client.wait_with_output().await.unwrap()
        })
        .await
        .unwrap();
        assert_eq!(
            reply.status.success(),
            matches!(mode, "all" | "first"),
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
        if mode == "cancel" {
            assert!(String::from_utf8_lossy(&reply.stderr).contains("wait cancelled"));
            continue;
        }
        let result: Vec<HelperLink> = serde_json::from_slice(&reply.stdout).unwrap();
        if mode == "first" {
            assert_eq!(result, group[..1]);
            assert_eq!(group[1].status, "attention");
            continue;
        }
        assert_eq!(result, group[..2]);
        assert_eq!(
            result[1].status,
            if wait == "5" { "done" } else { "attention" }
        );
    }
}

#[tokio::test]
async fn inbox_history_and_explicit_cursors_leave_all_messages_unread() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("daemon.sock");
    #[cfg(windows)]
    let isolation = IsolationMode::WindowsProcessTree;
    #[cfg(not(windows))]
    let isolation = IsolationMode::PgidFallback;
    let server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        Supervisor::with_mode(isolation),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let daemon = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));

    let workspace = stdout(
        ctl(&socket)
            .args(["workspace", "create", "Agent bridge", "--dir"])
            .arg(directory.path())
            .output()
            .await
            .unwrap(),
    );
    let lead = spawn_agent(&socket, &workspace).await;
    let builder = spawn_agent(&socket, &workspace).await;

    for (name, pane) in [("lead", &lead), ("builder", &builder)] {
        assert!(matches!(
            request(&socket, &workspace, &["join", name, pane]).await,
            Reply::Updated { .. }
        ));
    }

    request(&socket, &workspace, &["orchestrator", "lead"]).await;
    request(&socket, &workspace, &["approval-mode", "auto-start"]).await;
    let task = dispatch(
        &socket,
        &workspace,
        &[
            "dispatch",
            "lead",
            "builder",
            "Build",
            "--done-when",
            "Built",
        ],
    )
    .await;
    for i in 1..=65 {
        request(
            &socket,
            &workspace,
            &["send", "lead", "builder", &i.to_string()],
        )
        .await;
    }
    let inbox = |args: &[&str]| {
        agent(&socket, &workspace, &["inbox"])
            .env("DAEDALUS_PANE_ID", &builder)
            .args(args)
            .output()
    };
    let Reply::Inbox {
        tasks,
        messages,
        unread,
    } = request(&socket, &workspace, &["inbox", "builder", "--all"]).await
    else {
        panic!("expected one combined inbox");
    };
    assert_eq!(tasks, [task]);
    assert_eq!(unread, None);
    assert_eq!(messages.events.len(), 65);
    assert_eq!(messages.cursor, messages.events[64].sequence);
    let mut expected = vec!["Task (queued) from lead: Build".to_string()];
    expected.extend((1..=65).map(|i| format!("lead: {i}")));
    assert_eq!(
        stdout(inbox(&["--all"]).await.unwrap()),
        expected.join("\n")
    );

    let json_inbox = |output| serde_json::from_str::<Reply>(&stdout(output)).unwrap();
    let Reply::Inbox {
        messages: first,
        unread: None,
        ..
    } = json_inbox(inbox(&["--json", "--after", "0"]).await.unwrap())
    else {
        panic!("explicit zero must preview the first page");
    };
    assert_eq!(first.events, messages.events[..64]);
    let cursor = first.cursor.to_string();
    let Reply::Inbox {
        messages: last,
        unread: None,
        ..
    } = json_inbox(inbox(&["--json", "--after", &cursor]).await.unwrap())
    else {
        panic!("explicit cursor must preview the next page");
    };
    assert_eq!(last.events, messages.events[64..]);
    for (page, remaining) in [(first, 1), (last, 0)] {
        let Reply::Inbox {
            messages, unread, ..
        } = json_inbox(inbox(&["--json"]).await.unwrap())
        else {
            panic!("expected unread messages");
        };
        assert_eq!(messages, page);
        assert_eq!(unread, Some(remaining));
    }
    shutdown.send(()).unwrap();
    daemon.await.unwrap().unwrap();
}
