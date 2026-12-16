use super::{record_framed_action, send_rpc_result, test_supervisor};
#[cfg(unix)]
use daedalus_proto::PaneId;
use daedalus_proto::actions_v2::{
    ActionCall, ActionReply, ActionRequest as Action, ActionValue, EventCursor, EventPage,
};
use daedalus_proto::agent_bus::{ApprovalMode, EventKind, Outcome, Reply as AgentReply};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::workbench::{
    ConflictChoice, NamedSource, SHARED_WORKSPACE_FILE, WidgetDefinition, WidgetInstance,
    WidgetSource, WidgetTemplate, WorkbenchState, WorkspaceImportSource,
};
use daedalus_proto::{
    ActivityKind, AgentState, ClientMessage, PaneRole, PaneSummary, ProtoError,
    ResponsePayload as Reply, StatusLevel, WorkspaceId, WorkspaceInfo,
};
use daedalusd::server::DaemonServer;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;
use uuid::Uuid;

pub(super) struct TypedFixture {
    pub(super) directory: TempDir,
    pub(super) project: PathBuf,
    client: IpcStream,
    shutdown: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    next_id: u64,
    session: Uuid,
    pub(super) evidence_scenario: Option<&'static str>,
}

impl TypedFixture {
    pub(super) async fn start() -> Self {
        Self::bind(None, None, None).await
    }

    pub(super) async fn bind(
        shared: Option<&str>,
        human: Option<&str>,
        automation: Option<&str>,
    ) -> Self {
        Self::bind_at(TempDir::new().unwrap(), shared, human, automation).await
    }

    async fn bind_at(
        directory: TempDir,
        shared: Option<&str>,
        human: Option<&str>,
        automation: Option<&str>,
    ) -> Self {
        let project = directory.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let socket = directory.path().join("control.sock");
        let mut server = DaemonServer::bind_with_auth(
            socket.clone(),
            directory.path().join("runtime"),
            None,
            Some(directory.path().join("state.json")),
            test_supervisor(),
            shared.map(String::from),
        )
        .await
        .unwrap();
        server.set_worktrees_dir(directory.path().join("worktrees"));
        server
            .configure_action_credentials(human.map(String::from), automation.map(String::from))
            .unwrap();
        let (shutdown, done) = oneshot::channel();
        let task = tokio::spawn(server.serve(async {
            let _ = done.await;
        }));
        let client = IpcStream::connect(&socket).await.unwrap();
        Self {
            directory,
            project,
            client,
            shutdown,
            task,
            next_id: 0,
            session: Uuid::new_v4(),
            evidence_scenario: None,
        }
    }

    pub(super) async fn wire(&mut self, payload: ClientMessage) -> Result<Reply, ProtoError> {
        self.next_id += 1;
        tokio::time::timeout(
            Duration::from_secs(10),
            send_rpc_result(&mut self.client, self.next_id, payload),
        )
        .await
        .expect("timed out waiting for the daemon")
    }

    pub(super) async fn call(&mut self, call: ActionCall) -> Result<ActionReply, ProtoError> {
        let action_id = call.request.id();
        let response = self
            .wire(ClientMessage::ExecuteActionV2(Box::new(call)))
            .await?;
        let Reply::ActionV2(reply) = response else {
            panic!("unexpected {action_id} envelope: {response:?}");
        };
        if let Some(scenario) = self.evidence_scenario {
            record_framed_action(scenario, action_id);
        }
        Ok(*reply)
    }

    pub(super) async fn action(&mut self, request: Action) -> Result<ActionValue, ProtoError> {
        self.call(ActionCall {
            request_id: request.mutates().then(Uuid::new_v4),
            session_id: Some(self.session),
            request,
        })
        .await
        .map(|reply| reply.result)
    }

    async fn events(&mut self, after: Option<EventCursor>) -> EventPage {
        let response = self
            .wire(ClientMessage::ReadActionEventsV2 { after })
            .await
            .unwrap();
        let Reply::ActionEventsV2(page) = response else {
            panic!("expected a page of action events, got {response:?}");
        };
        page
    }

    pub(super) async fn rpc(&mut self, request: Action) -> Reply {
        let action_id = request.id();
        let value = self.action(request).await.unwrap_or_else(|error| {
            panic!("{action_id} failed: {error:?}");
        });
        let ActionValue::Rpc(reply) = value else {
            panic!("unexpected {action_id} reply: {value:?}");
        };
        *reply
    }

    async fn workspace(&mut self) -> WorkspaceId {
        let response = self
            .rpc(Action::CreateManualWorkspace {
                root_dir: self.project.clone(),
                name: "Typed fixture".into(),
            })
            .await;
        let Reply::WorkspaceCreated(workspace) = response else {
            panic!("expected workspace creation, got {response:?}");
        };
        workspace.id
    }

    /// A workspace on the fixture's project whose panes start with `env`, such as a `PATH`
    /// that finds fake clients.
    #[cfg(unix)]
    pub(super) async fn workspace_with_env(
        &mut self,
        env: std::collections::HashMap<String, String>,
    ) -> WorkspaceId {
        let response = self
            .rpc(Action::CreateWorkspaceOnly {
                name: "Typed fixture".into(),
                root_dir: self.project.clone(),
                env,
            })
            .await;
        let Reply::WorkspaceCreated(workspace) = response else {
            panic!("expected workspace creation, got {response:?}");
        };
        workspace.id
    }

    pub(super) async fn state(&mut self, workspace_id: WorkspaceId) -> WorkspaceInfo {
        let reply = self.rpc(Action::WorkspaceState { workspace_id }).await;
        let Reply::WorkspaceResolved(state) = reply else {
            panic!("expected workspace state, got {reply:?}");
        };
        state
    }

    async fn spawn(&mut self, workspace_id: WorkspaceId, role: PaneRole) -> PaneSummary {
        spawned(
            self.rpc(Action::SpawnPane {
                workspace_id,
                role,
                command: None,
                shell: None,
                cols: 80,
                rows: 24,
                env: Default::default(),
            })
            .await,
        )
    }

    pub(super) async fn agent(&mut self, request: Action) -> AgentReply {
        let reply = self.rpc(request).await;
        let Reply::AgentBus(result) = reply else {
            panic!("expected agent bus reply, got {reply:?}");
        };
        result
    }

    pub(super) async fn finish(self) {
        drop(self.client);
        self.shutdown.send(()).unwrap();
        self.task.await.unwrap().unwrap();
        #[cfg(windows)]
        remove_fixture_directory(self.directory.path())
            .await
            .unwrap();
        #[cfg(not(windows))]
        self.directory.close().unwrap();
    }
}

#[cfg(windows)]
async fn remove_fixture_directory(path: &std::path::Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    // Windows can retain a pane's working directory briefly after daemon shutdown.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::remove_dir_all(path) {
            Err(error)
                if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => return result,
        }
    }
}

#[cfg(windows)]
#[tokio::test]
async fn typed_fixture_cleanup_waits_for_windows_handles_to_release() {
    use std::os::windows::fs::OpenOptionsExt;

    let directory = TempDir::new().unwrap();
    let path = directory.path().join("held.txt");
    std::fs::write(&path, "fixture").unwrap();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(file);
    });
    remove_fixture_directory(directory.path()).await.unwrap();
    release.await.unwrap();
    assert!(!directory.path().exists());
}

fn spawned(reply: Reply) -> PaneSummary {
    let Reply::PaneSpawned(pane) = reply else {
        panic!("expected pane, got {reply:?}");
    };
    pane
}

fn workbench(reply: Reply) -> WorkbenchState {
    let Reply::Workbench(state) = reply else {
        panic!("expected workbench, got {reply:?}");
    };
    state
}

#[tokio::test]
async fn typed_inbox_rejects_automated_pins_before_resolving_the_target() {
    let mut daemon =
        TypedFixture::bind(Some("shared-fixture"), None, Some("automation-fixture")).await;
    daemon
        .wire(ClientMessage::Authenticate {
            token: "automation-fixture".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        daemon
            .action(Action::TerminalSetPinned {
                workspace_id: WorkspaceId::new(),
                pane_id: daedalus_proto::PaneId::new(),
                pinned: true,
            })
            .await,
        Err(ProtoError::Unauthorized(_))
    ));
    daemon.finish().await;
}

#[tokio::test]
async fn typed_inbox_shares_pins_until_pane_exit() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_inbox_shares_pins_until_pane_exit");
    let workspace_id = daemon.workspace().await;
    let pane = daemon.spawn(workspace_id, PaneRole::Agent).await;
    assert!(!pane.pinned);
    let pane_id = pane.id;
    let pin = |workspace_id, pane_id, pinned| Action::TerminalSetPinned {
        workspace_id,
        pane_id,
        pinned,
    };
    let unknown = daedalus_proto::PaneId::new();
    assert_eq!(
        daemon.action(pin(workspace_id, unknown, true)).await,
        Err(ProtoError::PaneNotFound(unknown))
    );
    let other_project = daemon.directory.path().join("other");
    std::fs::create_dir(&other_project).unwrap();
    let Reply::WorkspaceCreated(other) = daemon
        .rpc(Action::CreateManualWorkspace {
            root_dir: other_project,
            name: "Other".into(),
        })
        .await
    else {
        panic!("expected second workspace");
    };
    assert_eq!(
        daemon.action(pin(other.id, pane_id, true)).await,
        Err(ProtoError::PaneNotFound(pane_id))
    );
    let before = daemon.events(None).await.cursor;
    let mut second = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();
    super::send_rpc(&mut second, 1, ClientMessage::WatchWorkspaceMembership).await;
    let first = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(daemon.session),
        request: pin(workspace_id, pane_id, true),
    };
    let reply = daemon.call(first.clone()).await.unwrap();
    assert_eq!(daemon.call(first.clone()).await.unwrap(), reply);
    assert!(matches!(
        daemon.rpc(pin(workspace_id, pane_id, true)).await,
        Reply::Ok
    ));
    let page = daemon.events(Some(before)).await;
    assert_eq!(page.cursor, reply.cursor);
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].action, "terminal.set_pinned");
    assert_eq!(page.events[0].workspace_id, Some(workspace_id));

    let event = tokio::time::timeout(
        Duration::from_secs(5),
        super::read_frame::<_, super::ServerMessage>(&mut second),
    )
    .await
    .expect("pin did not trigger a membership refresh")
    .unwrap()
    .unwrap();
    assert_eq!(
        event,
        super::ServerMessage::Event(super::ServerEvent::WorkspaceMembershipChanged)
    );
    let Reply::Workspaces(workspaces) =
        super::send_rpc(&mut second, 2, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace summaries");
    };
    let workspace = workspaces.iter().find(|ws| ws.id == workspace_id).unwrap();
    assert!(workspace.panes[0].pinned);
    let unpin = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(Uuid::new_v4()),
        request: pin(workspace_id, pane_id, false),
    };
    super::send_rpc(
        &mut second,
        3,
        ClientMessage::ExecuteActionV2(Box::new(unpin)),
    )
    .await;
    drop(second);
    assert_eq!(daemon.call(first).await.unwrap(), reply);
    assert!(!daemon.state(workspace_id).await.panes[0].pinned);

    daemon.rpc(pin(workspace_id, pane_id, true)).await;
    daemon
        .rpc(Action::TerminalInput {
            pane_id,
            text: "exit".into(),
            submit: true,
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let state = daemon.state(workspace_id).await;
            let pane = &state.panes[0];
            if matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. }) {
                assert!(!pane.pinned);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("pane did not exit");
    assert_eq!(
        daemon.action(pin(workspace_id, pane_id, true)).await,
        Err(ProtoError::PaneNotFound(pane_id))
    );
    daemon.finish().await;
}

#[tokio::test]
async fn typed_agent_board_coordinates_approval_claim_and_handoff() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let lead = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let worker = daemon.spawn(workspace_id, PaneRole::Agent).await.id;

    for (name, pane) in [("lead", lead), ("worker", worker)] {
        assert!(matches!(
            daemon
                .agent(Action::AgentJoin {
                    workspace_id,
                    name: name.into(),
                    pane,
                    model: None,
                    client: None,
                    deliver_brief: None,
                })
                .await,
            AgentReply::Updated { .. }
        ));
    }
    let AgentReply::Updated {
        sequence: selected, ..
    } = daemon
        .agent(Action::AgentSelectOrchestrator {
            workspace_id,
            name: "lead".into(),
        })
        .await
    else {
        panic!("expected orchestrator selection");
    };
    let AgentReply::Members {
        orchestrator,
        participants,
    } = daemon.agent(Action::AgentList { workspace_id }).await
    else {
        panic!("expected registered members");
    };
    assert_eq!(orchestrator.as_deref(), Some("lead"));
    assert_eq!(
        participants
            .iter()
            .map(|member| (member.name.as_str(), member.pane, member.online))
            .collect::<Vec<_>>(),
        [("lead", lead, true), ("worker", worker, true)]
    );

    let dispatch = |goal: &str| Action::AgentDispatch {
        workspace_id,
        from: "lead".into(),
        to: "worker".into(),
        goal: goal.into(),
        done_when: "Review recorded".into(),
        artifacts: vec!["report.txt".into()],
    };
    let AgentReply::Proposed { task: rejected } = daemon.agent(dispatch("Superseded review")).await
    else {
        panic!("expected dispatch to require approval");
    };
    let AgentReply::Board(board) = daemon.agent(Action::AgentBoard { workspace_id }).await else {
        panic!("expected agent board");
    };
    assert_eq!(board.mode, ApprovalMode::RequireApproval);
    assert_eq!(board.proposals, std::slice::from_ref(&rejected));
    assert!(board.tasks.is_empty());
    let AgentReply::Updated {
        sequence: rejection,
        ..
    } = daemon
        .agent(Action::AgentReject {
            workspace_id,
            task: rejected.id,
        })
        .await
    else {
        panic!("expected proposal rejection");
    };
    let AgentReply::Updated {
        sequence: mode_change,
        ..
    } = daemon
        .agent(Action::AgentSetApprovalMode {
            workspace_id,
            mode: ApprovalMode::AutoStart,
        })
        .await
    else {
        panic!("expected an approval mode change");
    };
    let AgentReply::Dispatched { task } = daemon.agent(dispatch("Review revised report")).await
    else {
        panic!("expected automatic dispatch");
    };
    assert_eq!(task.goal, "Review revised report");
    assert_eq!(task.done_when, "Review recorded");
    assert_eq!(task.artifacts, ["report.txt"]);
    assert!(!task.claimed);
    let AgentReply::Claimed {
        task: Some(claimed),
    } = daemon
        .agent(Action::AgentClaim {
            workspace_id,
            name: "worker".into(),
        })
        .await
    else {
        panic!("expected claimable work");
    };
    assert_eq!(claimed.id, task.id);
    assert!(claimed.claimed);
    let AgentReply::Updated { sequence: sent, .. } = daemon
        .agent(Action::AgentSend {
            workspace_id,
            from: "lead".into(),
            to: "worker".into(),
            text: "Read the revised attachment".into(),
        })
        .await
    else {
        panic!("expected message receipt");
    };
    let AgentReply::Inbox { messages, .. } = daemon
        .agent(Action::AgentPeekInbox {
            workspace_id,
            pane: worker,
        })
        .await
    else {
        panic!("expected unread messages");
    };
    assert_eq!(messages.events.last().unwrap().sequence, sent);
    let AgentReply::Inbox {
        tasks, messages, ..
    } = daemon
        .agent(Action::AgentInbox {
            workspace_id,
            name: "worker".into(),
            after: sent - 1,
        })
        .await
    else {
        panic!("expected worker inbox");
    };
    assert_eq!(tasks, [claimed]);
    let [message] = messages.events.as_slice() else {
        panic!("expected one new message");
    };
    assert_eq!(message.sequence, sent);
    assert_eq!(
        message.kind,
        EventKind::Message {
            from: "lead".into(),
            to: "worker".into(),
            text: "Read the revised attachment".into(),
        }
    );
    let AgentReply::Updated {
        sequence: finished, ..
    } = daemon
        .agent(Action::AgentFinish {
            workspace_id,
            name: "worker".into(),
            task: task.id,
            outcome: Outcome::Completed,
            result: "Review saved to report.txt".into(),
        })
        .await
    else {
        panic!("expected completion receipt");
    };
    let AgentReply::Dispatched { task: follow_up } =
        daemon.agent(dispatch("Unneeded follow-up")).await
    else {
        panic!("expected a second active task");
    };
    let AgentReply::Updated {
        sequence: cancelled,
        ..
    } = daemon
        .agent(Action::AgentCancel {
            workspace_id,
            from: "lead".into(),
            task: follow_up.id,
        })
        .await
    else {
        panic!("expected cancellation receipt");
    };
    let AgentReply::Updated { sequence: left, .. } = daemon
        .agent(Action::AgentLeave {
            workspace_id,
            name: "worker".into(),
        })
        .await
    else {
        panic!("expected worker departure");
    };
    let AgentReply::Board(board) = daemon.agent(Action::AgentBoard { workspace_id }).await else {
        panic!("expected final agent board");
    };
    assert_eq!(board.mode, ApprovalMode::AutoStart);
    assert!(board.proposals.is_empty() && board.tasks.is_empty());
    assert_eq!(board.participants.len(), 1);
    assert_eq!(board.participants[0].pane, lead);

    let AgentReply::Timeline { page } = daemon
        .agent(Action::AgentTimeline {
            workspace_id,
            after: selected - 1,
        })
        .await
    else {
        panic!("expected coordination timeline");
    };
    assert!(!page.gap);
    assert_eq!(page.cursor, left);
    assert!(
        page.events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    for (seq, kind) in [
        (
            selected,
            EventKind::OrchestratorSelected {
                name: "lead".into(),
            },
        ),
        (
            rejection,
            EventKind::TaskRejected {
                task: rejected.id,
                to: "worker".into(),
            },
        ),
        (
            mode_change,
            EventKind::ApprovalModeChanged {
                mode: ApprovalMode::AutoStart,
            },
        ),
        (
            finished,
            EventKind::TaskFinished {
                name: "worker".into(),
                task: task.id,
                outcome: Outcome::Completed,
                result: "Review saved to report.txt".into(),
            },
        ),
        (
            cancelled,
            EventKind::TaskCancelled {
                by: "lead".into(),
                task: follow_up.id,
                to: "worker".into(),
            },
        ),
        (
            left,
            EventKind::ParticipantLeft {
                name: "worker".into(),
            },
        ),
    ] {
        assert!(
            page.events
                .iter()
                .any(|event| event.sequence == seq && event.kind == kind),
            "{kind:?}"
        );
    }
    daemon.finish().await;
}

#[tokio::test]
async fn typed_status_updates_workspace_state_and_incremental_activity() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let pane_id = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    // Establish an explicit baseline before taking the cursor. Otherwise shell
    // startup output can produce a detection event between the status writes.
    assert_eq!(
        daemon
            .rpc(Action::SetAgentStatus {
                pane_id,
                state: AgentState::Thinking,
            })
            .await,
        Reply::Ok
    );
    let Reply::Activity(before) = daemon
        .rpc(Action::ReadActivity {
            workspace_id,
            after: None,
        })
        .await
    else {
        panic!("expected an activity cursor");
    };

    let publish = |source: &str, level, label: &str| Action::PublishStatus {
        workspace_id,
        source: source.into(),
        level,
        label: label.into(),
        detail: Some("Fixture detail".into()),
    };
    assert_eq!(
        daemon
            .rpc(publish("checks", StatusLevel::Warn, "Checks waiting"))
            .await,
        Reply::Ok
    );
    assert_eq!(
        daemon
            .rpc(publish("deploy", StatusLevel::Ok, "Deploy ready"))
            .await,
        Reply::Ok
    );
    let state = daemon.state(workspace_id).await;
    assert!(
        state
            .external_statuses
            .iter()
            .any(|status| status.source == "checks"
                && status.level == StatusLevel::Warn
                && status.label == "Checks waiting"
                && status.detail.as_deref() == Some("Fixture detail"))
    );
    assert_eq!(
        daemon
            .rpc(Action::SetAgentStatus {
                pane_id,
                state: AgentState::WaitingForApproval
            })
            .await,
        Reply::Ok
    );
    assert_eq!(
        daemon
            .rpc(Action::ClearStatus {
                workspace_id,
                source: Some("checks".into())
            })
            .await,
        Reply::Ok
    );

    let state = daemon.state(workspace_id).await;
    assert_eq!(state.external_statuses.len(), 1);
    assert_eq!(state.external_statuses[0].source, "deploy");
    assert!(
        state
            .panes
            .iter()
            .any(|pane| pane.id == pane_id
                && pane.agent_state == Some(AgentState::WaitingForApproval))
    );
    let Reply::Activity(after) = daemon
        .rpc(Action::ReadActivity {
            workspace_id,
            after: Some(before.cursor),
        })
        .await
    else {
        panic!("expected incremental activity");
    };
    assert_eq!(after.workspace_id, workspace_id);
    assert!(!after.gap);
    assert!(after.cursor.seq > before.cursor.seq);
    let kinds: Vec<_> = after
        .entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ActivityKind::External { .. }
            | ActivityKind::Agent { .. }
            | ActivityKind::ExternalCleared => Some(entry.kind.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ActivityKind::External {
                level: StatusLevel::Warn
            },
            ActivityKind::External {
                level: StatusLevel::Ok
            },
            ActivityKind::Agent {
                pane_id,
                state: AgentState::WaitingForApproval
            },
            ActivityKind::ExternalCleared,
        ]
    );
    daemon.finish().await;
}

#[tokio::test]
async fn typed_sharing_resolves_a_linked_conflict_before_applying_or_exporting() {
    let mut daemon = TypedFixture::start().await;
    let shared = daemon.project.join(SHARED_WORKSPACE_FILE);
    std::fs::write(&shared, "version = 1\nname = 'Shared original'\n").unwrap();
    let Reply::WorkspaceCreationPreview(preview) = daemon
        .rpc(Action::PreviewCreation {
            root_dir: daemon.project.clone(),
            source: WorkspaceImportSource::Repo,
            linked: true,
        })
        .await
    else {
        panic!("expected linked creation preview");
    };
    assert_eq!(preview.root_dir, daemon.project);
    assert_eq!(preview.incoming.name, "Shared original");
    assert!(preview.linked);
    assert_eq!(
        daemon.rpc(Action::WorkspaceList {}).await,
        Reply::Workspaces(Vec::new())
    );

    let creation = Action::ApplyCreation { preview };
    std::fs::write(&shared, "version = 1\nname = 'Changed before apply'\n").unwrap();
    assert!(matches!(daemon.action(creation.clone()).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("repo workspace file changed")));
    assert_eq!(
        daemon.rpc(Action::WorkspaceList {}).await,
        Reply::Workspaces(Vec::new())
    );
    std::fs::write(&shared, "version = 1\nname = 'Shared original'\n").unwrap();
    let Reply::WorkbenchCreated(created) = daemon.rpc(creation).await else {
        panic!("expected a linked workspace");
    };
    let workspace_id = created.id;
    assert_eq!(created.name, "Shared original");
    assert_eq!(created.root_dir, daemon.project);
    let repo_status = Action::RepoStatus { workspace_id };
    assert_eq!(
        daemon.rpc(repo_status.clone()).await,
        Reply::WorkspaceRepoStatus(Some(false))
    );
    let settings = Action::GetSettings { workspace_id };
    let initial = workbench(daemon.rpc(settings.clone()).await);
    assert_eq!(initial.document.name, "Shared original");
    assert_eq!(initial.repo_baseline.as_ref(), Some(&initial.document));

    let mut local = initial.document;
    local.name = "Local rename".into();
    local.layout.split_view = true;
    let saved = workbench(
        daemon
            .rpc(Action::UpdateSettings {
                workspace_id,
                revision: initial.revision,
                document: local.clone(),
                scope: None,
            })
            .await,
    );
    assert_eq!(saved.document, local);
    std::fs::write(&shared, "version = 1\nname = 'Upstream rename'\n").unwrap();
    assert_eq!(
        daemon.rpc(repo_status.clone()).await,
        Reply::WorkspaceRepoStatus(Some(true))
    );
    let Reply::WorkspaceImportPreview(preview) = daemon
        .rpc(Action::PreviewImport {
            workspace_id,
            source: WorkspaceImportSource::Repo,
            linked: true,
        })
        .await
    else {
        panic!("expected linked import preview");
    };
    assert_eq!(preview.workspace_id, workspace_id);
    assert_eq!(preview.revision, saved.revision);
    assert_eq!(preview.current, local);
    assert_eq!(preview.incoming.name, "Upstream rename");
    let [conflict] = preview.conflicts.as_slice() else {
        panic!("expected a conflict over the workspace name");
    };
    assert_eq!(conflict.path, "/name");
    let resolutions = BTreeMap::from([(conflict.path.clone(), ConflictChoice::Incoming)]);
    let Reply::WorkspaceImportPreview(resolved) = daemon
        .rpc(Action::ResolveImport {
            workspace_id,
            revision: preview.revision,
            incoming: preview.incoming.clone(),
            linked: true,
            resolutions: resolutions.clone(),
        })
        .await
    else {
        panic!("expected conflict resolution preview");
    };
    assert!(resolved.conflicts.is_empty());
    assert_eq!(resolved.proposed.name, "Upstream rename");
    assert!(resolved.proposed.layout.split_view);
    assert_eq!(workbench(daemon.rpc(settings.clone()).await), saved);
    let applied = workbench(
        daemon
            .rpc(Action::ApplyImport {
                workspace_id,
                revision: preview.revision,
                expected_assignments: preview.current.assignments,
                incoming: preview.incoming.clone(),
                linked: true,
                resolutions,
            })
            .await,
    );
    assert_eq!(applied.revision, saved.revision + 1);
    assert_eq!(applied.document, resolved.proposed);
    assert_eq!(applied.repo_baseline, Some(preview.incoming));
    assert_eq!(workbench(daemon.rpc(settings).await), applied);
    assert_eq!(
        daemon.rpc(repo_status).await,
        Reply::WorkspaceRepoStatus(Some(false))
    );

    let Reply::WorkbenchToml(exported) = daemon.rpc(Action::ExportWorkspace { workspace_id }).await
    else {
        panic!("expected an exported workbench document");
    };
    let Reply::WorkspaceCreationPreview(round_trip) = daemon
        .rpc(Action::PreviewCreation {
            root_dir: daemon.project.clone(),
            source: WorkspaceImportSource::Text(exported),
            linked: false,
        })
        .await
    else {
        panic!("expected the exported document to be importable");
    };
    assert_eq!(round_trip.incoming, applied.document);
    assert!(!round_trip.linked);
    daemon.finish().await;
}

#[tokio::test]
async fn typed_widget_edits_and_template_library_preserve_saved_revisions() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let settings = Action::GetSettings { workspace_id };
    let initial = workbench(daemon.rpc(settings.clone()).await);
    let template = WidgetTemplate {
        id: "ipc-fixture-review".into(),
        name: "Review".into(),
        definition: WidgetDefinition {
            sources: vec![NamedSource {
                id: "report".into(),
                source: WidgetSource::Published {
                    key: "review".into(),
                },
            }],
            ..WidgetDefinition::default()
        },
    };
    let Reply::WorkbenchToml(text) = daemon
        .rpc(Action::EncodeTemplate {
            template: template.clone(),
        })
        .await
    else {
        panic!("expected template TOML");
    };
    assert!(text.contains("kind = \"published\""));
    assert_eq!(
        daemon.rpc(Action::DecodeTemplate { text }).await,
        Reply::WidgetTemplate(template.clone())
    );

    let Reply::WidgetLibrary(library) = daemon.rpc(Action::ListTemplates {}).await else {
        panic!("expected template library");
    };
    assert!(
        library
            .templates
            .iter()
            .all(|existing| existing.id != template.id)
    );
    let mut templates = library.templates;
    templates.push(template.clone());
    let save_template = Action::UpdateTemplates {
        revision: library.revision,
        templates: templates.clone(),
    };
    let Reply::WidgetLibrary(saved_library) = daemon.rpc(save_template.clone()).await else {
        panic!("expected template library save");
    };
    assert_eq!(saved_library.revision, library.revision + 1);
    assert_eq!(saved_library.templates, templates);
    assert_eq!(
        daemon.rpc(Action::ListTemplates {}).await,
        Reply::WidgetLibrary(saved_library.clone())
    );
    assert_eq!(
        daemon.rpc(save_template).await,
        Reply::WidgetLibraryConflict(saved_library)
    );

    let widget = WidgetInstance {
        id: "review-widget".into(),
        name: "Draft review".into(),
        pinned: false,
        template: Some(template.id),
        definition: None,
    };
    let created = workbench(
        daemon
            .rpc(Action::WidgetCreate {
                workspace_id,
                revision: initial.revision,
                widget: widget.clone(),
            })
            .await,
    );
    assert_eq!(created.revision, initial.revision + 1);
    assert_eq!(
        created
            .document
            .widget_definition(&created.document.widgets[0]),
        Some(&template.definition)
    );

    let edited = workbench(
        daemon
            .rpc(Action::WidgetUpdate {
                workspace_id,
                revision: created.revision,
                widget: WidgetInstance {
                    name: "Current review".into(),
                    ..widget.clone()
                },
            })
            .await,
    );
    assert_eq!(edited.revision, created.revision + 1);
    assert_eq!(edited.document.widgets[0].name, "Current review");
    let copied = workbench(
        daemon
            .rpc(Action::WidgetDuplicate {
                workspace_id,
                revision: edited.revision,
                widget_id: widget.id.clone(),
                new_id: "review-copy".into(),
            })
            .await,
    );
    assert_eq!(copied.revision, edited.revision + 1);
    assert_eq!(copied.document.widgets[1].id, "review-copy");
    assert_eq!(
        copied
            .document
            .widget_definition(&copied.document.widgets[1]),
        Some(&template.definition)
    );

    let moved = workbench(
        daemon
            .rpc(Action::WidgetMove {
                workspace_id,
                revision: copied.revision,
                widget_id: "review-copy".into(),
                position: 1,
            })
            .await,
    );
    assert_eq!(moved.revision, copied.revision + 1);
    assert_eq!(moved.document.widgets[0].id, "review-copy");
    assert_eq!(moved.document.widgets[1].id, widget.id);
    let pinned = workbench(
        daemon
            .rpc(Action::WidgetPin {
                workspace_id,
                revision: moved.revision,
                widget_id: "review-copy".into(),
                pinned: true,
            })
            .await,
    );
    assert_eq!(pinned.revision, moved.revision + 1);
    assert!(pinned.document.widgets[0].pinned);
    assert!(!pinned.document.widgets[1].pinned);
    let removed = workbench(
        daemon
            .rpc(Action::WidgetRemove {
                workspace_id,
                revision: pinned.revision,
                widget_id: widget.id,
            })
            .await,
    );
    assert_eq!(removed.revision, pinned.revision + 1);
    assert_eq!(
        removed.document.widgets,
        [pinned.document.widgets[0].clone()]
    );
    assert_eq!(workbench(daemon.rpc(settings).await), removed);
    daemon.finish().await;
}

#[cfg(unix)]
fn shell(script: &str) -> Vec<String> {
    ["/bin/sh", "-c", script]
        .into_iter()
        .map(String::from)
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn typed_widget_refresh_and_actions_use_reviewed_workspace_configuration() {
    use daedalus_proto::workbench::{
        CommandOutput, NamedAction, RefreshPolicy, WidgetAction, WidgetActionResult,
        WorkspaceCommand,
    };

    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let report = daemon.project.join("report.txt");
    std::fs::write(&report, "Initial report\n").unwrap();
    let command = |script| WorkspaceCommand {
        argv: shell(script),
        env: Vec::new(),
        timeout_seconds: Some(3),
    };
    let mut definition = WidgetDefinition {
        sources: vec![NamedSource {
            id: "report".into(),
            source: WidgetSource::Command {
                command: command("cat report.txt"),
                refresh: RefreshPolicy::default(),
                output: CommandOutput::Text { contains: None },
            },
        }],
        actions: vec![
            NamedAction {
                id: "publish".into(),
                label: "Publish report".into(),
                action: WidgetAction::Command {
                    command: command("printf 'Invoked report' > invoked.txt"),
                    run_in_runner: false,
                },
            },
            NamedAction {
                id: "run".into(),
                label: "Run report".into(),
                action: WidgetAction::Command {
                    command: WorkspaceCommand {
                        timeout_seconds: None,
                        ..command("printf 'Activated report\\n'")
                    },
                    run_in_runner: true,
                },
            },
        ],
        ..WidgetDefinition::default()
    };
    definition.display.primary_action = Some("run".into());
    let Reply::WidgetResult(preview) = daemon
        .rpc(Action::WidgetPreview {
            workspace_id,
            name: "Draft report".into(),
            definition: definition.clone(),
        })
        .await
    else {
        panic!("expected evaluated draft preview");
    };
    assert_eq!(preview.label, "Initial report");
    assert_eq!(preview.level, StatusLevel::Ok);
    let before = workbench(daemon.rpc(Action::GetSettings { workspace_id }).await);
    assert!(before.document.widgets.is_empty());

    let widget = "report".to_string();
    let saved = workbench(
        daemon
            .rpc(Action::WidgetCreate {
                workspace_id,
                revision: before.revision,
                widget: WidgetInstance {
                    id: widget.clone(),
                    name: "Report".into(),
                    pinned: false,
                    template: None,
                    definition: Some(definition),
                },
            })
            .await,
    );
    let refresh = Action::WidgetRefresh {
        workspace_id,
        widget: widget.clone(),
    };
    let results = Action::WidgetResults { workspace_id };
    let Reply::WidgetResults(initial) = daemon.rpc(refresh.clone()).await else {
        panic!("expected a refreshed widget");
    };
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].id, widget);
    assert_eq!(initial[0].result.label, "Initial report");
    std::fs::write(report, "Revised report\n").unwrap();
    assert_eq!(
        daemon.rpc(results.clone()).await,
        Reply::WidgetResults(initial)
    );
    let Reply::WidgetResults(refreshed) = daemon.rpc(refresh).await else {
        panic!("expected a new widget result");
    };
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].id, widget);
    assert_eq!(refreshed[0].result.label, "Revised report");
    assert_eq!(refreshed[0].result.level, StatusLevel::Ok);
    assert_eq!(daemon.rpc(results).await, Reply::WidgetResults(refreshed));

    let invoke = |revision| Action::WidgetInvoke {
        workspace_id,
        widget: widget.clone(),
        revision,
        action_id: "publish".into(),
    };
    assert!(matches!(
        daemon.action(invoke(before.revision)).await,
        Err(ProtoError::InvalidRequest(_))
    ));
    assert!(!daemon.project.join("invoked.txt").exists());
    let Reply::WidgetAction(WidgetActionResult::Output(output)) =
        daemon.rpc(invoke(saved.revision)).await
    else {
        panic!("expected invoked command output");
    };
    assert_eq!(output.level, StatusLevel::Ok);
    assert_eq!(
        std::fs::read_to_string(daemon.project.join("invoked.txt")).unwrap(),
        "Invoked report"
    );

    let Reply::WidgetAction(WidgetActionResult::RunnerStarted(pane)) = daemon
        .rpc(Action::WidgetActivate {
            workspace_id,
            widget,
            revision: saved.revision,
            action_id: None,
            cols: 92,
            rows: 28,
        })
        .await
    else {
        panic!("expected the primary widget action to launch a runner");
    };
    assert_eq!(
        (pane.workspace_id, pane.role, pane.cols, pane.rows),
        (workspace_id, PaneRole::Runner, 92, 28)
    );
    daemon.wait_for_text(pane.id, "Activated report").await;
    daemon.finish().await;
}

#[cfg(unix)]
impl TypedFixture {
    async fn wait_for_text(&mut self, pane_id: PaneId, query: &str) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let result = self
                    .rpc(Action::SearchPane {
                        pane_id,
                        query: query.into(),
                        case_sensitive: true,
                    })
                    .await;
                let Reply::SearchMatches {
                    pane_id: observed,
                    matches,
                    ..
                } = result
                else {
                    panic!("expected terminal search, got {result:?}");
                };
                assert_eq!(observed, pane_id);
                if !matches.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("pane {pane_id:?} did not print {query:?}"));
    }
}

#[cfg(windows)]
#[tokio::test]
async fn legacy_spawn_reports_a_windows_grid_limit_before_opening_a_pty() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;

    let result = daemon
        .wire(ClientMessage::SpawnPane {
            workspace_id,
            role: PaneRole::Service,
            command: Some(vec!["daedalus-grid-test-missing-command.exe".into()]),
            shell: None,
            cols: 32768,
            rows: 1,
            env: Default::default(),
        })
        .await;
    assert!(matches!(
        result,
        Err(ProtoError::InvalidRequest(message)) if message.contains("32767")
    ));
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn saved_launch_grids_agree_in_json_preflight_and_framed_ipc() {
    use daedalus_proto::{Assignment, ProjectSetupBaseline};

    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let assignment = Assignment {
        id: "checks".into(),
        name: "Checks".into(),
        role: PaneRole::Runner,
        argv: shell("read -r line"),
    };
    let ActionValue::Setup(saved) = daemon
        .action(Action::SaveAndLaunch {
            workspace_id,
            expected: ProjectSetupBaseline::default(),
            assignments: vec![assignment.clone()],
            launch: Vec::new(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!("expected saved setup");
    };
    assert!(saved.committed);

    for runner in [false, true] {
        for (cols, rows, expected_size) in [
            (120, 400, Some((120, 400))),
            (0, 0, Some((1, 1))),
            (513, 512, None),
        ] {
            let expected = assignment.clone();
            let request = if runner {
                Action::LaunchRunner {
                    workspace_id,
                    expected,
                    cols,
                    rows,
                }
            } else {
                Action::LaunchAssignment {
                    workspace_id,
                    expected,
                    cols,
                    rows,
                }
            };
            let call = ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: Some(daemon.session),
                request,
            };
            let decoded = ActionCall::from_json(&serde_json::to_vec(&call).unwrap());
            if let Some(size) = expected_size {
                assert_eq!(decoded.unwrap(), call);
                let ActionValue::Rpc(reply) = daemon.call(call).await.unwrap().result else {
                    panic!("expected a saved-launch reply");
                };
                let pane = spawned(*reply);
                assert_eq!((pane.cols, pane.rows), size);
            } else {
                assert!(decoded.is_err());
                let cursor = daemon.events(None).await.cursor;
                let pane_count = daemon.state(workspace_id).await.panes.len();
                assert!(matches!(
                    daemon.call(call).await,
                    Err(ProtoError::InvalidRequest(message)) if message.contains("visible cells")
                ));
                assert_eq!(daemon.events(None).await.cursor, cursor);
                assert_eq!(daemon.state(workspace_id).await.panes.len(), pane_count);
            }
        }
    }
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn typed_setup_launches_named_saved_assignments_on_each_request() {
    use daedalus_proto::{Assignment, ProjectSetupBaseline};

    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario =
        Some("typed_workbench::typed_setup_launches_named_saved_assignments_on_each_request");
    let Reply::Pong(capabilities) = daemon.wire(ClientMessage::Ping).await.unwrap() else {
        panic!("expected daemon capabilities");
    };
    assert!(
        capabilities
            .action_v2_ids
            .iter()
            .any(|id| id == "setup.launch_assignment")
    );
    std::fs::write(
        daemon.project.join(".daedalus.toml"),
        "[agent]\npreset = \"shell\"\n",
    )
    .unwrap();
    let workspace_id = daemon.workspace().await;
    let launch = |expected: &Assignment| Action::LaunchAssignment {
        workspace_id,
        expected: expected.clone(),
        cols: 80,
        rows: 24,
    };
    let unreviewed = workbench(daemon.rpc(Action::GetSettings { workspace_id }).await);
    assert_eq!(unreviewed.revision, 0);
    assert!(matches!(
        daemon.action(launch(&unreviewed.document.assignments[0])).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("saved assignment changed")
    ));
    let assignments: Vec<_> = [
        ("assistant", "Coding Agent", PaneRole::Agent),
        ("preview", "Preview service", PaneRole::Service),
        ("checks", "Project checks", PaneRole::Runner),
    ]
    .into_iter()
    .map(|(id, name, role)| Assignment {
        id: id.into(),
        name: name.into(),
        role,
        argv: shell("printf 'Named session started\\n'; read -r line"),
    })
    .collect();
    let ActionValue::Setup(saved) = daemon
        .action(Action::SaveAndLaunch {
            workspace_id,
            expected: ProjectSetupBaseline::default(),
            assignments: assignments.clone(),
            launch: Vec::new(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!("expected saved setup");
    };
    assert!(saved.committed);
    let mut launched = Vec::new();
    for assignment in &assignments {
        let pane = spawned(daemon.rpc(launch(assignment)).await);
        assert_eq!(
            (pane.workspace_id, pane.role),
            (workspace_id, assignment.role)
        );
        assert_eq!(
            serde_json::to_value(&pane).unwrap()["session_name"],
            assignment.name
        );
        daemon.wait_for_text(pane.id, "Named session started").await;
        assert_eq!(pane.assignment_id.as_deref(), Some(assignment.id.as_str()));
        launched.push((pane.id, assignment));
    }

    let repeated = spawned(daemon.rpc(launch(&assignments[1])).await);
    assert_ne!(repeated.id, launched[1].0);
    launched.push((repeated.id, &assignments[1]));
    let ad_hoc = daemon.spawn(workspace_id, PaneRole::Service).await;
    assert!(
        serde_json::to_value(&ad_hoc)
            .unwrap()
            .get("session_name")
            .is_none()
    );

    let mut edited = assignments.clone();
    edited[1].name = "Updated preview service".into();
    let ActionValue::Setup(updated) = daemon
        .action(Action::SaveAndLaunch {
            workspace_id,
            expected: saved.baseline,
            assignments: edited.clone(),
            launch: Vec::new(),
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!("expected updated setup");
    };
    assert!(updated.committed);
    assert!(matches!(
        daemon.action(launch(&assignments[1])).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("saved assignment changed")
    ));
    assert_eq!(
        daemon.state(workspace_id).await.panes.len(),
        launched.len() + 1
    );
    let renamed = spawned(daemon.rpc(launch(&edited[1])).await);
    launched.push((renamed.id, &edited[1]));

    daemon.client = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();
    daemon.session = Uuid::new_v4();
    let refreshed = daemon.state(workspace_id).await;
    for (id, assignment) in launched {
        let pane = refreshed.panes.iter().find(|pane| pane.id == id).unwrap();
        assert_eq!(pane.assignment_id.as_deref(), Some(assignment.id.as_str()));
        assert_eq!(pane.session_name.as_deref(), Some(assignment.name.as_str()));
    }
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn typed_setup_runs_the_installer_and_launches_the_reviewed_runner() {
    use daedalus_proto::{Assignment, ProjectSetupBaseline};

    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario =
        Some("typed_workbench::typed_setup_runs_the_installer_and_launches_the_reviewed_runner");
    let workspace_id = daemon.workspace().await;
    let installed = spawned(
        daemon
            .rpc(Action::Install {
                workspace_id,
                argv: shell("printf 'Installer completed\\n'"),
                cols: 79,
                rows: 22,
            })
            .await,
    );
    assert_eq!(
        (
            installed.workspace_id,
            installed.role,
            installed.cols,
            installed.rows
        ),
        (workspace_id, PaneRole::Runner, 79, 22)
    );
    daemon
        .wait_for_text(installed.id, "Installer completed")
        .await;

    let reviewed = Assignment {
        id: "report".into(),
        name: "Run report".into(),
        role: PaneRole::Runner,
        argv: shell("printf 'Reviewed runner started\\n'; read -r line"),
    };
    let deferred = Assignment {
        id: "check".into(),
        name: "Run checks".into(),
        role: PaneRole::Runner,
        argv: shell("printf 'Deferred checks completed\\n'"),
    };
    let assignments = vec![reviewed.clone(), deferred.clone()];
    let ActionValue::Setup(saved) = daemon
        .action(Action::SaveAndLaunch {
            workspace_id,
            expected: ProjectSetupBaseline::default(),
            assignments: assignments.clone(),
            launch: vec![reviewed.id.clone()],
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap()
    else {
        panic!("expected saved setup");
    };
    assert!(saved.committed);
    assert_eq!(saved.baseline.assignments, Some(assignments));
    let [first] = saved.outcomes.as_slice() else {
        panic!("expected one selected assignment, got {:?}", saved.outcomes);
    };
    assert_eq!(first.assignment_id, reviewed.id);
    assert_eq!(first.error_code, None);
    let first = first.pane.as_ref().expect("saved runner should launch");
    assert_eq!(first.session_name.as_deref(), Some(reviewed.name.as_str()));
    assert_eq!(
        (first.workspace_id, first.role, first.cols, first.rows),
        (workspace_id, PaneRole::Runner, 80, 24)
    );
    assert_ne!(first.id, installed.id);
    daemon
        .wait_for_text(first.id, "Reviewed runner started")
        .await;

    let launch_reviewed = |expected| Action::LaunchReviewed {
        workspace_id,
        expected,
        launch: vec![reviewed.id.clone(), deferred.id.clone()],
        cols: 86,
        rows: 28,
    };
    let ActionValue::Setup(stale) = daemon
        .action(launch_reviewed(ProjectSetupBaseline::default()))
        .await
        .unwrap()
    else {
        panic!("expected a setup reply with the current baseline");
    };
    assert!(!stale.committed);
    assert!(stale.outcomes.is_empty());
    assert_eq!(stale.baseline, saved.baseline);
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 2);

    let ActionValue::Setup(launched) = daemon
        .action(launch_reviewed(stale.baseline))
        .await
        .unwrap()
    else {
        panic!("expected reviewed setup results");
    };
    assert!(launched.committed);
    assert_eq!(launched.baseline, saved.baseline);
    let [retained, pending] = launched.outcomes.as_slice() else {
        panic!(
            "expected two reviewed outcomes, got {:?}",
            launched.outcomes
        );
    };
    assert_eq!(retained.assignment_id, reviewed.id);
    assert_eq!(retained.error_code, None);
    assert_eq!(retained.pane.as_ref().map(|pane| pane.id), Some(first.id));
    assert_eq!(pending.assignment_id, deferred.id);
    assert_eq!(pending.error_code, None);
    let late = pending
        .pane
        .as_ref()
        .expect("deferred runner should launch");
    assert_eq!(late.session_name.as_deref(), Some(deferred.name.as_str()));
    assert_eq!(
        (late.workspace_id, late.role, late.cols, late.rows),
        (workspace_id, PaneRole::Runner, 86, 28)
    );
    daemon
        .wait_for_text(late.id, "Deferred checks completed")
        .await;
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 3);

    let launch = |expected| Action::LaunchRunner {
        workspace_id,
        expected,
        cols: 83,
        rows: 25,
    };
    let stale = Assignment {
        argv: shell("printf 'Wrong command\\n'"),
        ..reviewed.clone()
    };
    assert!(matches!(daemon.action(launch(stale)).await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("saved runner changed")));
    assert_eq!(
        daemon.rpc(Action::ClosePane { pane_id: first.id }).await,
        Reply::Ok
    );
    let legacy = spawned(
        daemon
            .wire(ClientMessage::LaunchRunnerAssignment {
                workspace_id,
                assignment_id: reviewed.id.clone(),
                expected: None,
                cols: 81,
                rows: 24,
            })
            .await
            .unwrap(),
    );
    assert_eq!(legacy.session_name.as_deref(), Some(reviewed.name.as_str()));
    let runner = spawned(daemon.rpc(launch(reviewed)).await);
    assert_eq!(runner.session_name.as_deref(), Some("Run report"));
    assert_eq!(
        (runner.workspace_id, runner.role, runner.cols, runner.rows),
        (workspace_id, PaneRole::Runner, 83, 25)
    );
    assert_ne!(runner.id, first.id);
    daemon
        .wait_for_text(runner.id, "Reviewed runner started")
        .await;
    daemon.finish().await;
}

#[cfg(unix)]
#[tokio::test]
async fn typed_terminal_replaces_the_agent_and_reads_scrollback_after_raw_input() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = daemon.workspace().await;
    let old = daemon.spawn(workspace_id, PaneRole::Agent).await;
    let replacement = spawned(daemon.rpc(Action::ReplaceAgent {
        workspace_id,
        old_pane_id: Some(old.id),
        command: Some(shell(
            "stty -echo; printf 'Ready for bytes\\n'; read -r message; printf 'Received: %s\\n' \"$message\"; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do printf 'Line %s\\n' \"$i\"; done",
        )),
        cols: 80,
        rows: 6,
    }).await);
    assert_ne!(replacement.id, old.id);
    assert_eq!(
        (replacement.workspace_id, replacement.role, replacement.rows),
        (workspace_id, PaneRole::Agent, 6)
    );
    assert!(
        matches!(daemon.action(Action::TerminalSnapshot { pane_id: old.id }).await,
        Err(ProtoError::PaneNotFound(id)) if id == old.id)
    );
    let state = daemon.state(workspace_id).await;
    assert_eq!(
        state.panes.iter().map(|pane| pane.id).collect::<Vec<_>>(),
        [replacement.id]
    );

    let pane_id = replacement.id;
    daemon.wait_for_text(pane_id, "Ready for bytes").await;
    assert_eq!(
        daemon
            .rpc(Action::TerminalBytes {
                pane_id,
                data: b"raw-input-fixture\r".to_vec(),
            })
            .await,
        Reply::Ok
    );
    daemon.wait_for_text(pane_id, "Line 12").await;
    let Reply::ScrollbackRows {
        pane_id: observed,
        total_scrollback,
        rows,
        ..
    } = daemon
        .rpc(Action::TerminalScrollback {
            pane_id,
            offset_from_bottom: 0,
            count: 20,
        })
        .await
    else {
        panic!("expected scrollback rows");
    };
    assert_eq!(observed, pane_id);
    assert!(total_scrollback >= 7);
    let target = rows.iter().find(|row| {
        let text: String = row.cells.iter().map(|cell| cell.text.as_str()).collect();
        text.contains("Received: raw-input-fixture")
    });
    let target = target.expect("raw input is in retained history").abs_row;
    let Reply::Snapshot(snapshot) = daemon.rpc(Action::TerminalSnapshot { pane_id }).await else {
        panic!("expected terminal snapshot");
    };
    let read_at = |abs_row, history_generation| Action::TerminalScrollbackAt {
        pane_id,
        abs_row,
        history_generation,
        count: 4,
    };
    let first_live = snapshot.rows_data.first().unwrap().abs_row;
    let last_historical = rows
        .iter()
        .rev()
        .find(|row| row.abs_row < first_live)
        .unwrap()
        .abs_row;
    let Reply::ScrollbackAt {
        offset_from_bottom: Some(offset),
        rows: retained,
        ..
    } = daemon
        .rpc(Action::TerminalScrollbackAt {
            pane_id,
            abs_row: last_historical,
            history_generation: snapshot.history_generation,
            count: 20,
        })
        .await
    else {
        panic!("expected a retained anchor")
    };
    assert!(offset > 0);
    assert!(retained.iter().any(|row| row.abs_row == last_historical));

    let Reply::ScrollbackAt {
        pane_id: observed,
        history_generation,
        offset_from_bottom,
        rows,
        ..
    } = daemon
        .rpc(read_at(target, snapshot.history_generation))
        .await
    else {
        panic!("expected anchored scrollback");
    };
    assert_eq!(observed, pane_id);
    assert_eq!(history_generation, snapshot.history_generation);
    assert!(offset_from_bottom.is_some_and(|offset| offset > 0));
    assert!(rows.iter().any(|row| row.abs_row == target));
    for action in [
        read_at(target, snapshot.history_generation.wrapping_add(1)),
        read_at(u64::MAX, snapshot.history_generation),
    ] {
        assert!(matches!(
            daemon.rpc(action).await,
            Reply::ScrollbackAt {
                offset_from_bottom: None,
                history_generation,
                rows,
                ..
            } if rows.is_empty() && history_generation == snapshot.history_generation
        ));
    }
    daemon.finish().await;
}

#[path = "typed_workbench/guardrails.rs"]
mod guardrails;

#[path = "typed_workbench/coordination.rs"]
mod coordination;

#[path = "typed_workbench/recovery.rs"]
mod recovery;

#[path = "typed_workbench/terminal_tasks.rs"]
mod terminal_tasks;

#[cfg(unix)]
#[path = "typed_workbench/automation.rs"]
mod automation;
