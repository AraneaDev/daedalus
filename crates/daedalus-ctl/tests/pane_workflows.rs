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

mod attach {
    use super::*;
    use nix::{
        fcntl::{FcntlArg, FdFlag, OFlag, fcntl},
        pty::{Winsize, openpty},
        sys::termios::{LocalFlags, Termios, cfgetispeed, cfgetospeed, tcgetattr},
    };
    use std::{
        fs::File,
        io::{Read, Write},
        time::Duration,
    };
    use tokio::{
        process::Child,
        time::{sleep, timeout},
    };

    fn assert_restored(before: Termios, after: Termios) {
        // macOS may mark pending input for reprocessing when canonical mode
        // is restored. Mask just that bit on the original flags, before nix
        // filters unknown bits while accessing speeds.
        #[cfg(target_os = "macos")]
        let (before, after) = {
            let normalize = |tty: Termios| {
                let mut raw = nix::libc::termios::from(tty);
                raw.c_lflag &= !nix::libc::PENDIN;
                Termios::from(raw)
            };
            (normalize(before), normalize(after))
        };
        assert_eq!(after.input_flags, before.input_flags);
        assert_eq!(after.output_flags, before.output_flags);
        assert_eq!(after.local_flags, before.local_flags);
        assert_eq!(after.control_flags, before.control_flags);
        assert_eq!(after.control_chars, before.control_chars);
        // Include platform-specific fields such as the line discipline.
        assert_eq!(after, before);
        assert_eq!(cfgetispeed(&after), cfgetispeed(&before));
        assert_eq!(cfgetospeed(&after), cfgetospeed(&before));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn attach_restoration_allows_pending_canonical_input() {
        let pty = openpty(None, None).unwrap();
        let before = tcgetattr(&pty.slave).unwrap();
        let mut pending = nix::libc::termios::from(before.clone());
        pending.c_lflag ^= nix::libc::PENDIN;
        assert_restored(before, Termios::from(pending));
    }

    struct Output {
        master: File,
        // Keep pending output readable even after the child closes stdout.
        _slave: File,
        bytes: Vec<u8>,
        matched: usize,
    }

    impl Output {
        fn drain(&mut self) {
            let mut buf = [0; 4096];
            loop {
                match self.master.read(&mut buf) {
                    Ok(0) => panic!("unexpected EOF with output slave open"),
                    Ok(n) => self.bytes.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => panic!("reading terminal output: {e}"),
                }
            }
        }

        async fn until(&mut self, text: &str) {
            timeout(Duration::from_secs(8), async {
                loop {
                    self.drain();
                    if let Some(start) = self.bytes[self.matched..]
                        .windows(text.len())
                        .position(|window| window == text.as_bytes())
                    {
                        self.matched += start + text.len();
                        return;
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "missing {text:?} in {:?}",
                    String::from_utf8_lossy(&self.bytes)
                )
            });
        }
    }

    struct Viewer {
        child: Child,
        input: File,
        output: Option<Output>,
        tty: File,
        before: Termios,
        expect_reset: bool,
    }

    impl Viewer {
        fn start(app: &App, target: &str, flags: &[&str]) -> Self {
            let size = Winsize {
                ws_row: 12,
                ws_col: 90,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // Separate output lets us force a write failure and inspect stdin afterwards.
            let input = openpty(Some(&size), None).unwrap();
            let output = openpty(Some(&size), None).unwrap();
            for fd in [&input.master, &input.slave, &output.master, &output.slave] {
                fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
            }
            fcntl(&output.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
            let tty = File::from(input.slave);
            let before = tcgetattr(&tty).unwrap();
            let mut command = app.command(&["pane", "attach", target]);
            // Ignore the test runner's /dev/tty when measuring the viewer's size.
            // SAFETY: setsid is async-signal-safe and the closure captures no state.
            unsafe {
                command.pre_exec(|| nix::unistd::setsid().map(|_| ()).map_err(Into::into));
            }
            let child = command
                .args(flags)
                .stdin(tty.try_clone().unwrap())
                .stdout(File::from(output.slave.try_clone().unwrap()))
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            Self {
                child,
                input: input.master.into(),
                output: Some(Output {
                    master: output.master.into(),
                    _slave: output.slave.into(),
                    bytes: Vec::new(),
                    matched: 0,
                }),
                tty,
                before,
                expect_reset: false,
            }
        }

        async fn see(&mut self, text: &str) {
            self.output.as_mut().unwrap().until(text).await;
            let raw = tcgetattr(&self.tty).unwrap();
            assert!(
                !raw.local_flags
                    .intersects(LocalFlags::ICANON | LocalFlags::ECHO | LocalFlags::ISIG)
            );
        }

        async fn finish(mut self, success: bool) -> String {
            use tokio::io::AsyncReadExt;
            let status = timeout(Duration::from_secs(5), async {
                loop {
                    tokio::select! {
                        result = self.child.wait() => break result.unwrap(),
                        _ = sleep(Duration::from_millis(10)), if self.output.is_some() => {
                            self.output.as_mut().unwrap().drain();
                        }
                    }
                }
            })
            .await
            .unwrap();
            assert_restored(self.before, tcgetattr(&self.tty).unwrap());
            let mut stderr = String::new();
            self.child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .await
                .unwrap();
            assert_eq!(status.success(), success, "{status} {stderr}");
            if let Some(mut output) = self.output {
                output.drain();
                let screen = String::from_utf8_lossy(&output.bytes);
                let before_cleanup = screen
                    .strip_suffix("\x1b[0m\x1b[?25h\x1b[?1049l")
                    .unwrap_or_else(|| panic!("missing terminal cleanup in {screen:?}"));
                if self.expect_reset {
                    assert!(before_cleanup.ends_with("\x1b[?2048l"), "{screen:?}");
                } else {
                    assert!(!screen.contains("\x1b[?2048l"), "{screen:?}");
                }
            }
            stderr
        }
    }

    #[tokio::test]
    async fn nested_attach_probe() {
        let (app, ws) = App::start().await;
        let script = "stty raw -echo; printf connected; dd bs=1 count=3 of=keys 2>/dev/null; printf received; exec cat";
        let pane = app
            .run(&["pane", "spawn", &ws, "--", "sh", "-c", script])
            .await;
        let mut viewer = Viewer::start(&app, &pane, &["--take-size"]);
        viewer.see("\x1b[?2048$p").await;
        viewer.input.write_all(b"\x1b[?2048;2$y").unwrap();
        viewer.see("\x1b[?2048h").await;
        viewer.expect_reset = true;
        viewer
            .input
            .write_all(b"a\x1b[48;40;120;800;960t\x1b[48;4b")
            .unwrap();
        viewer.input.write_all(b"\x1b[48;12;").unwrap();
        sleep(Duration::from_millis(180)).await;
        viewer.input.write_all(b"c").unwrap();
        viewer.see("received").await;
        assert_eq!(std::fs::read(app.dir.path().join("keys")).unwrap(), b"abc");
        let before = app
            .rpc(
                json!({"action":"terminal.updates","pane_id":pane}),
                Uuid::new_v4(),
            )
            .await;
        assert_eq!(before["snapshot"]["cols"], 120);
        assert_eq!(before["snapshot"]["rows"], 40);
        viewer.input.write_all(b"\x1d").unwrap();
        viewer.finish(true).await;
        app.finish().await;
    }

    #[tokio::test]
    async fn nested_attach_disconnect() {
        use daedalus_proto::transport::{IpcListener, IpcStream};
        let (mut app, ws) = App::start().await;
        let pane = app
            .run(&[
                "pane",
                "spawn",
                &ws,
                "--",
                "sh",
                "-c",
                "stty raw -echo; printf connected; tee keys",
            ])
            .await;
        let daemon = std::mem::replace(&mut app.socket, app.dir.path().join("proxy.sock"));
        let mut listener = IpcListener::bind(&app.socket).await.unwrap();
        let mut viewer = Viewer::start(&app, &pane, &["--take-size"]);
        let mut client = listener.accept().await.unwrap();
        let mut upstream = IpcStream::connect(&daemon).await.unwrap();
        let relay =
            tokio::spawn(
                async move { tokio::io::copy_bidirectional(&mut client, &mut upstream).await },
            );
        viewer.see("connected").await;
        viewer.input.write_all(b"once").unwrap();
        viewer.see("once").await;
        relay.abort();
        let stderr = viewer.finish(false).await;
        let line = stderr.lines().last().unwrap();
        let args = shell_words::split(line).unwrap();
        assert_eq!(args[0], "daedalus-ctl");
        assert_eq!(args[1], "--socket");
        assert_eq!(args[2], app.socket.to_str().unwrap());
        assert_eq!(args[3], "--resume-attachment");
        assert_eq!(args[5..], ["pane", "attach", &pane]);
        let pin = &args[4];
        let instance = pin.split('.').nth(2).unwrap();
        let stale = pin.replace(instance, &Uuid::new_v4().to_string());
        assert!(!stderr.contains("--take-size"));
        let upstream_path = daemon.clone();
        let proxy = tokio::spawn(async move {
            for _ in 0..2 {
                let mut client = listener.accept().await.unwrap();
                let mut upstream = IpcStream::connect(&upstream_path).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
        });
        let rejected = Viewer::start(&app, &pane, &["--resume-attachment", &stale]);
        assert!(
            rejected
                .finish(false)
                .await
                .contains("another daemon instance")
        );
        let mut reopened = Viewer::start(&app, &pane, &["--resume-attachment", pin]);
        reopened.see("once").await;
        reopened.input.write_all(b"\x1d").unwrap();
        reopened.finish(true).await;
        proxy.abort();
        app.socket = daemon;
        assert_eq!(std::fs::read(app.dir.path().join("keys")).unwrap(), b"once");
        app.run(&["pane", "close", &pane]).await;
        let mut missing = Viewer::start(&app, &pane, &["--read-only"]);
        // Consume cleanup before finish to exercise the shared capture buffer.
        missing.output.as_mut().unwrap().until("\x1b[?1049l").await;
        let stderr = missing.finish(false).await;
        assert!(stderr.contains("pane not found"), "{stderr}");
        assert!(!stderr.contains("Reconnect"), "{stderr}");
        app.finish().await;
    }

    #[tokio::test]
    async fn attach_passive_shrink_clears_obsolete_rows() {
        let (app, ws) = App::start().await;
        let pane = app
            .run(&[
                "pane",
                "spawn",
                &ws,
                "--",
                "sh",
                "-c",
                r"printf '\033[12;1Hobsolete'; exec cat",
            ])
            .await;
        let mut passive = Viewer::start(&app, &pane, &["--read-only"]);
        passive.see("obsolete").await;
        let mut owner = Viewer::start(&app, &pane, &["--take-size"]);
        owner.see("obsolete").await;
        owner.input.write_all(b"\x1b[48;10;90;0;0t").unwrap();
        passive.see("\x1b[11;1H\x1b[J").await;
        for mut viewer in [owner, passive] {
            viewer.input.write_all(b"\x1d").unwrap();
            viewer.finish(true).await;
        }
        app.finish().await;
    }

    async fn stalled_request(
        stream: &mut daedalus_proto::transport::IpcStream,
        target: &str,
        take_size: bool,
    ) {
        use daedalus_proto::{
            ClientMessage, Request, ResponsePayload, ServerMessage, actions_v2::ActionRequest,
            read_frame, write_frame,
        };
        let Request { id, payload } = read_frame(stream).await.unwrap().unwrap();
        assert!(matches!(payload, ClientMessage::Ping));
        let info = serde_json::from_value(json!({"version":"1","vt_backend":"test","isolation_mode":"test","daemon_epoch":Uuid::new_v4()})).unwrap();
        write_frame(
            stream,
            &ServerMessage::Response {
                id,
                result: Ok(ResponsePayload::Pong(info)),
            },
        )
        .await
        .unwrap();
        let Request { payload, .. } = read_frame(stream).await.unwrap().unwrap();
        if target.starts_with('@') {
            assert!(matches!(payload, ClientMessage::ResolveShellAgent { .. }));
        } else {
            let ClientMessage::ExecuteActionV2(call) = payload else {
                panic!("expected terminal action")
            };
            assert!(matches!(
                (take_size, call.request),
                (true, ActionRequest::TakeResizeOwnership { .. })
                    | (false, ActionRequest::TerminalUpdates { after: None, .. })
            ));
        }
    }

    #[tokio::test]
    async fn attach_detaches_during_stalled_requests() {
        use daedalus_proto::{Request, read_frame, transport::IpcListener};
        let (mut app, _) = App::start().await;
        app.socket = app.dir.path().join("stalled.sock");
        let mut listener = IpcListener::bind(&app.socket).await.unwrap();
        let id = Uuid::new_v4().to_string();
        for (target, flags) in [("@review", &[][..]), (&id, &["--take-size"]), (&id, &[])] {
            let mut viewer = Viewer::start(&app, target, flags);
            timeout(Duration::from_secs(5), async {
                let mut stream = listener.accept().await.unwrap();
                stalled_request(&mut stream, target, flags.contains(&"--take-size")).await;
                viewer.input.write_all(b"\x1d").unwrap();
                viewer.finish(true).await;
                assert!(
                    read_frame::<_, Request>(&mut stream)
                        .await
                        .unwrap()
                        .is_none()
                );
            })
            .await
            .expect("detach must not wait for a daemon response");
        }
        app.finish().await;
    }

    #[tokio::test]
    async fn attach_delayed_peer_reports_only_unconfirmed_input() {
        use daedalus_proto::{Request, read_frame, transport::IpcListener};
        let (mut app, _) = App::start().await;
        app.socket = app.dir.path().join("slow.sock");
        let mut listener = IpcListener::bind(&app.socket).await.unwrap();
        let id = Uuid::new_v4().to_string();
        for (keys, success) in [
            (b"\x1d".as_slice(), true),
            (b"a\x1d", false),
            (b"\x1b[?2048;1$y\x1b[48;40;120;0;0t\x1d", true),
            (b"\x1b[48;40;120;0;0tx\x1d", false),
        ] {
            let mut viewer = Viewer::start(&app, &id, &[]);
            timeout(Duration::from_secs(5), async {
                let mut stream = listener.accept().await.unwrap();
                stalled_request(&mut stream, &id, false).await;
                viewer.input.write_all(keys).unwrap();
                // Hold the first update past the 150 ms input drain deadline.
                sleep(Duration::from_millis(200)).await;
                let stderr = viewer.finish(success).await;
                if success {
                    assert!(stderr.is_empty(), "{stderr}");
                } else {
                    assert!(stderr.contains("input delivery is uncertain"), "{stderr}");
                }
                assert!(
                    read_frame::<_, Request>(&mut stream)
                        .await
                        .unwrap()
                        .is_none()
                );
            })
            .await
            .unwrap();
        }
        app.finish().await;
    }

    #[tokio::test]
    async fn attach_checks_tty_and_flags_before_connecting() {
        let dir = TempDir::new().unwrap();
        for (flags, reason) in [
            (&[][..], "requires a terminal"),
            (&["--read-only", "--take-size"], "cannot be used with"),
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
                .arg("--socket")
                .arg(dir.path().join("missing"))
                .args(["pane", "attach", "@agent"])
                .args(flags)
                .output()
                .await
                .unwrap();
            assert!(!output.status.success());
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(reason), "{stderr}");
        }
    }

    #[tokio::test]
    async fn attach_preserves_owner() {
        let (app, ws) = App::start().await;
        let pane = app
            .run(&[
                "pane",
                "spawn",
                &ws,
                "--",
                "sh",
                "-c",
                "printf ready; exec cat",
            ])
            .await;
        let mut first = Viewer::start(&app, &pane, &["--take-size"]);
        first.see("ready").await;
        let query = json!({"action":"terminal.updates","pane_id":pane});
        let observer = Uuid::new_v4();
        let before = app.rpc(query.clone(), observer).await;
        assert!(before["resize_owner"].is_string());
        assert_eq!(before["snapshot"]["cols"], 90);
        for flags in [&["--read-only"][..], &[]] {
            let mut second = Viewer::start(&app, &pane, flags);
            second.see("ready").await;
            if !flags.is_empty() {
                second
                    .input
                    .write_all(b"\x1b[?2048;1$y\x1b[48;40;120;0;0tignored\r")
                    .unwrap();
            }
            second.input.write_all(b"\x1d").unwrap();
            second.finish(true).await;
            let after = app.rpc(query.clone(), observer).await;
            assert_eq!(after["resize_owner"], before["resize_owner"]);
            assert_eq!(after["snapshot"]["cols"], 90);
            assert!(!app.run(&["pane", "read", &pane]).await.contains("ignored"));
        }
        first.input.write_all(b"\x1d").unwrap();
        first.finish(true).await;
        app.finish().await;
    }

    #[tokio::test]
    async fn attach_detaches() {
        let (app, ws) = App::start().await;
        let script = r"stty raw -echo; printf connected; dd bs=1 count=2 of=keys 2>/dev/null; printf received; exec cat";
        let pane = app
            .run(&["pane", "spawn", &ws, "--", "sh", "-c", script])
            .await;
        let mut viewer = Viewer::start(&app, &pane, &[]);
        viewer.see("connected").await;
        viewer.input.write_all(b"a\x03").unwrap();
        viewer.see("received").await;
        viewer.input.write_all(b"last\x1dignored").unwrap();
        viewer.finish(true).await;
        assert_eq!(
            std::fs::read(app.dir.path().join("keys")).unwrap(),
            b"a\x03"
        );
        let mut broken = Viewer::start(&app, &pane, &[]);
        broken.see("receivedlast").await;
        assert!(!app.run(&["pane", "read", &pane]).await.contains("ignored"));
        drop(broken.output.take());
        app.run(&["pane", "send", &pane, "live"]).await;
        broken.finish(false).await;
        let mut last = Viewer::start(&app, &pane, &[]);
        last.see("live").await;
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(last.child.id().unwrap() as i32),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        last.finish(false).await;
        app.finish().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn attach_alias() {
        let (app, ws) = App::start().await;
        std::fs::write(app.dir.path().join(".bashrc"), "PS1='fixture_ready> '\n").unwrap();
        let home = format!("HOME={}", app.dir.path().display());
        let pane = app
            .run(&[
                "pane",
                "spawn",
                &ws,
                "--role",
                "agent",
                "--shell",
                "/bin/bash",
                "--env",
                &home,
            ])
            .await;
        timeout(Duration::from_secs(5), async {
            while !app
                .run(&["pane", "read", &pane])
                .await
                .contains("fixture_ready>")
            {
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        app.run(&[
            "agent",
            "start",
            "review",
            "--pane",
            &pane,
            "--timeout-ms",
            "3000",
            "--",
            "/bin/sh",
            "-c",
            r"printf '\033]7501;state=idle\007\nattached\n'; read x; :",
        ])
        .await;
        for flags in [&["--read-only"][..], &[]] {
            let mut viewer = Viewer::start(&app, "@review", flags);
            viewer.see("attached").await;
            viewer.input.write_all(b"\x1d").unwrap();
            viewer.finish(true).await;
        }
        app.finish().await;
    }
}
