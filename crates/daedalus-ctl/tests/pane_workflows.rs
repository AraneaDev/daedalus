#![cfg(unix)]
use daedalusd::{
    server::DaemonServer,
    supervisor::{IsolationMode, Supervisor},
};
use serde_json::{Value, json};
use std::path::PathBuf;
use tempfile::TempDir;
use tokio::{process::Command, sync::oneshot};
use uuid::Uuid;

struct App {
    dir: TempDir,
    socket: PathBuf,
    stop: oneshot::Sender<()>,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl App {
    async fn start() -> (Self, String) {
        let dir = TempDir::new().unwrap();
        let socket = dir.path().join("cli.sock");
        let daemon = DaemonServer::bind_with_supervisor(
            socket.clone(),
            dir.path().join("runtime"),
            Supervisor::with_mode(IsolationMode::PgidFallback),
        )
        .await
        .unwrap();
        let (stop, done) = oneshot::channel();
        let server = tokio::spawn(daemon.serve(async {
            let _ = done.await;
        }));
        let app = Self {
            dir,
            socket,
            stop,
            server,
        };
        let workspace = app
            .run(&[
                "workspace",
                "create",
                "Panes",
                "--dir",
                app.dir.path().to_str().unwrap(),
            ])
            .await;
        (app, workspace)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
        cmd.arg("--socket")
            .arg(&self.socket)
            .args(args)
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .env("DAEDALUS_HEADLESS_COLS", "87")
            .env("DAEDALUS_HEADLESS_ROWS", "3");
        cmd
    }

    async fn run(&self, args: &[&str]) -> String {
        let result = self.command(args).output().await.unwrap();
        assert!(
            result.status.success(),
            "{args:?} {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    }

    async fn rpc(&self, request: Value, session: Uuid) -> Value {
        let path = self.dir.path().join("request.json");
        std::fs::write(
            &path,
            json!({"request_id":Uuid::new_v4(),"session_id":session,"request":request}).to_string(),
        )
        .unwrap();
        let result: Value = serde_json::from_str(
            &self
                .run(&["rpc", "run", "--file", path.to_str().unwrap()])
                .await,
        )
        .unwrap();
        result["result"]["value"].clone()
    }

    async fn finish(self) {
        self.stop.send(()).unwrap();
        self.server.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn headless_defaults_only_apply_at_spawn_and_history_excludes_viewport() {
    let (app, ws) = App::start().await;
    let pane = app
        .run(&[
            "pane",
            "spawn",
            &ws,
            "--cols",
            "79",
            "--",
            "sh",
            "-c",
            "printf 'old1\\nold2\\nlive1\\nlive2\\nlive3'; exec cat",
        ])
        .await;
    let geometry = ["pane", "geometry", &pane, "--json"];
    let info: Value = serde_json::from_str(&app.run(&geometry).await).unwrap();
    assert_eq!(info["cols"], 79);
    assert_eq!(info["rows"], 3);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while app.run(&["pane", "read", &pane, "--visible"]).await != "live1\nlive2\nlive3" {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("child output should reach the viewport");
    assert_eq!(
        app.run(&["pane", "read", &pane, "--scrollback", "10"])
            .await,
        "old1\nold2"
    );
    assert_eq!(
        app.run(&["pane", "read", &pane, "--scrollback", "1", "--offset", "1"])
            .await,
        "old1"
    );
    assert_eq!(
        app.run(&["pane", "read", &pane, "--scrollback", "5", "--offset", "2"])
            .await,
        ""
    );
    let viewer = Uuid::new_v4();
    app.rpc(
        json!({"action":"terminal.take_resize_ownership","pane_id":pane}),
        viewer,
    )
    .await;
    app.rpc(
        json!({"action":"terminal.resize","pane_id":pane,"cols":98,"rows":9}),
        viewer,
    )
    .await;
    let info: Value = serde_json::from_str(&app.run(&geometry).await).unwrap();
    assert_eq!(info["cols"], 98);
    assert_eq!(info["rows"], 9);
    app.run(&["pane", "read", &pane]).await;
    let updates = app
        .rpc(json!({"action":"terminal.updates","pane_id":pane}), viewer)
        .await;
    assert_eq!(updates["resize_owner"], viewer.to_string());
    assert_eq!(updates["snapshot"]["cols"], 98);
    app.finish().await;
}

#[tokio::test]
async fn mixed_task_navigation_and_edits_reject_stale_targets() {
    let (app, ws) = App::start().await;
    let spawn = ["pane", "spawn", &ws, "--", "cat"];
    let a = app.run(&spawn).await;
    let b = app.run(&spawn).await;
    let c = app.run(&spawn).await;
    let tab = Uuid::new_v4().to_string();
    let session = Uuid::new_v4();
    let layout = json!({
        "tasks": {
            "revision": 0, "parked": [], "names": {},
            "tabs": [{"id": tab, "name": "Build", "panes": [a,b,c], "vertical": false, "ratio": 40}]
        },
        "trees": {(tab.clone()): {"split": {
            "axis": "horizontal", "ratio": 40, "first": {"leaf": a},
            "second": {"split": {
                "axis": "vertical", "ratio": 50, "first": {"leaf": b}, "second": {"leaf": c}
            }}
        }}}
    });
    app.rpc(
        json!({"action":"terminal.save_task_trees","workspace_id":ws,"layout":layout}),
        session,
    )
    .await;
    assert_eq!(app.run(&["pane", "focus", &ws, &a, "right"]).await, b);
    // The target does not own a registered viewer. Neither command can
    // silently report success or fall back to another client.
    let disconnected = session.to_string();
    for args in [
        vec!["pane", "focus", &ws, &a, "right", "--viewer", &disconnected],
        vec!["pane", "zoom", &ws, &a, "--viewer", &disconnected, "--off"],
    ] {
        let output = app.command(&args).output().await.unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("disconnected"));
    }
    app.run(&["pane", "divider", &ws, &b, "down", "35", "--revision", "1"])
        .await;
    assert_eq!(app.run(&["pane", "focus", &ws, &a, "right"]).await, c);
    let swap = ["pane", "swap", &ws, &c, "up", "--revision", "1"];
    assert!(!app.command(&swap).output().await.unwrap().status.success());
    app.run(&swap[..5]).await;
    let read = json!({"action":"terminal.task_trees","workspace_id":ws});
    let result = app.rpc(read.clone(), session).await;
    assert_eq!(result["tasks"]["tabs"][0]["panes"], json!([a, c, b]));
    assert_eq!(
        result["trees"][&tab]["split"]["second"]["split"]["ratio"],
        35
    );
    assert_eq!(result["tasks"]["revision"], 3);
    app.run(&["pane", "close", &c]).await;
    assert!(
        !app.command(&swap[..5])
            .output()
            .await
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        app.rpc(read, session).await["tasks"]["tabs"][0]["panes"],
        json!([a, b])
    );
    app.finish().await;
}

#[tokio::test]
async fn pane_view_target_read_joins_history_and_exposes_only_plain_detector_text() {
    let (app, ws) = App::start().await;
    let pane = app.run(&[
        "pane", "spawn", &ws, "--cols", "10", "--", "sh", "-c",
        "printf 'old\\none\\ntwo\\n\\033]52;c;hidden\\007\\033[31m0123456789ABC\\033[0m\\nlast\\nend'; exec cat",
    ]).await;
    let read = |source, format| {
        [
            "pane",
            "read",
            pane.as_str(),
            "--source",
            source,
            "--format",
            format,
        ]
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !app.run(&read("visible", "plain")).await.ends_with("end") {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let geometry = ["pane", "geometry", &pane, "--json"];
    let before = app.run(&geometry).await;
    assert_eq!(app.run(&read("visible", "plain")).await, "ABC\nlast\nend");
    assert_eq!(
        app.run(&read("recent", "plain")).await,
        "old\none\ntwo\n0123456789\nABC\nlast\nend"
    );
    assert_eq!(
        app.run(&read("recent-unwrapped", "plain")).await,
        "old\none\ntwo\n0123456789ABC\nlast\nend"
    );
    let ansi = app.run(&read("recent-unwrapped", "ansi")).await;
    assert!(ansi.contains("m0123456789ABC\x1b[0m\nlast"), "{ansi:?}");
    assert!(!ansi.contains("hidden"));
    assert_eq!(
        app.run(&read("detection", "plain")).await,
        "two\n0123456789ABC\nlast\nend"
    );
    let rejected = app
        .command(&read("detection", "ansi"))
        .output()
        .await
        .unwrap();
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
    assert_eq!(app.run(&geometry).await, before);
    app.finish().await;
}

#[tokio::test]
async fn detector_rule_version_updates_a_running_agent() {
    // The daemon shares a process-wide rule store. Start a fresh test process
    // so the daemon and CLI inherit the same private configuration directory.
    const CHILD: &str = "DAEDALUS_TEST_DETECTOR_DIR";
    let Some(dir) = std::env::var_os(CHILD) else {
        let dir = TempDir::new().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "detector_rule_version_updates_a_running_agent",
                "--nocapture",
            ])
            .env(CHILD, dir.path())
            .env("DAEDALUS_CONFIG", dir.path().join("config.toml"))
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success() && dir.path().join("providers.cache.json").is_file(),
            "{output:?}"
        );
        return;
    };
    let dir = PathBuf::from(dir);
    assert_eq!(
        daedalus_proto::default_config_file_path(),
        dir.join("config.toml")
    );
    let feed = dir.join("providers.feed.json");
    let signed = include_str!("../../../scripts/tests/fixtures/providers.feed.json");
    std::fs::write(&feed, signed).unwrap();
    std::fs::write(
        dir.join("providers.pub"),
        include_str!("../../../scripts/tests/fixtures/providers.pub"),
    )
    .unwrap();

    let (app, ws) = App::start().await;
    let demo = dir.join("demo");
    std::os::unix::fs::symlink("/bin/sh", &demo).unwrap();
    let argv = [
        demo.to_str().unwrap(),
        "-c",
        "printf 'private: Approve deployment?'; exec cat",
        "secret-argument",
    ];
    let mut spawn = vec!["pane", "spawn", ws.as_str(), "--"];
    spawn.extend(argv);
    let pane = app.run(&spawn).await;
    let screen = "private: Approve deployment?";
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while app.run(&["pane", "read", &pane, "--visible"]).await != screen {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("agent prompt should reach the viewport");

    let explain = ["detector", "explain", &pane];
    assert!(
        app.run(&explain)
            .await
            .contains("provider=generic source=bundled")
    );
    assert!(app.run(&["detector", "fetch"]).await.contains("Signed 7"));
    let active = app.run(&explain).await;
    assert!(active.contains("source=signed-cache version=7 rule=1"));
    assert!(active.contains("region=tail[9..28] state=WaitingForApproval"));
    assert!(
        !active.contains("private") && !active.contains("secret") && !active.contains("Approve")
    );
    let argv = argv.map(String::from);
    assert_eq!(
        active,
        daedalusd::agent_detector::explain_screen(&argv, screen.as_bytes())
    );

    std::fs::write(&feed, signed.replace("deployment", "release")).unwrap();
    let failed = app.command(&["detector", "fetch"]).output().await.unwrap();
    assert!(!failed.status.success());
    assert_eq!(app.run(&explain).await, active);

    let local = dir.join("providers.toml");
    std::fs::write(
        &local,
        "[[provider]]\ncommand=['demo','-c']\nprompts=['deployment?']",
    )
    .unwrap();
    assert_eq!(app.run(&explain).await, active);
    app.run(&["detector", "reload"]).await;
    let updated = app.run(&explain).await;
    assert!(updated.contains("source=providers.toml version="));
    assert!(updated.contains("region=tail[17..28] state=WaitingForApproval"));
    assert_eq!(
        updated,
        daedalusd::agent_detector::explain_screen(&argv, screen.as_bytes())
    );

    std::fs::write(local, "invalid").unwrap();
    let failed = app.command(&["detector", "reload"]).output().await.unwrap();
    assert!(!failed.status.success());
    assert_eq!(app.run(&explain).await, updated);
    app.finish().await;
}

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

#[tokio::test]
async fn terminal_label_query_lists_live_shells_across_workspaces_and_edits_one_key() {
    let (app, first) = App::start().await;
    let second_dir = app.dir.path().join("second");
    std::fs::create_dir(&second_dir).unwrap();
    let second = app
        .run(&[
            "workspace",
            "create",
            "Second",
            "--dir",
            second_dir.to_str().unwrap(),
        ])
        .await;
    let mut ids = Vec::new();
    for workspace in [&first, &second] {
        ids.push(
            app.run(&[
                "pane",
                "spawn",
                workspace,
                "--label",
                "group=old",
                "--label",
                "group=review",
                "--label",
                "step=1",
                "--",
                "cat",
            ])
            .await,
        );
    }
    let list = || async {
        let out = app
            .run(&[
                "pane",
                "list",
                "--label",
                "group=review",
                "--label",
                "step=1",
                "--json",
            ])
            .await;
        serde_json::from_str::<Vec<Value>>(&out).unwrap()
    };
    let both = list().await;
    assert_eq!(both.len(), 2);
    for id in &ids {
        assert!(
            both.iter()
                .any(|row| row["pane_id"] == id.as_str() && row["finished"] == false)
        );
    }
    app.run(&["pane", "label", &first, &ids[0], "step=2"]).await;
    let rows = list().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["pane_id"], ids[1]);
    app.run(&["pane", "label", &second, &ids[1], "--remove", "step"])
        .await;
    assert!(list().await.is_empty());
    let rows: Vec<Value> = serde_json::from_str(
        &app.run(&["pane", "list", "--workspace", &second, "--json"])
            .await,
    )
    .unwrap();
    assert!(
        rows.iter()
            .any(|row| row["pane_id"] == ids[1] && row["labels"] == json!(["group=review"]))
    );
    app.finish().await;
}

#[tokio::test]
async fn terminal_label_query_omits_open_exited_pane_after_record_removal() {
    let (app, ws) = App::start().await;
    let pane = app
        .run(&["pane", "spawn", &ws, "--label", "job=1", "--", "true"])
        .await;
    let session = Uuid::new_v4();
    let records = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let records = app
                .rpc(
                    json!({"action":"terminal.records","workspace_id":ws}),
                    session,
                )
                .await;
            if records["finished"][0]["pane_id"] == pane {
                break records;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let list = ["pane", "list", "--label", "job=1", "--json"];
    let rows: Value = serde_json::from_str(&app.run(&list).await).unwrap();
    assert_eq!(rows[0]["pane_id"], pane);
    assert_eq!(rows[0]["finished"], true);
    let saved = app
        .rpc(
            json!({"action":"terminal.save_records","workspace_id":ws,
        "revision":records["revision"],"pane_id":pane,"labels":null,"kept":null,"remove":true}),
            session,
        )
        .await;
    assert_eq!(saved["finished"], json!([]));
    assert_eq!(saved["labels"][&pane], json!(["job=1"]));
    let rows: Value = serde_json::from_str(&app.run(&list).await).unwrap();
    assert_eq!(rows, json!([]));
    app.finish().await;
}

#[tokio::test]
async fn pane_moves_preserve_identity_and_labels_and_reject_stale_destinations() {
    let (app, ws) = App::start().await;
    let spawn = [
        "pane", "spawn", &ws, "--label", "team=qa", "--shell", "/bin/sh",
    ];
    let pane = app.run(&spawn).await;
    let neighbor = app.run(&spawn).await;
    assert_eq!(
        app.run(&["pane", "move", &ws, &neighbor, "new-tab", &ws, "Tools"])
            .await,
        ws
    );
    let stale = app
        .command(&[
            "pane",
            "move",
            &ws,
            &pane,
            "split",
            &ws,
            &neighbor,
            "down",
            "--destination-revision",
            "0",
        ])
        .output()
        .await
        .unwrap();
    assert!(!stale.status.success());
    assert_eq!(
        app.run(&[
            "pane", "move", &ws, &pane, "split", &ws, &neighbor, "down", "--ratio", "35"
        ])
        .await,
        ws
    );
    assert_eq!(
        app.run(&["pane", "focus", &ws, &pane, "up"]).await,
        neighbor
    );
    let other = app
        .run(&["pane", "move", &ws, &pane, "new-workspace", "Separate"])
        .await;
    assert_ne!(other, ws);
    let list = app
        .run(&[
            "pane",
            "list",
            "--workspace",
            &other,
            "--label",
            "team=qa",
            "--json",
        ])
        .await;
    let rows: Vec<Value> = serde_json::from_str(&list).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["pane_id"], pane);
    assert_eq!(
        app.run(&["pane", "move", &other, &pane, "new-tab", &ws, "Return"])
            .await,
        ws
    );
    assert_eq!(app.run(&["pane", "trace", &pane]).await, "no failure trace");
    app.finish().await;
}

#[tokio::test]
async fn interactive_commands_wait_for_the_selected_viewer_and_propagate_cancellation() {
    use daedalus_proto::actions_v2::{
        ActionRequest,
        client_local::{ClientCommand, ClientReply, Completion, Output},
    };
    use daedalus_proto::{
        ClientMessage, Request, ResponsePayload, ServerMessage, read_frame, transport::IpcStream,
        write_frame,
    };
    use std::time::Duration;

    async fn request(stream: &mut IpcStream, id: u64, payload: ClientMessage) -> ResponsePayload {
        write_frame(stream, &Request { id, payload }).await.unwrap();
        loop {
            match read_frame::<_, ServerMessage>(stream)
                .await
                .unwrap()
                .unwrap()
            {
                ServerMessage::Response { id: reply, result } => {
                    assert_eq!(reply, id);
                    return result.unwrap();
                }
                ServerMessage::Event(_) => continue,
            }
        }
    }

    let (app, ws) = App::start().await;
    let pane = app.run(&["pane", "spawn", &ws, "--shell", "/bin/sh"]).await;
    app.run(&["pane", "move", &ws, &pane, "new-tab", &ws, "Review"])
        .await;
    let session_id = Uuid::new_v4();
    let viewer = session_id.to_string();
    let mut stream = IpcStream::connect(&app.socket).await.unwrap();
    request(
        &mut stream,
        1,
        ClientMessage::RegisterDesktopClient { session_id },
    )
    .await;
    let poll = ClientMessage::LocalClient(ClientCommand::PollInteractive);
    request(&mut stream, 2, poll.clone()).await;
    let mut id = 2;
    for (idx, args) in [
        vec![
            "notification",
            "show",
            "--viewer",
            &viewer,
            "--event-id",
            "done",
            "--title",
            "Build",
            "--body",
            "Passed",
            "--corner",
            "top-right",
            "--sound",
            "false",
        ],
        vec!["pane", "zoom", &ws, &pane, "--viewer", &viewer],
        vec![
            "feedback",
            "draft",
            "--viewer",
            &viewer,
            "--text",
            "Please review",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let mut command = app.command(&args);
        let run = command.output();
        let respond = async {
            let prompt = loop {
                id += 1;
                match request(&mut stream, id, poll.clone()).await {
                    ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) => {
                        break prompt;
                    }
                    ResponsePayload::LocalClient(ClientReply::Prompt(None)) => {
                        tokio::time::sleep(Duration::from_millis(20)).await
                    }
                    _ => panic!("unexpected viewer response"),
                }
            };
            match prompt.request {
                ActionRequest::NotificationShow {
                    event_id,
                    title,
                    body,
                    corner,
                    sound,
                } => {
                    assert_eq!(idx, 0);
                    assert_eq!(
                        (event_id.as_str(), title.as_str(), body.as_str()),
                        ("done", "Build", "Passed")
                    );
                    assert_eq!(corner.as_deref(), Some("top-right"));
                    assert_eq!(sound, Some(false));
                }
                ActionRequest::PaneView { pane_id, zoom, .. } => {
                    assert_eq!(idx, 1);
                    assert_eq!(pane_id.to_string(), pane);
                    assert_eq!(zoom, Some(true));
                }
                ActionRequest::FeedbackDraft { origin, text } => {
                    assert_eq!(idx, 2);
                    assert_eq!(origin, "agent");
                    assert_eq!(text, "Please review");
                }
                _ => panic!("unexpected request"),
            }
            let approval_id = prompt.approval_id;
            let outcome = if idx == 2 {
                Completion::Cancelled
            } else {
                Completion::Completed(Output::Done)
            };
            for cmd in [
                ClientCommand::Begin { approval_id },
                ClientCommand::Finish {
                    approval_id,
                    outcome,
                },
            ] {
                id += 1;
                request(&mut stream, id, ClientMessage::LocalClient(cmd)).await;
            }
        };
        let (output, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(run, respond)
        })
        .await
        .unwrap();
        let output = output.unwrap();
        assert_eq!(
            output.status.success(),
            idx != 2,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if idx == 2 {
            assert!(String::from_utf8_lossy(&output.stderr).contains("Viewer unavailable"));
        }
    }
    drop(stream);
    app.finish().await;
}
