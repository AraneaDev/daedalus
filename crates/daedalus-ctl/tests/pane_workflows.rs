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
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "detector_rule_version_updates_a_running_agent",
                "--nocapture",
            ])
            .env(CHILD, dir.path())
            .env("DAEDALUS_CONFIG", dir.path().join("config.toml"))
            .status()
            .await
            .unwrap();
        assert!(status.success());
        assert!(dir.path().join("providers.cache.json").is_file());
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
