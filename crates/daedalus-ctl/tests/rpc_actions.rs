use daedalus_proto::actions::{ActionEventPage, ActionRequest, ActionResult, ClientActionSource};
use daedalus_proto::actions_v2::{self, ActionCall, EventCursor, EventPage};
use daedalus_proto::transport::IpcListener;
use daedalus_proto::{
    ClientMessage, PaneId, PersistenceHealth, PongInfo, ProtoError, Request, ResponsePayload,
    ServerMessage, WorkspaceId, read_frame, write_frame,
};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Output;
use std::time::Duration;
use tempfile::TempDir;
use tokio::process::Command;
use uuid::Uuid;

type Reply = Result<ResponsePayload, ProtoError>;
type Exchange = (ClientMessage, Option<Reply>);

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
    command.kill_on_drop(true).env_remove("DAEDALUS_AUTH_TOKEN");
    command
}

fn answer(request: ClientMessage, reply: Reply) -> Exchange {
    (request, Some(reply))
}

fn capabilities(v1: Option<u32>, v2: &[&str]) -> Exchange {
    answer(
        ClientMessage::Ping,
        Ok(ResponsePayload::Pong(PongInfo {
            action_api_version: v1,
            action_v2_ids: v2.iter().map(|id| id.to_string()).collect(),
            ..PongInfo::default()
        })),
    )
}

async fn with_peer(args: &[&str], exchanges: Vec<Exchange>) -> Output {
    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let endpoint = listener.local_endpoint();
    let peer = async move {
        let mut stream = listener.accept().await.unwrap();
        for (expected, result) in exchanges {
            let request: Request = read_frame(&mut stream).await.unwrap().unwrap();
            assert_eq!(request.payload, expected);
            let Some(result) = result else { return };
            write_frame(
                &mut stream,
                &ServerMessage::Response {
                    id: request.id,
                    result,
                },
            )
            .await
            .unwrap();
        }
        assert_eq!(read_frame::<_, Request>(&mut stream).await.unwrap(), None);
    };
    let mut command = cli();
    command.arg("--socket").arg(endpoint).args(args);
    let (output, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(command.output(), peer)
    })
    .await
    .expect("CLI and daemon peer should finish all requests");
    output.unwrap()
}

async fn run(input: &str, exchanges: Vec<Exchange>) -> Output {
    let dir = TempDir::new().unwrap();
    let input_path = dir.path().join("request.json");
    std::fs::write(&input_path, input).unwrap();
    with_peer(
        &["rpc", "run", "--file", input_path.to_str().unwrap()],
        exchanges,
    )
    .await
}

fn stdout(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

fn error_code(output: &Output, expected: &str) -> Value {
    assert!(!output.status.success(), "{output:?}");
    let reply = stdout(output);
    assert_eq!(reply["error"]["code"], expected);
    reply
}

#[tokio::test]
async fn catalogs_work_offline_and_preserve_legacy_ids() {
    let current = cli()
        .args(["rpc", "list", "--version", "2"])
        .output()
        .await
        .unwrap();
    let legacy = cli().args(["rpc", "list"]).output().await.unwrap();
    assert!(current.status.success(), "{current:?}");
    assert!(legacy.status.success(), "{legacy:?}");
    let current = stdout(&current);
    let legacy = stdout(&legacy);
    assert_eq!(current["version"], 2);
    assert_eq!(legacy["version"], 1);
    let old = legacy["actions"].as_array().unwrap();
    let new = current["actions"].as_array().unwrap();
    assert_eq!(old.len(), 7);
    assert!(
        old.iter()
            .all(|entry| new.iter().any(|candidate| candidate["id"] == entry["id"]))
    );
    assert!(new.iter().any(|entry| entry["id"] == "widget.create"));
}

#[tokio::test]
async fn invalid_input_never_reaches_action_negotiation() {
    for input in [
        "non-JSON text",
        r#"{"action":"made-up"}"#,
        r#"{"request":{"action":"workspace.list","unknown_field":true}}"#,
    ] {
        error_code(&run(input, vec![]).await, "invalid_request");
    }
}

#[tokio::test]
async fn v1_actions_negotiate_capability_and_preserve_reply_schema() {
    let pane_id = PaneId::new();
    let request = ActionRequest::TerminalSnapshot { pane_id };
    let input = serde_json::to_string(&request).unwrap();
    error_code(
        &run(&input, vec![capabilities(None, &[])]).await,
        "unsupported",
    );
    let result = ActionResult::TerminalSnapshot {
        pane_id,
        rows: vec!["runner prompt".into()],
    };
    let execute = ClientMessage::ExecuteActionFrom {
        request,
        source: ClientActionSource::Cli,
    };
    let output = run(
        &input,
        vec![
            capabilities(Some(1), &[]),
            answer(execute.clone(), Ok(ResponsePayload::Action(result.clone()))),
        ],
    )
    .await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), json!({"result": result}));

    for (response, code) in [
        (Err(ProtoError::PaneNotFound(pane_id)), "pane_not_found"),
        (Ok(ResponsePayload::Ok), "protocol_error"),
    ] {
        error_code(
            &run(
                &input,
                vec![
                    capabilities(Some(1), &[]),
                    answer(execute.clone(), response),
                ],
            )
            .await,
            code,
        );
    }
}

#[tokio::test]
async fn v2_mutations_require_a_request_id_and_reconcile_a_lost_acknowledgement() {
    let pane_id = PaneId::new();
    let action = actions_v2::ActionRequest::ClosePane { pane_id };
    let ids = [action.id()];
    let mut call = ActionCall {
        request_id: None,
        session_id: None,
        request: action,
    };
    let input = serde_json::to_string(&call).unwrap();
    error_code(&run(&input, vec![]).await, "invalid_request");

    call.request_id = Some(Uuid::nil());
    let input = serde_json::to_string(&call).unwrap();
    // Both missing and nil IDs fail schema validation before capability negotiation.
    error_code(&run(&input, vec![]).await, "invalid_request");

    let request_id = Uuid::new_v4();
    call.request_id = Some(request_id);
    let input = serde_json::to_string(&call).unwrap();
    error_code(
        &run(&input, vec![capabilities(None, &["workspace.list"])]).await,
        "unsupported",
    );

    let execute = ClientMessage::ExecuteActionV2(Box::new(call));
    let lost = run(
        &input,
        vec![capabilities(None, &ids), (execute.clone(), None)],
    )
    .await;
    let reply = error_code(&lost, "ambiguous");
    assert_eq!(reply["request_id"], request_id.to_string());

    for (response, code) in [
        (Err(ProtoError::PaneNotFound(pane_id)), "pane_not_found"),
        (Ok(ResponsePayload::Ok), "protocol_error"),
    ] {
        error_code(
            &run(
                &input,
                vec![capabilities(None, &ids), answer(execute.clone(), response)],
            )
            .await,
            code,
        );
    }
}

#[tokio::test]
async fn typed_workspace_close_warns_on_temporary_persistence_without_changing_json() {
    let workspace_id = WorkspaceId::new();
    let request = actions_v2::ActionRequest::CloseWorkspace {
        workspace_id,
        compose_down: false,
        remove_worktree: false,
        force_remove_worktree: false,
        remove_clean_team_worktrees: false,
        reviewed_team_worktrees: None,
    };
    let action_id = request.id().to_owned();
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request,
    };
    let input = serde_json::to_string(&call).unwrap();
    let execute = ClientMessage::ExecuteActionV2(Box::new(call));
    let reply = actions_v2::ActionReply {
        result: ResponsePayload::Ok.into(),
        cursor: EventCursor {
            epoch: Uuid::new_v4(),
            sequence: 4,
        },
    };
    let degraded = PersistenceHealth::TemporarySnapshotRejected;
    let advertised = |health| {
        answer(
            ClientMessage::Ping,
            Ok(ResponsePayload::Pong(PongInfo {
                action_v2_ids: vec![action_id.clone()],
                persistence_health: health,
                ..PongInfo::default()
            })),
        )
    };
    for health in [
        Some(degraded),
        Some(PersistenceHealth::Durable),
        Some(PersistenceHealth::NotConfigured),
        None,
    ] {
        let output = run(
            &input,
            vec![
                advertised(health),
                answer(
                    execute.clone(),
                    Ok(ResponsePayload::ActionV2(Box::new(reply.clone()))),
                ),
            ],
        )
        .await;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), serde_json::to_value(&reply).unwrap());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            health.and_then(PersistenceHealth::warning).unwrap_or("")
        );
    }

    for (reply, code) in [
        (
            Some(Err(ProtoError::WorkspaceNotFound(workspace_id))),
            "workspace_not_found",
        ),
        (None, "ambiguous"),
    ] {
        let output = run(
            &input,
            vec![advertised(Some(degraded)), (execute.clone(), reply)],
        )
        .await;
        error_code(&output, code);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("action failed"), "{output:?}");
        assert!(!stderr.contains(degraded.warning().unwrap()), "{output:?}");
    }
}

#[tokio::test]
async fn v1_create_and_provision_warns_only_after_acknowledgement() {
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions};

    let request = ActionRequest::CreateWorkspace {
        name: "Fixture".into(),
        root_dir: std::env::temp_dir(),
        options: PaneProvisionOptions {
            agent: DefaultAgent::Shell,
            cols: 80,
            rows: 24,
            launch_project_commands: false,
        },
    };
    let input = serde_json::to_string(&request).unwrap();
    let execute = ClientMessage::ExecuteActionFrom {
        request,
        source: ClientActionSource::Cli,
    };
    let workspace_id = WorkspaceId::new();
    let result = ActionResult::WorkspaceCreated {
        workspace_id,
        outcomes: vec![],
    };
    let degraded = PersistenceHealth::TemporarySnapshotRejected;
    let advertised = || {
        answer(
            ClientMessage::Ping,
            Ok(ResponsePayload::Pong(PongInfo {
                action_api_version: Some(1),
                persistence_health: Some(degraded),
                ..PongInfo::default()
            })),
        )
    };
    let acknowledged = run(
        &input,
        vec![
            advertised(),
            answer(execute.clone(), Ok(ResponsePayload::Action(result.clone()))),
        ],
    )
    .await;
    assert!(acknowledged.status.success(), "{acknowledged:?}");
    assert_eq!(stdout(&acknowledged), json!({"result": result}));
    assert_eq!(
        String::from_utf8_lossy(&acknowledged.stderr).trim(),
        degraded.warning().unwrap()
    );

    let rejected = run(
        &input,
        vec![
            advertised(),
            answer(execute, Err(ProtoError::WorkspaceNotFound(workspace_id))),
        ],
    )
    .await;
    error_code(&rejected, "workspace_not_found");
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("action failed"), "{rejected:?}");
    assert!(
        !stderr.contains(degraded.warning().unwrap()),
        "{rejected:?}"
    );
}

#[tokio::test]
async fn event_cursor_negotiates_the_requested_version_and_epoch() {
    let output = with_peer(&["rpc", "events", "--v2", "--after", "5"], vec![]).await;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Pass --epoch"));

    for args in [&["rpc", "events"][..], &["rpc", "events", "--v2"][..]] {
        let output = with_peer(args, vec![capabilities(None, &[])]).await;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("does not support"));
    }

    let v1_page = ActionEventPage {
        cursor: 7,
        gap: false,
        events: Vec::new(),
    };
    let output = with_peer(
        &["rpc", "events", "--after", "5"],
        vec![
            capabilities(Some(1), &[]),
            answer(
                ClientMessage::ReadActionEvents { after: 5 },
                Ok(ResponsePayload::ActionEvents(v1_page.clone())),
            ),
        ],
    )
    .await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), serde_json::to_value(v1_page).unwrap());

    let epoch = Uuid::new_v4();
    let cursor = EventCursor { epoch, sequence: 5 };
    let v2_page = EventPage {
        cursor: EventCursor { epoch, sequence: 7 },
        gap: false,
        events: Vec::new(),
    };
    let output = with_peer(
        &[
            "rpc",
            "events",
            "--after",
            "5",
            "--epoch",
            &epoch.to_string(),
        ],
        vec![
            capabilities(Some(1), &["workspace.list"]),
            answer(
                ClientMessage::ReadActionEventsV2 {
                    after: Some(cursor),
                },
                Ok(ResponsePayload::ActionEventsV2(v2_page.clone())),
            ),
        ],
    )
    .await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), serde_json::to_value(v2_page).unwrap());
}
