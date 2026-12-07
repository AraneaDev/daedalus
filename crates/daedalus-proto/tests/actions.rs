use daedalus_proto::actions::{ActionRequest, DefaultAgent, PaneProvisionOptions, catalog};
use daedalus_proto::{PaneId, WorkspaceId};
use serde_json::json;

#[test]
fn catalog_ids_match_serialized_requests_and_have_strict_inputs() {
    let pane_id = PaneId::new();
    let workspace_id = WorkspaceId::new();
    let options = PaneProvisionOptions {
        agent: DefaultAgent::Shell,
        cols: 80,
        rows: 24,
        launch_project_commands: false,
    };
    let requests = [
        ActionRequest::CreateWorkspace {
            name: "Test".into(),
            root_dir: "/tmp".into(),
            options: options.clone(),
        },
        ActionRequest::ProvisionWorkspace {
            workspace_id,
            options,
        },
        ActionRequest::WorkspaceState {
            workspace_id: WorkspaceId::new(),
        },
        ActionRequest::ClosePane { pane_id },
        ActionRequest::TerminalSnapshot { pane_id },
        ActionRequest::TerminalInput {
            pane_id,
            text: "help".into(),
            submit: true,
        },
        ActionRequest::SearchPane {
            pane_id,
            query: "error".into(),
            case_sensitive: false,
        },
    ];
    let entries = catalog();
    assert_eq!(entries.len(), requests.len());
    for request in requests {
        let mut value = serde_json::to_value(&request).unwrap();
        let action = value["action"].as_str().unwrap();
        assert_eq!(request.id(), action);
        let entry = entries.iter().find(|entry| entry.id == action).unwrap();
        assert_eq!(entry.input_schema["additionalProperties"], false);
        assert_eq!(entry.mutates, request.mutates());
        assert_eq!(entry.output_schema["type"], "object");
        assert_eq!(
            serde_json::from_value::<ActionRequest>(value.clone()).unwrap(),
            request
        );
        value["unexpected"] = json!(true);
        assert!(serde_json::from_value::<ActionRequest>(value).is_err());
    }
    assert!(
        serde_json::from_value::<ActionRequest>(
            json!({"action": "terminal.close", "pane_id": "malformed"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ActionRequest>(json!({"action": "terminal.unknown"})).is_err()
    );
}

#[test]
fn named_messagepack_round_trips_actions_with_the_existing_frame_payload() {
    use daedalus_proto::{ClientMessage, Request, ResponsePayload};

    let pane_id = PaneId::new();
    let request = Request {
        id: 5,
        payload: ClientMessage::ExecuteAction(ActionRequest::ClosePane { pane_id }),
    };
    let encoded = rmp_serde::to_vec_named(&request).unwrap();
    assert_eq!(rmp_serde::from_slice::<Request>(&encoded).unwrap(), request);
    let response =
        ResponsePayload::Action(daedalus_proto::actions::ActionResult::PaneClosed { pane_id });
    let encoded = rmp_serde::to_vec_named(&response).unwrap();
    assert_eq!(
        rmp_serde::from_slice::<ResponsePayload>(&encoded).unwrap(),
        response
    );
}

#[test]
fn default_agent_ids_match_serde_and_both_schema_enums() {
    let ids = DefaultAgent::ALL.map(DefaultAgent::id);
    assert_eq!(ids, ["agy", "claude", "codex", "shell"]);
    for agent in DefaultAgent::ALL {
        assert_eq!(serde_json::to_value(agent).unwrap(), agent.id());
        assert_eq!(agent.as_str(), agent.id());
    }
    let v1 = &catalog()[0].input_schema["properties"]["options"]["properties"]["agent"];
    assert_eq!(v1, &json!({"enum": ids}));
    let v2 = daedalus_proto::actions_v2::catalog();
    let v2 = &v2
        .iter()
        .find(|entry| entry.id == "workspace.create_and_provision")
        .unwrap()
        .input_schema["properties"]["request"]["properties"]["options"]["properties"]["agent"];
    assert_eq!(v2, &json!({"enum": ids}));
}

#[test]
fn default_agent_detection_prefers_codex_then_claude_then_agy() {
    assert_eq!(DefaultAgent::detect(|_| false), DefaultAgent::Codex);
    assert_eq!(DefaultAgent::detect(|id| id == "agy"), DefaultAgent::Agy);
    assert_eq!(
        DefaultAgent::detect(|id| id != "codex"),
        DefaultAgent::Claude
    );
}
