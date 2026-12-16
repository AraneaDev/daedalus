use daedalus_proto::actions_v2::{ActionCall, ActionRequest, EventCursor, action_ids};
use daedalus_proto::{ClientMessage, Request};
use serde_json::json;
use uuid::Uuid;

#[test]
fn v2_calls_round_trip_over_named_messagepack() {
    let request_id = Uuid::new_v4();
    let pane_id = Uuid::new_v4();
    let session_id = Uuid::new_v4();
    let input = json!({
        "request_id": request_id, "session_id": session_id,
        "request": {"action": "terminal.resize", "pane_id": pane_id, "cols": 80, "rows": 24}
    });
    let call: ActionCall = serde_json::from_value(input.clone()).unwrap();
    let request = Request {
        id: 7,
        payload: ClientMessage::ExecuteActionV2(Box::new(call)),
    };
    let encoded = rmp_serde::to_vec_named(&request).unwrap();
    assert_eq!(rmp_serde::from_slice::<Request>(&encoded).unwrap(), request);
    let ClientMessage::ExecuteActionV2(call) = request.payload else {
        unreachable!()
    };
    assert_eq!(serde_json::to_value(call).unwrap(), input);
}

#[test]
fn catalog_and_json_decoder_enforce_typed_terminal_dimensions() {
    let catalog = daedalus_proto::actions_v2::catalog();
    let properties = |id: &str| {
        &catalog
            .iter()
            .find(|entry| entry.id == id)
            .unwrap()
            .input_schema["properties"]["request"]["properties"]
    };
    for action in [
        "setup.save_and_launch",
        "setup.launch_reviewed",
        "setup.install",
        "terminal.spawn",
        "terminal.new_shell",
        "recovery.group",
        "recovery.open",
        "terminal.replace_agent",
        "terminal.resize",
        "widget.activate",
    ] {
        for (field, maximum) in [("cols", 320), ("rows", 120)] {
            assert_eq!(properties(action)[field]["minimum"], 1, "{action}.{field}");
            assert_eq!(
                properties(action)[field]["maximum"],
                maximum,
                "{action}.{field}"
            );
        }
    }
    let mut call = json!({
        "request_id": Uuid::new_v4(),
        "request": {"action": "terminal.resize", "pane_id": Uuid::new_v4(), "cols": 1, "rows": 1}
    });
    for (cols, rows, valid) in [
        (1, 1, true),
        (320, 120, true),
        (0, 120, false),
        (320, 0, false),
        (321, 120, false),
        (320, 121, false),
    ] {
        call["request"]["cols"] = json!(cols);
        call["request"]["rows"] = json!(rows);
        assert_eq!(
            ActionCall::from_json(call.to_string().as_bytes()).is_ok(),
            valid,
            "{cols} × {rows}"
        );
    }
}

#[test]
fn saved_launch_json_accepts_terminal_grids_within_the_cell_budget() {
    for action in ["setup.launch_assignment", "setup.launch_runner"] {
        let mut call = json!({
            "request_id": Uuid::new_v4(),
            "request": {
                "action": action,
                "workspace_id": Uuid::new_v4(),
                "expected": {"id": "checks", "name": "Checks", "role": "runner", "argv": ["make"]}
            }
        });
        for (cols, rows, valid) in [
            (120, 400, true),
            (512, 512, true),
            (u16::MAX, 0, true),
            (0, 0, true),
            (513, 512, false),
            (u16::MAX, u16::MAX, false),
        ] {
            call["request"]["cols"] = json!(cols);
            call["request"]["rows"] = json!(rows);
            assert_eq!(
                ActionCall::from_json(&serde_json::to_vec(&call).unwrap()).is_ok(),
                valid,
                "{action} at {cols} × {rows}"
            );
        }
    }
}

#[test]
fn v2_does_not_remove_v1_actions_and_rejects_unknown_fields() {
    let ids = action_ids();
    for entry in daedalus_proto::actions::catalog() {
        assert!(ids.contains(&entry.id.as_str()));
    }
    assert!(serde_json::from_value::<ActionRequest>(json!({
        "action": "terminal.resize", "pane_id": Uuid::new_v4(), "cols": 80, "rows": 24, "force": true
    })).is_err());
    assert!(
        serde_json::from_value::<EventCursor>(json!({
            "epoch": Uuid::new_v4(), "sequence": 0, "ignored": true
        }))
        .is_err()
    );
}

#[test]
fn v2_json_rejects_extra_fields_inside_reviewed_setup() {
    let baseline = json!({
        "request_id": Uuid::new_v4(),
        "request": {
            "action": "setup.save_and_launch",
            "workspace_id": Uuid::new_v4(),
            "expected": {"assignments": null},
            "assignments": [{"id": "runner", "name": "Tests", "role": "runner", "argv": ["cargo", "test"]}],
            "launch": [],
            "cols": 80,
            "rows": 24
        }
    });
    assert!(ActionCall::from_json(baseline.to_string().as_bytes()).is_ok());
    let mut typo = baseline;
    typo["request"]["assignments"][0]["arguments"] = json!(["wrong"]);
    assert!(ActionCall::from_json(typo.to_string().as_bytes()).is_err());
}

#[test]
fn widget_action_schema_validates_nested_variants_and_expected_revision() {
    let mut request = json!({
        "request_id": Uuid::new_v4(),
        "request": {
            "action": "widget.create",
            "workspace_id": Uuid::new_v4(),
            "revision": 3,
            "widget": {
                "id": "build", "name": "Build", "pinned": true,
                "definition": {"sources": [{"id": "local", "kind": "git"}]}
            }
        }
    });
    assert!(ActionCall::from_json(request.to_string().as_bytes()).is_ok());
    request["request"]["widget"]["definition"]["sources"][0]["port"] = json!(4000);
    assert!(ActionCall::from_json(request.to_string().as_bytes()).is_err());
    request["request"]["widget"]["definition"]["sources"][0]
        .as_object_mut()
        .unwrap()
        .remove("port");
    request["request"]
        .as_object_mut()
        .unwrap()
        .remove("revision");
    assert!(ActionCall::from_json(request.to_string().as_bytes()).is_err());
}

#[test]
fn client_local_actions_require_an_explicit_target_and_request_id() {
    use daedalus_proto::actions_v2::ActionCall;
    use serde_json::json;
    let id = uuid::Uuid::new_v4();
    let mut call = json!({
        "session_id": id,
        "request_id": id,
        "request": {"action": "clipboard.read_text"}
    });
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_ok());
    call["session_id"] = serde_json::Value::Null;
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
    call["session_id"] = json!(id);
    call["request_id"] = json!(uuid::Uuid::nil());
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
}

#[test]
fn pane_view_requires_a_session_request_and_revision() {
    use daedalus_proto::actions_v2::ActionCall;
    use serde_json::json;
    use uuid::Uuid;
    let call = json!({
        "session_id": Uuid::new_v4(),
        "request_id": Uuid::new_v4(),
        "request": {"action":"pane.view", "workspace_id":Uuid::new_v4(), "pane_id":Uuid::new_v4(), "revision":7}
    });
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_ok());
    for property in ["/session_id", "/request_id", "/request/revision"] {
        let mut invalid = call.clone();
        *invalid.pointer_mut(property).unwrap() = serde_json::Value::Null;
        assert!(ActionCall::from_json(invalid.to_string().as_bytes()).is_err());
    }
}

#[test]
fn plan_actions_use_strict_command_shapes_and_an_additive_reply() {
    use daedalus_proto::actions_v2::{ActionCall, catalog};
    use serde_json::json;

    let request = json!({
        "request_id": "c0062956-805f-4d4f-85cf-6d65370ef15c",
        "request": {
            "action": "agent.plan.apply",
            "workspace_id": "128a2856-301d-4985-89af-fc50260b8ab4",
            "command": {
                "kind": "propose",
                "plan_id": "b2dfaf98-e5be-4fc3-960d-ca259f53d8ab",
                "base_revision": 0,
                "lead": "lead",
                "tasks": [{
                    "id": "build",
                    "assignee": "builder",
                    "goal": "Implement the patch",
                    "done_when": "Tests pass",
                    "dependencies": [],
                    "access": "write",
                    "expected_outputs": ["commit"]
                }]
            }
        }
    });
    let parsed = ActionCall::from_json(&serde_json::to_vec(&request).unwrap()).unwrap();
    assert!(parsed.request.mutates());
    let mut invalid = request;
    invalid["request"]["command"]["tasks"][0]["extra"] = json!("unexpected");
    assert!(ActionCall::from_json(&serde_json::to_vec(&invalid).unwrap()).is_err());
    let catalog = catalog();
    let find = |id| catalog.iter().find(|entry| entry.id == id).unwrap();
    assert!(!find("agent.plan.get").mutates);
    assert!(
        find("agent.plan.apply")
            .output_schema
            .to_string()
            .contains("AgentPlan")
    );
    assert!(
        find("agent.board")
            .output_schema
            .to_string()
            .contains("AgentBus")
    );
}

#[test]
fn workspace_stop_and_start_are_mutating_actions_with_ok_and_provisioned_replies() {
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions};
    let workspace_id = Uuid::new_v4();
    let parse = |request: serde_json::Value| {
        ActionCall::from_json(
            json!({"request_id": Uuid::new_v4(), "session_id": null, "request": request})
                .to_string()
                .as_bytes(),
        )
    };
    let stop = parse(json!({"action": "workspace.stop", "workspace_id": workspace_id})).unwrap();
    assert_eq!(
        stop.request,
        ActionRequest::StopWorkspace {
            workspace_id: daedalus_proto::WorkspaceId(workspace_id)
        }
    );
    assert!(stop.request.mutates());
    let options =
        json!({"agent": "shell", "cols": 80, "rows": 24, "launch_project_commands": true});
    let start = parse(
        json!({"action": "workspace.start", "workspace_id": workspace_id, "options": options}),
    )
    .unwrap();
    assert_eq!(
        start.request,
        ActionRequest::StartWorkspace {
            workspace_id: daedalus_proto::WorkspaceId(workspace_id),
            options: PaneProvisionOptions {
                agent: DefaultAgent::Shell,
                cols: 80,
                rows: 24,
                launch_project_commands: true,
            },
        }
    );
    assert!(start.request.mutates());
    assert!(parse(json!({"action": "workspace.start", "workspace_id": workspace_id})).is_err());

    let catalog = daedalus_proto::actions_v2::catalog();
    let reply = |id: &str| {
        catalog
            .iter()
            .find(|entry| entry.id == id)
            .unwrap()
            .output_schema["properties"]["result"]
            .clone()
    };
    assert_eq!(
        reply("workspace.stop")["properties"]["value"],
        json!({"const": "Ok"})
    );
    assert_eq!(reply("workspace.start"), reply("workspace.provision"));
}

#[test]
fn project_order_action_is_a_mutating_workspace_action_with_an_ok_reply() {
    let call = ActionCall::from_json(
        json!({
            "request_id": Uuid::new_v4(),
            "session_id": null,
            "request": {"action": "workspace.set_project_order", "repositories": ["/src/b", "/src/a"]}
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        call.request,
        ActionRequest::SetProjectOrder {
            repositories: vec!["/src/b".into(), "/src/a".into()],
        }
    );
    assert!(call.request.mutates());
    let catalog = daedalus_proto::actions_v2::catalog();
    let entry = catalog
        .iter()
        .find(|entry| entry.id == "workspace.set_project_order")
        .unwrap();
    assert_eq!(
        entry.output_schema["properties"]["result"]["properties"]["value"],
        json!({"const": "Ok"})
    );
    let missing = json!({"request_id": null, "session_id": null, "request": {"action": "workspace.set_project_order"}});
    assert!(ActionCall::from_json(missing.to_string().as_bytes()).is_err());
}

#[test]
fn recovery_requires_an_explicit_choice_and_never_accepts_session_or_command_overrides() {
    let mut call = json!({
        "request_id": Uuid::new_v4(),
        "request": {"action":"recovery.open", "workspace_id": Uuid::new_v4(),
            "pane_id": Uuid::new_v4(), "cols":80, "rows":24}
    });
    let accepted =
        |value: &serde_json::Value| ActionCall::from_json(value.to_string().as_bytes()).is_ok();
    assert!(!accepted(&call));
    for resume in [true, false] {
        call["request"]["resume"] = json!(resume);
        assert!(accepted(&call));
        for key in [
            "session_id",
            "provider",
            "token",
            "history",
            "command",
            "argv",
            "cwd",
            "env",
        ] {
            let mut invalid = call.clone();
            invalid["request"][key] = json!("override");
            assert!(!accepted(&invalid));
        }
    }
    call["request_id"] = json!(null);
    assert!(!accepted(&call));
}

#[test]
fn task_tabs_share_structure_without_accepting_viewer_state() {
    let mut call = json!({
        "request_id": Uuid::new_v4(),
        "request": {"action":"terminal.save_tasks", "workspace_id": Uuid::new_v4(),
            "tasks":{"revision":0,"parked":[],"names":{},"tabs":[{
                "id":Uuid::new_v4(),"name":"Review","panes":[Uuid::new_v4()],"vertical":true,"ratio":50
            }]}}
    });
    let accepted =
        |value: &serde_json::Value| ActionCall::from_json(value.to_string().as_bytes()).is_ok();
    assert!(accepted(&call));
    for field in ["focus", "zoom", "selected"] {
        let mut invalid = call.clone();
        invalid["request"]["tasks"][field] = json!(true);
        assert!(!accepted(&invalid));
    }
    for ratio in [14, 86] {
        call["request"]["tasks"]["tabs"][0]["ratio"] = json!(ratio);
        assert!(!accepted(&call));
    }
}

#[test]
fn image_paste_rejects_oversized_input_and_redacts_contents_from_debug() {
    let mut call = json!({
        "request_id": Uuid::new_v4(),
        "request": {"action":"terminal.paste_image", "workspace_id": Uuid::new_v4(),
            "pane_id":Uuid::new_v4(),"png":"sensitive-contents"}
    });
    let decoded = ActionCall::from_json(call.to_string().as_bytes()).unwrap();
    assert!(!format!("{:?}", decoded.request).contains("sensitive-contents"));
    call["request"]["png"] = json!("a".repeat(1_048_576_usize.div_ceil(3) * 4 + 1));
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
}

#[test]
fn phase_01_files_schema_requires_explicit_pane_and_typed_replies() {
    use daedalus_proto::actions_v2::{catalog, reply_matches_schema};
    let catalog = catalog();
    for (action, relative, result) in [
        (
            "files.list",
            json!(null),
            json!({"type":"files", "value":{
            "relative":"src","fallback":false, "next_offset":null,
            "entries":[{"name":"lib.rs","kind":"file","size":33}]}}),
        ),
        (
            "files.preview",
            json!("src/lib.rs"),
            json!({"type":"file_preview", "value":{
            "text":null, "truncated":false, "size":33}}),
        ),
    ] {
        let mut call = json!({"request":{"action":action,"workspace_id":Uuid::new_v4(),
            "pane_id":Uuid::new_v4(),"relative":relative}});
        if action == "files.list" {
            call["request"]["offset"] = json!(0);
        }
        let decoded = ActionCall::from_json(call.to_string().as_bytes()).unwrap();
        assert!(!decoded.request.mutates());
        call["request"]["pane_id"] = json!(null);
        assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
        let schema = &catalog
            .iter()
            .find(|entry| entry.id == action)
            .unwrap()
            .output_schema;
        let mut reply = json!({"result":result,"cursor":{"epoch":Uuid::new_v4(),"sequence":0}});
        assert!(reply_matches_schema(schema, &reply));
        reply["result"]["value"] = json!({"text":"missing fields"});
        assert!(!reply_matches_schema(schema, &reply));
    }
}

#[test]
fn phase_02_changes_schema() {
    use daedalus_proto::actions_v2::{catalog, reply_matches_schema};
    let catalog = catalog();
    let mut request =
        json!({"action":"changes.list", "workspace_id":Uuid::new_v4(), "pane_id":Uuid::new_v4()});
    for (action, result) in [
        (
            "changes.list",
            json!({"type":"changes","value":{"relative":"nested","branch":"main","head":null,"revision":"abc",
        "entries":[{"conflicted":false,"path":"file","old_path":null,"index":"A","worktree":" ","staged":{"added":1,"deleted":0},"unstaged":null}]}}),
        ),
        (
            "changes.diff",
            json!({"type":"file_preview","value":{"text":"patch","size":5,"truncated":false}}),
        ),
    ] {
        request["action"] = json!(action);
        if action == "changes.diff" {
            request["revision"] = json!("abc");
            request["path"] = json!("file");
            request["section"] = json!("staged");
        }
        let mut call = json!({"request":request});
        assert!(
            !ActionCall::from_json(call.to_string().as_bytes())
                .unwrap()
                .request
                .mutates()
        );
        call["request"]["pane_id"] = json!(null);
        assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
        let schema = &catalog
            .iter()
            .find(|entry| entry.id == action)
            .unwrap()
            .output_schema;
        let mut reply = json!({"result":result,"cursor":{"epoch":Uuid::new_v4(),"sequence":0}});
        assert!(reply_matches_schema(schema, &reply));
        reply["result"]["value"] = json!({});
        assert!(!reply_matches_schema(schema, &reply));
    }
    request["section"] = json!("everything");
    assert!(ActionCall::from_json(json!({"request":request}).to_string().as_bytes()).is_err());
}

#[test]
fn phase_03_commit_schema() {
    use daedalus_proto::actions_v2::{catalog, reply_matches_schema};
    let mut call = json!({"request_id":Uuid::new_v4(),"session_id":Uuid::new_v4(),"request":{"action":"changes.commit_all","workspace_id":Uuid::new_v4(),"pane_id":Uuid::new_v4(),"revision":"abc","message":"reviewed","confirmed":true}});
    assert!(
        ActionCall::from_json(call.to_string().as_bytes())
            .unwrap()
            .request
            .mutates()
    );
    call["request"].as_object_mut().unwrap().remove("confirmed");
    assert!(ActionCall::from_json(call.to_string().as_bytes()).is_err());
    let schema = catalog()
        .into_iter()
        .find(|a| a.id == "changes.commit_all")
        .unwrap()
        .output_schema;
    let reply = json!({"result":{"type":"committed","value":"abc"},"cursor":{"epoch":Uuid::new_v4(),"sequence":0}});
    assert!(reply_matches_schema(&schema, &reply));
}

#[test]
fn phase_09_tree_json_schema_validates_child_nodes() {
    let key = Uuid::new_v4().to_string();
    let panes = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    let mut call = json!({
        "request_id":Uuid::new_v4(),
        "request":{"action":"terminal.save_task_trees","workspace_id":Uuid::new_v4(),"layout":{
            "tasks":{"revision":0,"parked":[],"names":{},"tabs":[{
                "id":key,"name":"Build","panes":panes,"vertical":false,"ratio":37
            }]},
            "trees":{(key.clone()):{"split":{"axis":"horizontal","ratio":37,
                "first":{"leaf":panes[0]},"second":{"split":{"axis":"vertical","ratio":85,
                "first":{"leaf":panes[1]},"second":{"leaf":panes[2]}}}}}}
        }}
    });
    let accepted =
        |value: &serde_json::Value| ActionCall::from_json(value.to_string().as_bytes()).is_ok();
    assert!(accepted(&call));
    for (field, invalid) in [
        ("ratio", json!(14)),
        ("axis", json!("diagonal")),
        ("zoom", json!(true)),
    ] {
        let mut bad = call.clone();
        bad["request"]["layout"]["trees"][&key]["split"]["second"]["split"][field] = invalid;
        assert!(!accepted(&bad));
    }
    call["request_id"] = json!(null);
    assert!(!accepted(&call));
}
