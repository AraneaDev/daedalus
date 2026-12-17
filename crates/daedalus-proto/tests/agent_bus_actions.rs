use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_bus::{ApprovalMode, Outcome, Request};
use daedalus_proto::{PaneId, WorkspaceId};
use std::ops::ControlFlow;
use uuid::Uuid;

#[test]
fn standalone_agent_bus_actions_round_trip() {
    let workspace = WorkspaceId::new();
    let pane = PaneId::new();
    let task = Uuid::new_v4();
    let cases = [
        (
            Request::Join {
                name: "lead".into(),
                pane,
                model: Some("opus".into()),
                client: Some("claude".into()),
                deliver_brief: true,
            },
            "agent.join",
            true,
        ),
        (
            Request::Leave {
                name: "worker".into(),
            },
            "agent.leave",
            true,
        ),
        (
            Request::SelectOrchestrator {
                name: "lead".into(),
            },
            "agent.select_orchestrator",
            true,
        ),
        (Request::List, "agent.list", false),
        (Request::Board, "agent.board", false),
        (
            Request::SetApprovalMode {
                mode: ApprovalMode::AutoStart,
            },
            "agent.set_approval_mode",
            true,
        ),
        (
            Request::Dispatch {
                from: "lead".into(),
                to: "worker".into(),
                goal: "Review the change".into(),
                done_when: "Record the decision".into(),
                artifacts: vec!["review.md".into()],
            },
            "agent.dispatch",
            true,
        ),
        (Request::Approve { task }, "agent.approve", true),
        (Request::Reject { task }, "agent.reject", true),
        (
            Request::Claim {
                name: "worker".into(),
            },
            "agent.claim",
            true,
        ),
        (
            Request::Finish {
                name: "worker".into(),
                task,
                outcome: Outcome::Blocked,
                result: "Waiting for feedback".into(),
            },
            "agent.finish",
            true,
        ),
        (
            Request::Cancel {
                from: "lead".into(),
                task,
            },
            "agent.cancel",
            true,
        ),
        (
            Request::Send {
                from: "lead".into(),
                to: "worker".into(),
                text: "Review the notes".into(),
            },
            "agent.send",
            true,
        ),
        (
            Request::Inbox {
                name: "worker".into(),
                after: 34,
            },
            "agent.inbox",
            false,
        ),
        (Request::PeekInbox { pane }, "agent.peek_inbox", false),
        (Request::Timeline { after: 59 }, "agent.timeline", false),
        (
            Request::SetNudges {
                name: "worker".into(),
                enabled: false,
            },
            "agent.set_nudges",
            true,
        ),
        (
            Request::ReadInbox {
                name: "worker".into(),
            },
            "agent.read_inbox",
            true,
        ),
    ];

    for (request, id, mutates) in cases {
        let action = ActionRequest::from_agent_bus(workspace, request.clone());
        assert_eq!(action.id(), id);
        assert_eq!(action.mutates(), mutates, "{id}");

        let mut expected = serde_json::to_value(&request).unwrap();
        let fields = expected.as_object_mut().unwrap();
        fields.remove("kind");
        fields.insert("action".into(), id.into());
        fields.insert(
            "workspace_id".into(),
            serde_json::to_value(workspace).unwrap(),
        );
        assert_eq!(serde_json::to_value(&action).unwrap(), expected, "{id}");
        assert_eq!(
            action.into_agent_bus(),
            ControlFlow::Continue((workspace, request)),
            "{id}"
        );
    }
}

#[test]
fn other_typed_actions_keep_their_original_request() {
    let workspace_id = WorkspaceId::new();
    for action in [
        ActionRequest::AgentPlanGet { workspace_id },
        ActionRequest::AgentDispatchChecked {
            workspace_id,
            from: "lead".into(),
            to: "worker".into(),
            goal: "Review".into(),
            done_when: "Record the decision".into(),
            artifacts: vec!["review.md".into()],
            expected_mode: ApprovalMode::RequireApproval,
        },
        ActionRequest::WorkspaceState { workspace_id },
    ] {
        assert_eq!(action.clone().into_agent_bus(), ControlFlow::Break(action));
    }
}

#[test]
fn a_typed_join_without_the_new_fields_still_parses() {
    let workspace = WorkspaceId::new();
    let pane = PaneId::new();
    let json = serde_json::json!({
        "action": "agent.join",
        "workspace_id": workspace,
        "name": "lead",
        "pane": pane,
    });
    let call = daedalus_proto::actions_v2::ActionCall::from_json(
        serde_json::to_vec(
            &serde_json::json!({"request_id": uuid::Uuid::new_v4(), "request": json}),
        )
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    assert_eq!(
        call.request.into_agent_bus(),
        ControlFlow::Continue((
            workspace,
            Request::Join {
                name: "lead".into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            }
        ))
    );
}

#[test]
fn catalog_accepts_serialized_agent_bus_replies() {
    use daedalus_proto::ResponsePayload;
    use daedalus_proto::actions_v2::{
        ActionReply, ActionValue, EventCursor, catalog, reply_matches_schema,
    };
    use daedalus_proto::agent_bus::{Board, Event, EventKind, EventPage, Participant, Reply};

    let catalog = catalog();
    let check = |action: &str, payload: Reply| {
        let schema = &catalog
            .iter()
            .find(|entry| entry.id == action)
            .unwrap()
            .output_schema;
        let reply = ActionReply {
            result: ActionValue::Rpc(Box::new(ResponsePayload::AgentBus(payload))),
            cursor: EventCursor {
                epoch: Uuid::nil(),
                sequence: 5,
            },
        };
        let mut wire = serde_json::to_value(&reply).unwrap();
        assert!(reply_matches_schema(schema, &wire), "{action}: {wire}");
        assert_eq!(
            serde_json::from_value::<ActionReply>(wire.clone()).unwrap(),
            reply
        );
        wire["result"]["value"]["AgentBus"]["unexpected"] = true.into();
        assert!(!reply_matches_schema(schema, &wire), "{action}");
    };

    let plan = Uuid::new_v4();
    let events = [
        EventKind::PlanTaskReady {
            plan,
            task_id: "1".into(),
            assignee: "dev".into(),
        },
        EventKind::PlanSentBack {
            plan,
            lead: "lead".into(),
        },
        EventKind::PlanTaskReported {
            plan,
            task_id: "1".into(),
            assignee: "dev".into(),
            lead: "lead".into(),
            outcome: Outcome::Completed,
        },
        EventKind::BriefUndelivered {
            name: "dev".into(),
            brief: "Run tests".into(),
        },
        EventKind::Unknown,
    ]
    .into_iter()
    .zip(1..)
    .map(|(kind, sequence)| Event {
        sequence,
        at_ms: 10,
        kind,
    })
    .collect();
    let page = EventPage {
        cursor: 5,
        gap: false,
        events,
    };
    check("agent.timeline", Reply::Timeline { page: page.clone() });

    for populated in [false, true] {
        let participant = Participant {
            name: "dev".into(),
            pane: PaneId::new(),
            online: true,
            client: populated.then(|| "codex".into()),
            model: populated.then(|| "model".into()),
            nudges: !populated,
            last_output_at: populated.then_some(10),
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        };
        check(
            "agent.list",
            Reply::Members {
                orchestrator: None,
                participants: vec![participant.clone()],
            },
        );
        check(
            "agent.board",
            Reply::Board(Board {
                participants: vec![participant],
                recent: page.events.clone(),
                ..Board::default()
            }),
        );
        check(
            "agent.join",
            Reply::Updated {
                sequence: 5,
                joined_as: populated.then(|| "dev".into()),
                brief: populated.then(|| "Run tests".into()),
            },
        );
        check(
            "agent.inbox",
            Reply::Inbox {
                tasks: vec![],
                messages: page.clone(),
                unread: populated.then_some(2),
            },
        );
    }
}
