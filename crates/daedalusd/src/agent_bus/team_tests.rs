use super::*;
use daedalus_proto::agent_bus::{EventKind, Participant};
use daedalus_proto::agent_plan::{Command, PlanStatus, Reply as PlanReply};
use daedalus_proto::agent_team::{AgentClient, Permissions, Team};
use uuid::Uuid;

struct Fixture {
    store: Store,
    workspace: WorkspaceId,
    panes: PaneAvailability,
}

impl Fixture {
    fn new(directory: Option<PathBuf>) -> Self {
        let (lead, builder) = (PaneId::new(), PaneId::new());
        let fixture = Self {
            store: Store::new(directory),
            workspace: WorkspaceId::new(),
            panes: PaneAvailability {
                online: [lead, builder].into(),
                ..Default::default()
            },
        };
        fixture.join("lead", lead);
        fixture.join("builder-1", builder);
        fixture
            .store
            .apply_with(
                fixture.workspace,
                Request::SelectOrchestrator {
                    name: "lead".into(),
                },
                &fixture.panes,
            )
            .unwrap();
        fixture
    }

    fn join(&self, name: &str, pane: PaneId) {
        self.store
            .apply_with(
                self.workspace,
                Request::Join {
                    name: name.into(),
                    pane,
                    model: None,
                    client: None,
                    deliver_brief: false,
                },
                &self.panes,
            )
            .unwrap();
    }

    fn team(&self, op: TeamOp) -> Result<TeamOpReply, ProtoError> {
        self.store.apply_team(self.workspace, op, &self.panes)
    }

    fn begin(&self, extra_agents: u8) {
        self.team(TeamOp::Begin(Team {
            id: Uuid::new_v4(),
            name: "Crew".into(),
            members: vec!["lead".into(), "builder-1".into()],
            extra_agents,
            extra_used: 0,
            started_at_ms: 1,
        }))
        .unwrap();
    }

    fn request_as(&self, from: &str, role: &str, client: &str, model: Option<String>) -> Reply {
        self.try_request(from, role, client, model).unwrap()
    }

    fn try_request(
        &self,
        from: &str,
        role: &str,
        client: &str,
        model: Option<String>,
    ) -> Result<Reply, ProtoError> {
        self.try_request_because(from, role, client, model, "Docs need their own agent.")
    }

    fn try_request_because(
        &self,
        from: &str,
        role: &str,
        client: &str,
        model: Option<String>,
        reason: &str,
    ) -> Result<Reply, ProtoError> {
        self.store.apply_with(
            self.workspace,
            Request::RequestAgent {
                from: from.into(),
                role: role.into(),
                client: client_named(client),
                model,
                reason: reason.into(),
            },
            &self.panes,
        )
    }

    fn board(&self) -> Board {
        let Reply::Board(board) = self
            .store
            .apply_with(self.workspace, Request::Board, &self.panes)
            .unwrap()
        else {
            panic!("expected a board");
        };
        board
    }

    fn kinds(&self) -> Vec<EventKind> {
        let Reply::Timeline { page } = self
            .store
            .apply_with(self.workspace, Request::Timeline { after: 0 }, &self.panes)
            .unwrap()
        else {
            panic!("expected a timeline");
        };
        page.events.into_iter().map(|event| event.kind).collect()
    }

    fn participant(&self, name: &str) -> Participant {
        self.board()
            .participants
            .into_iter()
            .find(|participant| participant.name == name)
            .unwrap()
    }
}

fn client_named(id: &str) -> AgentClient {
    AgentClient::ALL
        .into_iter()
        .find(|client| client.id() == id)
        .unwrap()
}

fn refusal(result: Result<Reply, ProtoError>) -> String {
    match result {
        Err(ProtoError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn refusal_of(result: Result<TeamOpReply, ProtoError>) -> String {
    match result {
        Err(ProtoError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_request_cannot_carry_a_shell_command_or_hidden_text() {
    let fixture = Fixture::new(None);
    fixture.begin(4);
    for model in ["x&calc", "--approve-for-me", "gpt\nrm", "gpt\x1b[2K"] {
        assert_eq!(
            refusal(fixture.try_request("lead", "docs", "codex", Some(model.into()))),
            daedalus_proto::agent_team::MODEL_RULE,
            "{model:?}"
        );
    }
    for reason in ["Docs\x1b[2Kfine", "Docs\rfine", "Docs\nfine"] {
        assert_eq!(
            refusal(fixture.try_request_because("lead", "docs", "claude", None, reason)),
            "A reason is one line of text, without control characters.",
            "{reason:?}"
        );
    }
    assert!(
        refusal(fixture.try_request("lead", "do\x1bcs", "claude", None)).starts_with("The role")
    );
    assert!(fixture.board().agent_requests.is_empty());
    fixture.request_as("lead", "docs", "claude", Some("claude-opus-5-5[1m]".into()));
    assert_eq!(fixture.board().agent_requests.len(), 1);
}

#[test]
fn only_the_orchestrator_of_a_running_team_may_request_within_the_allowance() {
    let fixture = Fixture::new(None);
    assert_eq!(
        refusal(fixture.try_request("lead", "docs", "claude", None)),
        "No team is running, so there is no allowance for extra agents."
    );
    fixture.begin(2);
    assert_eq!(
        refusal(fixture.try_request("builder-1", "docs", "claude", None)),
        "Only the lead (lead) can request agents."
    );
    fixture.request_as("lead", "docs", "claude", None);
    fixture.request_as("lead", "tests", "codex", Some("gpt-6.2-sol".into()));
    let board = fixture.board();
    assert_eq!(board.agent_requests.len(), 2);
    assert_eq!(board.agent_requests[1].client, AgentClient::Codex);
    assert_eq!(
        fixture
            .kinds()
            .iter()
            .filter(|kind| matches!(kind, EventKind::AgentRequested { .. }))
            .count(),
        2
    );
    assert_eq!(
        refusal(fixture.try_request("lead", "more", "claude", None)),
        "This team may request 2 extra agents and 2 are started or waiting. Ask the person instead."
    );
    // Declining one frees a place.
    fixture
        .team(TeamOp::Decline {
            request: board.agent_requests[0].id,
            reason: None,
        })
        .unwrap();
    fixture.request_as("lead", "more", "claude", None);
    assert_eq!(fixture.board().agent_requests.len(), 2);
    // Anything but a known client, a plain role and a short model is refused.
    fixture.team(TeamOp::End).unwrap();
    fixture.begin(4);
    // A client outside the three is refused on the wire, before it reaches the board.
    assert!(serde_json::from_str::<AgentClient>("\"shell\"").is_err());
    assert_eq!(
        refusal(fixture.try_request("lead", "do\ncs", "claude", None)),
        "The role \"do\ncs\" may only use letters, digits, spaces, dots, dashes and underscores."
    );
    assert_eq!(
        refusal(fixture.try_request("lead", "", "claude", None)),
        "A role needs 1 to 32 characters."
    );
    assert_eq!(
        refusal(fixture.try_request("lead", "docs", "claude", Some("m".repeat(65)))),
        "A model name has at most 64 characters."
    );
}

#[test]
fn starting_a_request_uses_a_slot_and_messages_the_lead() {
    let fixture = Fixture::new(None);
    fixture.begin(2);
    fixture.request_as("lead", "docs", "claude", None);
    let request = fixture.board().agent_requests[0].id;
    assert!(matches!(
        fixture.team(TeamOp::Request(request)),
        Ok(TeamOpReply::Request(found)) if found.role == "docs"
    ));
    fixture
        .team(TeamOp::RequestStarted {
            request,
            name: "docs".into(),
        })
        .unwrap();
    let board = fixture.board();
    assert_eq!(board.team.unwrap().extra_used, 1);
    assert!(board.agent_requests.is_empty());
    assert_eq!(
        refusal_of(fixture.team(TeamOp::Request(request))),
        "That request is no longer waiting."
    );
    let kinds = fixture.kinds();
    let [.., started, message] = kinds.as_slice() else {
        panic!("expected events");
    };
    assert_eq!(
        started,
        &EventKind::AgentRequestStarted {
            request,
            name: "docs".into()
        }
    );
    assert_eq!(
        message,
        &EventKind::Message {
            from: "the person".into(),
            to: "lead".into(),
            text: "Started docs for your request.".into()
        }
    );
}

#[test]
fn declining_a_request_messages_the_lead_with_the_reason() {
    let fixture = Fixture::new(None);
    fixture.begin(2);
    for (reason, text) in [
        (
            Some("Not now."),
            "Your request for docs was declined. Reason: Not now.",
        ),
        (None, "Your request for docs was declined."),
    ] {
        fixture.request_as("lead", "docs", "claude", None);
        let request = fixture.board().agent_requests[0].id;
        fixture
            .team(TeamOp::Decline {
                request,
                reason: reason.map(str::to_owned),
            })
            .unwrap();
        let kinds = fixture.kinds();
        let [.., declined, message] = kinds.as_slice() else {
            panic!("expected events");
        };
        assert_eq!(
            declined,
            &EventKind::AgentRequestDeclined {
                request,
                role: "docs".into()
            }
        );
        assert_eq!(
            message,
            &EventKind::Message {
                from: "the person".into(),
                to: "lead".into(),
                text: text.into()
            }
        );
    }
    let board = fixture.board();
    assert_eq!(board.team.unwrap().extra_used, 0);
    assert!(board.agent_requests.is_empty());
}

#[test]
fn an_agent_added_while_a_plan_runs_joins_its_team() {
    let fixture = Fixture::new(None);
    fixture.begin(2);
    let plan_id = Uuid::new_v4();
    let create = Command::Create {
        plan_id,
        goal: "Ship it".into(),
        lead: "lead".into(),
        team: vec!["builder-1".into()],
    };
    fixture
        .store
        .apply_plan(
            fixture.workspace,
            Some((create, daedalus_proto::actions::ActionOrigin::DaemonRpc)),
            &fixture.panes.online,
            &HashSet::new(),
        )
        .unwrap();
    let docs = PaneId::new();
    let mut panes = PaneAvailability {
        online: fixture.panes.online.clone(),
        ..Default::default()
    };
    panes.online.insert(docs);
    fixture
        .store
        .apply_with(
            fixture.workspace,
            Request::Join {
                name: "docs".into(),
                pane: docs,
                model: None,
                client: None,
                deliver_brief: false,
            },
            &panes,
        )
        .unwrap();
    fixture
        .store
        .apply_team(
            fixture.workspace,
            TeamOp::Joined {
                name: "docs".into(),
                role: "Docs".into(),
                permissions: Permissions::AutoApprove,
                branch: Some("team/docs".into()),
            },
            &panes,
        )
        .unwrap();
    let (PlanReply { board, .. }, _) = fixture
        .store
        .apply_plan(fixture.workspace, None, &panes.online, &HashSet::new())
        .unwrap();
    let plan = board.active.unwrap();
    assert_eq!(plan.status, PlanStatus::WaitingForPlan);
    assert_eq!(plan.team, ["builder-1", "docs"]);
    let board = fixture.board();
    assert_eq!(board.team.unwrap().members, ["lead", "builder-1", "docs"]);
    let docs = board
        .participants
        .into_iter()
        .find(|participant| participant.name == "docs")
        .unwrap();
    assert_eq!(docs.role.as_deref(), Some("Docs"));
    assert!(docs.auto_approve);
    assert_eq!(docs.branch.as_deref(), Some("team/docs"));
}

#[test]
fn ending_the_team_drops_pending_requests_and_survives_a_reload() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(Some(directory.path().to_owned()));
    fixture.begin(2);
    fixture
        .team(TeamOp::Joined {
            name: "builder-1".into(),
            role: "Builder".into(),
            permissions: Permissions::ClientDefault,
            branch: None,
        })
        .unwrap();
    fixture.request_as("lead", "docs", "claude", None);
    let reloaded = Store::new(Some(directory.path().to_owned()));
    let Reply::Board(board) = reloaded
        .apply_with(fixture.workspace, Request::Board, &fixture.panes)
        .unwrap()
    else {
        panic!("expected a board");
    };
    assert_eq!(board.team.unwrap().name, "Crew");
    assert_eq!(board.agent_requests.len(), 1);
    assert_eq!(
        board
            .participants
            .iter()
            .find(|participant| participant.name == "builder-1")
            .unwrap()
            .role
            .as_deref(),
        Some("Builder")
    );
    assert!(matches!(
        reloaded.apply_team(fixture.workspace, TeamOp::End, &fixture.panes),
        Ok(TeamOpReply::Ended(Some(team))) if team.name == "Crew"
    ));
    let Reply::Board(board) = reloaded
        .apply_with(fixture.workspace, Request::Board, &fixture.panes)
        .unwrap()
    else {
        panic!("expected a board");
    };
    assert!(board.team.is_none() && board.agent_requests.is_empty());
    assert!(matches!(
        reloaded.apply_team(fixture.workspace, TeamOp::End, &fixture.panes),
        Ok(TeamOpReply::Ended(None))
    ));
    // The end itself was written: a second reload still has no team and no requests.
    let again = Store::new(Some(directory.path().to_owned()));
    let Reply::Board(board) = again
        .apply_with(fixture.workspace, Request::Board, &fixture.panes)
        .unwrap()
    else {
        panic!("expected a board");
    };
    assert!(board.team.is_none() && board.agent_requests.is_empty());
    assert!(matches!(
        again.apply_team(fixture.workspace, TeamOp::End, &fixture.panes),
        Ok(TeamOpReply::Ended(None))
    ));
}

#[test]
fn a_team_cannot_begin_twice_and_a_leaving_member_leaves_the_team() {
    let fixture = Fixture::new(None);
    fixture.begin(2);
    assert_eq!(
        refusal_of(fixture.team(TeamOp::Begin(fixture.board().team.unwrap()))),
        "A team is already running in this workspace."
    );
    fixture
        .store
        .apply_with(
            fixture.workspace,
            Request::Leave {
                name: "builder-1".into(),
            },
            &fixture.panes,
        )
        .unwrap();
    assert_eq!(fixture.board().team.unwrap().members, ["lead"]);
    assert_eq!(fixture.participant("lead").role, None);
}

#[test]
fn a_started_request_keeps_its_slot_so_the_next_one_past_the_allowance_is_refused() {
    let fixture = Fixture::new(None);
    fixture.begin(1);
    fixture.request_as("lead", "docs", "claude", None);
    let request = fixture.board().agent_requests[0].id;
    fixture
        .team(TeamOp::RequestStarted {
            request,
            name: "docs".into(),
        })
        .unwrap();
    assert_eq!(
        refusal(fixture.try_request("lead", "tests", "claude", None)),
        "This team may request 1 extra agent and 1 is started or waiting. Ask the person instead."
    );
}

#[test]
fn a_team_with_no_allowance_sends_the_lead_to_the_person() {
    let fixture = Fixture::new(None);
    fixture.begin(0);
    assert_eq!(
        refusal(fixture.try_request("lead", "docs", "claude", None)),
        "This team has no allowance for extra agents. Ask the person instead."
    );
}

#[test]
fn a_decision_goes_to_the_current_lead_and_to_the_requester_only_without_one() {
    let fixture = Fixture::new(None);
    fixture.begin(3);
    fixture.request_as("lead", "docs", "claude", None);
    fixture.request_as("lead", "tests", "claude", None);
    let requests: Vec<Uuid> = fixture
        .board()
        .agent_requests
        .iter()
        .map(|request| request.id)
        .collect();
    // The lead role moves on before the person answers.
    fixture
        .store
        .apply_with(
            fixture.workspace,
            Request::SelectOrchestrator {
                name: "builder-1".into(),
            },
            &fixture.panes,
        )
        .unwrap();
    fixture
        .team(TeamOp::Decline {
            request: requests[0],
            reason: None,
        })
        .unwrap();
    assert!(matches!(
        fixture.kinds().last(),
        Some(EventKind::Message { to, .. }) if to == "builder-1"
    ));
    // With no lead on the board, the requester hears it.
    fixture
        .store
        .apply_with(
            fixture.workspace,
            Request::Leave {
                name: "builder-1".into(),
            },
            &fixture.panes,
        )
        .unwrap();
    fixture
        .team(TeamOp::Decline {
            request: requests[1],
            reason: None,
        })
        .unwrap();
    assert!(matches!(
        fixture.kinds().last(),
        Some(EventKind::Message { to, .. }) if to == "lead"
    ));
}
