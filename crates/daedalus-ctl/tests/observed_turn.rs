use tokio::process::Command;
use uuid::Uuid;

#[tokio::test]
async fn send_observed_turn_waits_without_retrying_or_acknowledging() {
    use daedalus_proto::{
        AgentState, ClientMessage, ObservedTurn, PaneId, Request, ResponsePayload, ServerMessage,
        read_frame, transport::IpcListener, write_frame,
    };
    use std::{path::Path, time::Duration};

    for (outcome, error) in [
        (Some(ObservedTurn::Complete), ""),
        (Some(ObservedTurn::Blocked), "blocked"),
        (Some(ObservedTurn::Replaced), "replaced"),
        (Some(ObservedTurn::Pending), "Timed out"),
        (None, "closed connection"),
    ] {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let pane_id = PaneId::new();
        let generation = Uuid::new_v4();
        let turn = Uuid::new_v4();
        let client = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .arg("--socket")
            .arg(endpoint)
            .args([
                "pane",
                "send",
                "@builder",
                "task",
                "--expect",
                "working",
                "--wait-observed",
                "2",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            let mut stream = listener.accept().await.unwrap();
            let mut n = 0;
            while let Some(Request { id, payload }) = read_frame(&mut stream).await.unwrap() {
                let response = match (n, payload) {
                    (0, ClientMessage::ResolveShellAgent { alias }) if alias == "builder" => {
                        ResponsePayload::ShellAgent {
                            pane_id,
                            generation,
                        }
                    }
                    (
                        1,
                        ClientMessage::SendObserved {
                            pane_id: target,
                            expected: AgentState::Thinking,
                            text,
                            generation: Some(epoch),
                            ..
                        },
                    ) => {
                        assert_eq!(
                            (target, epoch, text.as_str()),
                            (pane_id, generation, "task")
                        );
                        ResponsePayload::ObservedTurn {
                            turn,
                            state: ObservedTurn::Pending,
                        }
                    }
                    (
                        2,
                        ClientMessage::ObserveTurn {
                            pane_id: target,
                            turn: current,
                        },
                    ) => {
                        assert_eq!((target, current), (pane_id, turn));
                        let Some(state) = outcome else { break };
                        if state == ObservedTurn::Pending {
                            assert!(
                                read_frame::<_, Request>(&mut stream)
                                    .await
                                    .unwrap()
                                    .is_none()
                            );
                            break;
                        }
                        ResponsePayload::ObservedTurn { turn, state }
                    }
                    (_, other) => panic!("unexpected request {other:?}"),
                };
                n += 1;
                write_frame(
                    &mut stream,
                    &ServerMessage::Response {
                        id,
                        result: Ok(response),
                    },
                )
                .await
                .unwrap();
            }
            drop(stream);
            assert!(n >= 2);
            client.wait_with_output().await.unwrap()
        })
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&result.stdout).trim(),
            turn.to_string()
        );
        assert_eq!(result.status.success(), error.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(error),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn send_observed_turn_bounds_alias_lookup_before_sending() {
    use daedalus_proto::{ClientMessage, Request, read_frame, transport::IpcListener};
    use std::{path::Path, time::Duration};
    let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let client = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .arg("--socket")
        .arg(listener.local_endpoint())
        .args([
            "pane",
            "send",
            "@builder",
            "task",
            "--expect",
            "idle",
            "--wait-observed",
            "1",
        ])
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut stream = listener.accept().await.unwrap();
        let request: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert!(matches!(
            request.payload,
            ClientMessage::ResolveShellAgent { .. }
        ));
        assert!(
            read_frame::<_, Request>(&mut stream)
                .await
                .unwrap()
                .is_none()
        );
        let result = client.wait_with_output().await.unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("Timed out"));
    })
    .await
    .unwrap();
}
