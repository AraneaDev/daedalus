use daedalus_proto::actions_v2::{self, ActionEvent};
use daedalusd::{server::DaemonServer, supervisor::Supervisor};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

const TOKEN: &str = "stdio-test-token";

fn bridge(socket: std::path::PathBuf) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
    command
        .arg("--socket")
        .arg(socket)
        .args(["rpc", "stdio"])
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn daemon() -> (TempDir, Command, oneshot::Sender<()>) {
    let dir = TempDir::new().unwrap();
    let server = DaemonServer::bind_with_auth(
        "tcp://127.0.0.1:0".into(),
        dir.path().join("runtime"),
        None,
        None,
        Supervisor::detect(),
        Some(TOKEN.into()),
    )
    .await
    .unwrap();
    let mut command = bridge(server.socket_path());
    command.env("DAEDALUS_AUTH_TOKEN", TOKEN);
    let (shutdown, done) = oneshot::channel();
    tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    (dir, command, shutdown)
}

async fn exchange(command: &mut Command, requests: &str) -> Vec<Value> {
    let mut process = command.spawn().unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(requests.as_bytes())
        .await
        .unwrap();
    let output = process.wait_with_output().await.unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

const LIST: &str = r#"{"jsonrpc":"2.0","id":"read","method":"workspace.list","params":{"call":{"request":{"action":"workspace.list"}}}}"#;

#[tokio::test]
async fn malformed_and_oversized_lines_recover_and_notifications_are_silent() {
    let (_dir, mut command, _shutdown) = daemon().await;
    let input = [
        "{",
        r#"{"jsonrpc":"2.0","id":true,"method":"rpc.discover"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"daemon.event"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"daemon.subscribe","params":{"after":0}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"workspace.list","params":{"call":{"request":{"action":"workspace.recent"}}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"workspace.list","params":{"call":{"request":{"action":"workspace.list","unknown":true}}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"clipboard.read_text","params":{"call":{"request":{"action":"clipboard.read_text"}}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"workspace.list","params":{"call":{"request":{"action":"workspace.create","action":"workspace.list"}}}}"#,
        &format!("{}{LIST}", " ".repeat(2*1024*1024+1)),
        r#"{"jsonrpc":"2.0","method":"unknown"}"#,
        r#"{"jsonrpc":"2.0","method":"daemon.unsubscribe"}"#,
        LIST,
    ].join("\n");
    let results = timeout(Duration::from_secs(15), exchange(&mut command, &input))
        .await
        .unwrap();
    assert_eq!(results.len(), 10);
    for (reply, code) in results.iter().zip([
        -32700, -32600, -32601, -32602, -32602, -32602, -32602, -32700, -32700,
    ]) {
        assert_eq!(reply["error"]["code"], code, "{reply}");
    }
    assert_eq!(results[9]["id"], "read");
    assert_eq!(
        results[9]["result"]["result"]["value"]["Workspaces"],
        json!([])
    );
}

#[tokio::test]
async fn live_daemon_requires_authorization_before_read_and_subscription() {
    let (_dir, mut command, _shutdown) = daemon().await;
    let output = command
        .env("DAEDALUS_AUTH_TOKEN", "incorrect-token")
        .output()
        .await
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("incorrect-token"));
    command.env_remove("DAEDALUS_AUTH_TOKEN");
    let replies = exchange(
        &mut command,
        &format!(
            "{LIST}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"method":"daemon.subscribe"})
        ),
    )
    .await;
    assert_eq!(replies.len(), 2);
    for reply in replies {
        assert_eq!(reply["error"]["data"]["code"], "unauthorized", "{reply}");
    }
}

#[tokio::test]
async fn live_discovery_typed_calls_and_tail_subscription() {
    let (dir, mut command, _shutdown) = daemon().await;
    let mut process = command.spawn().unwrap();
    let mut stdin = process.stdin.take().unwrap();
    let mut stdout = BufReader::new(process.stdout.take().unwrap()).lines();
    let create = |id| {
        let root = dir.path().join(format!("project-{id}"));
        std::fs::create_dir(&root).unwrap();
        json!({"jsonrpc":"2.0","id":id,"method":"workspace.create","params":{"call":{
            "request_id":Uuid::new_v4(),
            "request":{"action":"workspace.create","name":format!("Project {id}"),"root_dir":root,"env":{}}
        }}})
    };
    timeout(Duration::from_secs(20), async {
        let requests = [
            json!({"jsonrpc":"2.0","id":0,"method":"rpc.discover"}),
            create(1),
            json!({"jsonrpc":"2.0","id":2,"method":"daemon.subscribe"}),
            create(3),
            json!({"jsonrpc":"2.0","id":4,"method":"daemon.unsubscribe","params":{}}),
            create(5),
            serde_json::from_str(LIST).unwrap(),
        ];
        for request in requests {
            stdin
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let reply: Value =
                serde_json::from_str(&stdout.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(reply["id"], request["id"], "{reply}");
            assert!(reply.get("error").is_none(), "{reply}");
            let result = &reply["result"];
            if let Some(action) = actions_v2::catalog()
                .iter()
                .find(|action| action.id == request["method"])
            {
                assert!(
                    actions_v2::reply_matches_schema(&action.output_schema, result),
                    "{reply}"
                );
            } else if request["method"] == "rpc.discover" {
                assert_eq!(result, &actions_v2::openrpc());
            } else {
                assert_eq!(result, true);
            }
            if request["id"] == 3 {
                let notification: Value =
                    serde_json::from_str(&stdout.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(notification["method"], "daemon.event");
                assert!(notification.get("id").is_none());
                let event: ActionEvent =
                    serde_json::from_value(notification["params"]["event"].clone()).unwrap();
                assert_eq!(event.action, "workspace.create");
                assert_eq!(notification["params"]["event"]["cursor"], result["cursor"]);
            }
        }
        tokio::time::sleep(Duration::from_millis(450)).await;
        drop(stdin);
        assert!(stdout.next_line().await.unwrap().is_none());
        assert!(process.wait().await.unwrap().success());
    })
    .await
    .expect("bridge should deliver events without more input and exit on EOF");
}

#[tokio::test]
async fn client_local_call_preserves_both_ids_and_reports_lost_acknowledgement() {
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest};
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{
        ClientMessage, PongInfo, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
    };
    let mut listener = IpcListener::bind(std::path::Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let mut command = bridge(listener.local_endpoint());
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(Uuid::new_v4()),
        request: ActionRequest::ClipboardReadText {},
    };
    let request = json!({"jsonrpc":"2.0","id":9,"method":call.request.id(),"params":{"call":call}})
        .to_string();
    let peer = async {
        let mut stream = listener.accept().await.unwrap();
        let ping: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert_eq!(ping.payload, ClientMessage::Ping);
        write_frame(
            &mut stream,
            &ServerMessage::Response {
                id: ping.id,
                result: Ok(ResponsePayload::Pong(PongInfo {
                    action_v2_ids: vec![call.request.id().into()],
                    ..PongInfo::default()
                })),
            },
        )
        .await
        .unwrap();
        let action: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert_eq!(
            action.payload,
            ClientMessage::ExecuteActionV2(Box::new(call.clone()))
        );
    };
    let (results, ()) = timeout(Duration::from_secs(10), async {
        tokio::join!(exchange(&mut command, &request), peer)
    })
    .await
    .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"], 9);
    assert_eq!(
        results[0]["error"]["data"]["request_id"],
        json!(call.request_id)
    );
    assert_eq!(results[0]["error"]["data"]["error"]["code"], "ambiguous");
}

#[tokio::test]
async fn request_ids_must_round_trip_without_numeric_precision_loss() {
    let (_dir, mut command, _shutdown) = daemon().await;
    let input = [
        "18446744073709551616",
        "18446744073709551617",
        "3.14",
        "18446744073709551615",
    ]
    .map(|id| LIST.replace("\"read\"", id))
    .join("\n");
    let results = exchange(&mut command, &input).await;
    assert_eq!(results.len(), 4);
    for response in &results[..3] {
        assert_eq!(response["error"]["code"], -32600);
        assert!(response["id"].is_null());
    }
    assert_eq!(results[3]["id"], u64::MAX);
}
