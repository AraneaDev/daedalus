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
