#[cfg(unix)]
use daedalus_proto::transport::IpcStream;
#[cfg(unix)]
use daedalus_proto::{
    AgentState, ClientMessage, FailureTrace, Request, ResponsePayload, ServerMessage, WorkspaceId,
    WorkspaceInfo, read_frame, write_frame,
};
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::{IsolationMode, Supervisor};
use tempfile::TempDir;
use tokio::process::Command;
use tokio::sync::oneshot;

fn test_supervisor() -> Supervisor {
    #[cfg(windows)]
    {
        Supervisor::with_mode(IsolationMode::WindowsProcessTree)
    }
    #[cfg(not(windows))]
    {
        Supervisor::with_mode(IsolationMode::PgidFallback)
    }
}

#[tokio::test]
async fn cli_widget_crud_and_workspace_round_trip() {
    let dir = TempDir::new().unwrap();
    let checkout = dir.path().join("checkout");
    let other = dir.path().join("other");
    std::fs::create_dir_all(&checkout).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let sock = dir.path().join("test.sock");
    let server = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    async fn cli(socket: &std::path::Path, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
            .arg("--socket")
            .arg(socket)
            .args(args)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    let base = cli(
        &sock,
        &[
            "workspace",
            "create",
            "API",
            "--dir",
            checkout.to_str().unwrap(),
        ],
    )
    .await;
    let target = cli(
        &sock,
        &[
            "workspace",
            "create",
            "Backup",
            "--dir",
            other.to_str().unwrap(),
        ],
    )
    .await;
    let base = base.trim();
    let target = target.trim();
    let listed: serde_json::Value =
        serde_json::from_str(&cli(&sock, &["workspace", "list", "--json"]).await).unwrap();
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|ws| {
        ws["id"] == base
            && ws["name"] == "API"
            && ws["pane_ids"] == serde_json::json!([])
            && ws.get("injected_env").is_none()
    }));
    assert!(listed.iter().any(|ws| ws["id"] == target));

    let template = dir.path().join("git-widget.toml");
    cli(
        &sock,
        &[
            "widget",
            "template",
            "export",
            "git-worktree",
            "--file",
            template.to_str().unwrap(),
        ],
    )
    .await;
    cli(
        &sock,
        &[
            "widget",
            "template",
            "validate",
            "--file",
            template.to_str().unwrap(),
        ],
    )
    .await;
    cli(
        &sock,
        &[
            "widget",
            "create",
            "branch",
            "--template",
            "git-worktree",
            "--workspace",
            base,
        ],
    )
    .await;
    cli(
        &sock,
        &[
            "widget",
            "duplicate",
            "branch",
            "review",
            "--workspace",
            base,
        ],
    )
    .await;
    cli(
        &sock,
        &["widget", "move", "review", "1", "--workspace", base],
    )
    .await;
    cli(
        &sock,
        &["widget", "pin", "review", "--unpin", "--workspace", base],
    )
    .await;
    let portable = checkout.join(".daedalus-workspace.toml");
    cli(
        &sock,
        &[
            "workspace",
            "export",
            "--workspace",
            base,
            "--file",
            portable.to_str().unwrap(),
        ],
    )
    .await;
    cli(
        &sock,
        &["workspace", "import", "--repo", "--workspace", base],
    )
    .await;
    cli(
        &sock,
        &[
            "workspace",
            "import",
            "--file",
            portable.to_str().unwrap(),
            "--workspace",
            target,
            "--dry-run",
            "--json",
        ],
    )
    .await;
    assert_eq!(
        cli(&sock, &["widget", "list", "--workspace", target, "--json"])
            .await
            .trim(),
        "[]"
    );
    cli(
        &sock,
        &[
            "workspace",
            "import",
            "--file",
            portable.to_str().unwrap(),
            "--workspace",
            target,
        ],
    )
    .await;
    let original = cli(&sock, &["workspace", "export", "--workspace", base]).await;
    assert_eq!(
        cli(&sock, &["workspace", "export", "--workspace", target]).await,
        original
    );
    cli(
        &sock,
        &[
            "widget",
            "edit",
            "branch",
            "--name",
            "Local branch",
            "--workspace",
            base,
        ],
    )
    .await;
    std::fs::write(
        &portable,
        original.replace("name = \"API\"", "name = \"Shared API\""),
    )
    .unwrap();
    let applied = cli(
        &sock,
        &["workspace", "update", "--workspace", base, "--json"],
    )
    .await;
    assert!(applied.contains("Shared API"));
    assert!(applied.contains("Local branch"));
    let fresh = dir.path().join("fresh");
    std::fs::create_dir(&fresh).unwrap();
    let imported = cli(
        &sock,
        &[
            "workspace",
            "import",
            "--new",
            fresh.to_str().unwrap(),
            "--file",
            portable.to_str().unwrap(),
        ],
    )
    .await;
    let imported_widgets = cli(&sock, &["widget", "list", "--workspace", imported.trim()]).await;
    assert!(imported_widgets.contains("Git Worktree"));

    #[cfg(unix)]
    {
        let command = dir.path().join("command-widget.toml");
        std::fs::write(
            &command,
            r#"
version = 1
[template]
id = "cwd"
name = "Checkout location"
[[template.definition.sources]]
id = "main"
kind = "command"
[template.definition.sources.command]
argv = ["sh", "-c", "pwd"]
[template.definition.sources.refresh]
interval_seconds = 1
[template.definition.sources.output]
kind = "text"
[[template.definition.display.summary]]
source = "main"
field = "text"
"#,
        )
        .unwrap();
        let path = command.to_str().unwrap();
        let preview = cli(
            &sock,
            &[
                "widget",
                "preview",
                "--file",
                path,
                "--workspace",
                imported.trim(),
            ],
        )
        .await;
        assert!(preview.contains(fresh.to_str().unwrap()));
        cli(
            &sock,
            &[
                "widget",
                "create",
                "cwd",
                "--file",
                path,
                "--workspace",
                imported.trim(),
            ],
        )
        .await;
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let results = cli(
                    &sock,
                    &["widget", "results", "--workspace", imported.trim()],
                )
                .await;
                if results.contains(fresh.to_str().unwrap()) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("timer refreshes the command in the imported workspace");
    }
    shutdown.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn cli_smoke_ping_workspace_and_pane_lifecycle() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let bin = env!("CARGO_BIN_EXE_daedalus-ctl");

    let ping = Command::new(bin)
        .args(["--socket", sock.to_str().unwrap(), "ping"])
        .output()
        .await
        .unwrap();
    assert!(ping.status.success());
    let ping_out = String::from_utf8_lossy(&ping.stdout);
    assert!(ping_out.contains("daedalusd v"));

    let create = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "workspace",
            "create",
            "smoke",
            "--dir",
            dir.path().to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(create.status.success());
    let ws_id = String::from_utf8_lossy(&create.stdout).trim().to_string();

    #[cfg(unix)]
    let shell_bin = "/bin/bash";
    #[cfg(windows)]
    let shell_bin = "cmd.exe";

    let spawn = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "pane",
            "spawn",
            &ws_id,
            "--role",
            "agent",
            "--shell",
            shell_bin,
        ])
        .output()
        .await
        .unwrap();
    assert!(spawn.status.success());
    let pane_id = String::from_utf8_lossy(&spawn.stdout).trim().to_string();

    #[cfg(unix)]
    {
        let send = Command::new(bin)
            .args([
                "--socket",
                sock.to_str().unwrap(),
                "pane",
                "send",
                &pane_id,
                "echo SMOKE_OK",
                "--newline",
            ])
            .output()
            .await
            .unwrap();
        assert!(send.status.success());

        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }

    let snap = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "pane",
            "snapshot",
            &pane_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(snap.status.success());
    #[cfg(unix)]
    assert!(String::from_utf8_lossy(&snap.stdout).contains("SMOKE_OK"));

    let status_pub = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "status",
            "publish",
            "--source",
            "phrourion",
            "--dir",
            dir.path().to_str().unwrap(),
            "--level",
            "warn",
            "--label",
            "2 dirty",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        status_pub.status.success(),
        "status publish failed: {}",
        String::from_utf8_lossy(&status_pub.stderr)
    );

    let ws_list = Command::new(bin)
        .args(["--socket", sock.to_str().unwrap(), "workspace", "list"])
        .output()
        .await
        .unwrap();
    assert!(ws_list.status.success());
    let ws_list_out = String::from_utf8_lossy(&ws_list.stdout);
    assert!(ws_list_out.contains(&ws_id));
    assert!(ws_list_out.contains("smoke"));
    assert!(ws_list_out.contains("phrourion:2 dirty"));

    let wt_list = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "worktree",
            "list",
            "--dir",
            dir.path().to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(wt_list.status.success());

    let run_pane = |args: Vec<&str>| {
        let mut cmd = Command::new(bin);
        cmd.arg("--socket").arg(&sock).arg("pane").args(args);
        async move { cmd.output().await.unwrap() }
    };
    let resized = run_pane(vec!["resize", &pane_id, "50", "7"]).await;
    assert!(resized.status.success());
    let snapshot = run_pane(vec!["snapshot", &pane_id]).await;
    assert!(snapshot.status.success());
    assert_eq!(String::from_utf8_lossy(&snapshot.stdout).lines().count(), 7);
    let trace = run_pane(vec!["trace", &pane_id]).await;
    assert!(trace.status.success());
    assert_eq!(
        String::from_utf8_lossy(&trace.stdout).trim(),
        "no failure trace"
    );
    let closed = run_pane(vec!["close", &pane_id]).await;
    assert!(closed.status.success());
    assert_eq!(
        String::from_utf8_lossy(&closed.stdout).trim(),
        format!("closed {pane_id}")
    );
    assert!(!run_pane(vec!["snapshot", &pane_id]).await.status.success());

    let close = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "workspace",
            "close",
            &ws_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(close.status.success());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

async fn run_git(repo: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn close_linked_group_cli_preview_cancellation_and_confirmation() {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let linked = dir.path().join("linked");
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init", "-b", "main"]).await;
    run_git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    )
    .await;
    run_git(
        &repo,
        &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
    )
    .await;
    let socket = dir.path().join("test.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel::<()>();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let workspace = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
        command
            .arg("--socket")
            .arg(&socket)
            .arg("workspace")
            .kill_on_drop(true);
        command
    };
    let mut ids = Vec::new();
    for (name, root) in [("primary", &repo), ("topic", &linked)] {
        let out = workspace()
            .args(["create", name, "--dir"])
            .arg(root)
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        ids.push(String::from_utf8(out.stdout).unwrap().trim().to_owned());
    }
    let close = ["close", ids[0].as_str(), "--group"];
    let preview = workspace()
        .args(close)
        .arg("--preview")
        .output()
        .await
        .unwrap();
    assert!(preview.status.success(), "{preview:?}");
    let review = String::from_utf8(preview.stdout).unwrap();
    assert!(ids.iter().all(|id| review.contains(id)));
    let cancel = workspace()
        .args(close)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(!cancel.status.success());
    assert!(String::from_utf8_lossy(&cancel.stderr).contains("cancelled"));
    let mut confirm = workspace()
        .args(close)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    confirm
        .stdin
        .take()
        .unwrap()
        .write_all(b"close\n")
        .await
        .unwrap();
    let result = confirm.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{result:?}");
    let list = workspace().args(["list", "--json"]).output().await.unwrap();
    assert_eq!(String::from_utf8(list.stdout).unwrap().trim(), "[]");
    assert!(linked.is_dir());
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn cli_smoke_worktree_create_list_and_compose_down() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let repo = dir.path().join("repo");
    let worktrees_dir = dir.path().join("worktrees");
    tokio::fs::create_dir_all(&repo).await.unwrap();

    run_git(&repo, &["init"]).await;
    // Keep the byte-exact checkout assertion independent of the host's Git defaults.
    run_git(&repo, &["config", "core.autocrlf", "false"]).await;
    run_git(&repo, &["config", "user.name", "Smoke Test"]).await;
    run_git(&repo, &["config", "user.email", "smoke@example.com"]).await;
    tokio::fs::write(repo.join("README.md"), b"smoke\n")
        .await
        .unwrap();
    run_git(&repo, &["add", "README.md"]).await;
    run_git(&repo, &["commit", "-m", "initial"]).await;

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    server.set_worktrees_dir(worktrees_dir);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let bin = env!("CARGO_BIN_EXE_daedalus-ctl");

    let wt_list_initial = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "worktree",
            "list",
            "--dir",
            repo.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(wt_list_initial.status.success());
    let initial_out = String::from_utf8_lossy(&wt_list_initial.stdout);
    assert!(initial_out.contains("[primary]"));

    let exact = dir.path().join("chosen checkout");
    let reviewed = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "worktree",
            "create",
            "feat/selected",
            "--dir",
            repo.to_str().unwrap(),
            "--base",
            "HEAD",
            "--path",
            exact.to_str().unwrap(),
            "--env",
            "CUSTOM_VAR=test",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        reviewed.status.success(),
        "{}",
        String::from_utf8_lossy(&reviewed.stderr)
    );
    assert!(!String::from_utf8_lossy(&reviewed.stdout).trim().is_empty());
    assert_eq!(std::fs::read(exact.join("README.md")).unwrap(), b"smoke\n");

    let wt_create = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "worktree",
            "create",
            "feat/smoke",
            "--dir",
            repo.to_str().unwrap(),
            "--env",
            "CUSTOM_VAR=abc",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        wt_create.status.success(),
        "worktree create failed: {}",
        String::from_utf8_lossy(&wt_create.stderr)
    );
    let wt_ws_id = String::from_utf8_lossy(&wt_create.stdout)
        .trim()
        .to_string();
    assert!(!wt_ws_id.is_empty());

    let wt_list_after = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "worktree",
            "list",
            "--dir",
            repo.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(wt_list_after.status.success());
    assert!(String::from_utf8_lossy(&wt_list_after.stdout).contains("feat/smoke"));

    let status_pub = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "status",
            "publish",
            "--workspace",
            &wt_ws_id,
            "--source",
            "cassandra",
            "--level",
            "error",
            "--label",
            "retry 1/3",
            "--detail",
            "rate limit",
        ])
        .output()
        .await
        .unwrap();
    assert!(status_pub.status.success());

    let ws_list = Command::new(bin)
        .args(["--socket", sock.to_str().unwrap(), "workspace", "list"])
        .output()
        .await
        .unwrap();
    assert!(ws_list.status.success());
    let ws_list_out = String::from_utf8_lossy(&ws_list.stdout);
    assert!(ws_list_out.contains(&wt_ws_id));
    assert!(ws_list_out.contains("branch=feat/smoke"));
    assert!(ws_list_out.contains("cassandra:retry 1/3"));

    let close = Command::new(bin)
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "workspace",
            "close",
            &wt_ws_id,
            "--compose-down",
        ])
        .output()
        .await
        .unwrap();
    assert!(close.status.success());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[cfg(unix)]
async fn list_workspaces_rpc(sock: &std::path::Path) -> Vec<WorkspaceInfo> {
    let mut stream = IpcStream::connect(sock).await.unwrap();
    let req = Request {
        id: 1,
        payload: ClientMessage::ListWorkspaces,
    };
    write_frame(&mut stream, &req).await.unwrap();
    loop {
        let msg: ServerMessage = read_frame(&mut stream).await.unwrap().unwrap();
        if let ServerMessage::Response { id: 1, result } = msg {
            match result.unwrap() {
                ResponsePayload::Workspaces(list) => return list,
                other => panic!("unexpected response: {other:?}"),
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cli_smoke_v0_0_3_agent_state_failure_trace_status_presets_and_worktree_cleanup() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let repo = dir.path().join("repo");
    let worktrees_dir = dir.path().join("worktrees");
    tokio::fs::create_dir_all(&repo).await.unwrap();

    run_git(&repo, &["init", "-b", "main"]).await;
    run_git(&repo, &["config", "user.name", "Smoke Test"]).await;
    run_git(&repo, &["config", "user.email", "smoke@example.com"]).await;
    tokio::fs::write(repo.join("README.md"), b"smoke\n")
        .await
        .unwrap();
    run_git(&repo, &["add", "README.md"]).await;
    run_git(&repo, &["commit", "-m", "initial"]).await;

    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    server.set_worktrees_dir(worktrees_dir.clone());

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let bin = env!("CARGO_BIN_EXE_daedalus-ctl");
    let sock_str = sock.to_str().unwrap();

    // Create clean secondary worktree workspace
    let wt_create = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "worktree",
            "create",
            "feat/cleanup",
            "--dir",
            repo.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(
        wt_create.status.success(),
        "worktree create failed: {}",
        String::from_utf8_lossy(&wt_create.stderr)
    );
    let wt_ws_id = String::from_utf8_lossy(&wt_create.stdout)
        .trim()
        .to_string();
    let wt_ws_uuid: uuid::Uuid = wt_ws_id.parse().unwrap();

    let workspaces = list_workspaces_rpc(&sock).await;
    let wt_ws = workspaces
        .iter()
        .find(|ws| ws.id == WorkspaceId(wt_ws_uuid))
        .expect("created worktree workspace should exist");
    let wt_path = wt_ws.root_dir.clone();
    assert!(wt_path.exists());

    // Spawn an agent pane and exercise `agent-state set` via --pane, --workspace, and default cwd
    let spawn_agent = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "pane",
            "spawn",
            &wt_ws_id,
            "--role",
            "agent",
            "--shell",
            "/bin/bash",
        ])
        .output()
        .await
        .unwrap();
    assert!(spawn_agent.status.success());
    let agent_pane_id = String::from_utf8_lossy(&spawn_agent.stdout)
        .trim()
        .to_string();

    let set_waiting = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "agent-state",
            "set",
            "waiting",
            "--pane",
            &agent_pane_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(
        set_waiting.status.success(),
        "agent-state set waiting failed: {}",
        String::from_utf8_lossy(&set_waiting.stderr)
    );
    let workspaces = list_workspaces_rpc(&sock).await;
    let agent_summary = workspaces
        .iter()
        .find(|ws| ws.id == WorkspaceId(wt_ws_uuid))
        .unwrap()
        .panes
        .iter()
        .find(|p| p.id.to_string() == agent_pane_id)
        .unwrap();
    assert_eq!(
        agent_summary.agent_state,
        Some(AgentState::WaitingForApproval)
    );

    let set_thinking = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "agent-state",
            "set",
            "thinking",
            "--workspace",
            &wt_ws_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(set_thinking.status.success());
    let workspaces = list_workspaces_rpc(&sock).await;
    let agent_summary = workspaces
        .iter()
        .find(|ws| ws.id == WorkspaceId(wt_ws_uuid))
        .unwrap()
        .panes
        .iter()
        .find(|p| p.id.to_string() == agent_pane_id)
        .unwrap();
    assert_eq!(agent_summary.agent_state, Some(AgentState::Thinking));

    // Default cwd fallback when neither --pane, --workspace, nor --dir is passed
    let set_idle_cwd = Command::new(bin)
        .current_dir(&wt_path)
        .args(["--socket", sock_str, "agent-state", "set", "idle"])
        .output()
        .await
        .unwrap();
    assert!(
        set_idle_cwd.status.success(),
        "agent-state set idle from cwd failed: {}",
        String::from_utf8_lossy(&set_idle_cwd.stderr)
    );
    let workspaces = list_workspaces_rpc(&sock).await;
    let agent_summary = workspaces
        .iter()
        .find(|ws| ws.id == WorkspaceId(wt_ws_uuid))
        .unwrap()
        .panes
        .iter()
        .find(|p| p.id.to_string() == agent_pane_id)
        .unwrap();
    assert_eq!(agent_summary.agent_state, Some(AgentState::Idle));

    // Exercise `status publish --preset phrourion` and `status clear`
    let pub_phr = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "status",
            "publish",
            "--preset",
            "phrourion",
            "--dir",
            wt_path.to_str().unwrap(),
            "--level",
            "warn",
            "--label",
            "1 dirty",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        pub_phr.status.success(),
        "status publish --preset phrourion failed: {}",
        String::from_utf8_lossy(&pub_phr.stderr)
    );

    let ws_list = Command::new(bin)
        .args(["--socket", sock_str, "workspace", "list"])
        .output()
        .await
        .unwrap();
    assert!(ws_list.status.success());
    assert!(String::from_utf8_lossy(&ws_list.stdout).contains("phrourion:1 dirty"));

    let clear_phr = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "status",
            "clear",
            "phrourion",
            "--dir",
            wt_path.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(
        clear_phr.status.success(),
        "status clear phrourion failed: {}",
        String::from_utf8_lossy(&clear_phr.stderr)
    );

    let ws_list_after_clear = Command::new(bin)
        .args(["--socket", sock_str, "workspace", "list"])
        .output()
        .await
        .unwrap();
    assert!(ws_list_after_clear.status.success());
    assert!(!String::from_utf8_lossy(&ws_list_after_clear.stdout).contains("phrourion:"));

    // Also test `status clear --preset cassandra --workspace <id>`
    let pub_cas = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "status",
            "publish",
            "--preset",
            "cassandra",
            "--workspace",
            &wt_ws_id,
            "--level",
            "info",
            "--label",
            "running",
        ])
        .output()
        .await
        .unwrap();
    assert!(pub_cas.status.success());

    let clear_cas = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "status",
            "clear",
            "--preset",
            "cassandra",
            "--workspace",
            &wt_ws_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(clear_cas.status.success());
    let workspaces = list_workspaces_rpc(&sock).await;
    let wt_ws = workspaces
        .iter()
        .find(|ws| ws.id == WorkspaceId(wt_ws_uuid))
        .unwrap();
    assert!(wt_ws.external_statuses.is_empty());

    // Exercise `failure-trace` before and after a failing command in a runner pane
    let spawn_runner = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "pane",
            "spawn",
            &wt_ws_id,
            "--role",
            "runner",
            "--shell",
            "/bin/bash",
        ])
        .output()
        .await
        .unwrap();
    assert!(spawn_runner.status.success());
    let runner_pane_id = String::from_utf8_lossy(&spawn_runner.stdout)
        .trim()
        .to_string();

    let empty_trace_json = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "failure-trace",
            &runner_pane_id,
            "--json",
        ])
        .output()
        .await
        .unwrap();
    assert!(empty_trace_json.status.success());
    assert_eq!(
        String::from_utf8_lossy(&empty_trace_json.stdout).trim(),
        "null"
    );

    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let send_fail = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "pane",
            "send",
            &runner_pane_id,
            "sh -c 'echo FAIL_SMOKE; exit 17'",
            "--newline",
        ])
        .output()
        .await
        .unwrap();
    assert!(send_fail.status.success());

    let mut captured_trace: Option<FailureTrace> = None;
    for _ in 0..30 {
        let out = Command::new(bin)
            .args([
                "--socket",
                sock_str,
                "failure-trace",
                &runner_pane_id,
                "--json",
            ])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        if stdout.trim() != "null" {
            captured_trace = Some(serde_json::from_str(stdout.trim()).unwrap());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let trace = captured_trace.expect("expected failure trace after exiting 17");
    assert_eq!(trace.exit_code, 17);
    assert!(trace.output.contains("FAIL_SMOKE"));
    assert_eq!(trace.git_branch.as_deref(), Some("feat/cleanup"));

    let plain_trace = Command::new(bin)
        .args(["--socket", sock_str, "failure-trace", &runner_pane_id])
        .output()
        .await
        .unwrap();
    assert!(plain_trace.status.success());
    let plain_out = String::from_utf8_lossy(&plain_trace.stdout);
    assert!(plain_out.contains("exit_code: 17"));
    assert!(plain_out.contains("git_branch: feat/cleanup"));
    assert!(plain_out.contains("FAIL_SMOKE"));

    // Exercise `workspace close --remove-worktree` on clean worktree
    let close_clean = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "workspace",
            "close",
            &wt_ws_id,
            "--remove-worktree",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        close_clean.status.success(),
        "workspace close --remove-worktree failed: {}",
        String::from_utf8_lossy(&close_clean.stderr)
    );
    assert!(!wt_path.exists(), "worktree directory should be removed");
    assert!(
        !list_workspaces_rpc(&sock)
            .await
            .iter()
            .any(|ws| ws.id == WorkspaceId(wt_ws_uuid))
    );

    // Exercise dirty worktree rejection without --force and cleanup with --force
    let dirty_create = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "worktree",
            "create",
            "feat/dirty",
            "--dir",
            repo.to_str().unwrap(),
        ])
        .output()
        .await
        .unwrap();
    assert!(dirty_create.status.success());
    let dirty_ws_id = String::from_utf8_lossy(&dirty_create.stdout)
        .trim()
        .to_string();
    let dirty_ws_uuid: uuid::Uuid = dirty_ws_id.parse().unwrap();
    let dirty_path = list_workspaces_rpc(&sock)
        .await
        .into_iter()
        .find(|ws| ws.id == WorkspaceId(dirty_ws_uuid))
        .unwrap()
        .root_dir;
    tokio::fs::write(dirty_path.join("untracked.txt"), b"dirty\n")
        .await
        .unwrap();

    let close_dirty_no_force = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "workspace",
            "close",
            &dirty_ws_id,
            "--remove-worktree",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        !close_dirty_no_force.status.success(),
        "dirty worktree close without --force should fail"
    );
    assert!(dirty_path.exists());

    let close_dirty_force = Command::new(bin)
        .args([
            "--socket",
            sock_str,
            "workspace",
            "close",
            &dirty_ws_id,
            "--remove-worktree",
            "--force",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        close_dirty_force.status.success(),
        "dirty worktree close with --force failed: {}",
        String::from_utf8_lossy(&close_dirty_force.stderr)
    );
    assert!(!dirty_path.exists());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn authenticated_cli_runs_manifest_actions_through_legacy_and_v2() {
    use daedalus_proto::actions_v2::{
        ActionCall, ActionReply, ActionRequest, ActionValue, EventPage,
    };
    use daedalus_proto::{PaneRole, ResponsePayload, WorkspaceId};

    let dir = TempDir::new().unwrap();
    let runtime = dir.path().join("runtime");
    let ws_dir = dir.path().join("ws");
    tokio::fs::create_dir_all(&ws_dir).await.unwrap();
    #[cfg(unix)]
    let runner = ["/bin/sh", "-c", "echo CLI_RUNNER_READY; exec /bin/sh"];
    #[cfg(windows)]
    let runner = ["cmd.exe", "/Q", "/K", "echo CLI_RUNNER_READY"];
    let runner = serde_json::to_string(&runner).unwrap();
    tokio::fs::write(
        ws_dir.join(".daedalus.toml"),
        format!(
            r#"
[runner]
command = {runner}

[[actions]]
id = "runner-ok"
label = "Run Marker"
target = "runner"
command = "echo CLI_ACTION_OK"
shortcut = "Ctrl+R"
"#
        ),
    )
    .await
    .unwrap();

    let server = DaemonServer::bind_with_auth(
        std::path::PathBuf::from("tcp://127.0.0.1:0"),
        runtime,
        None,
        None,
        test_supervisor(),
        Some("cli-secret-token".into()),
    )
    .await
    .unwrap();
    let endpoint = server.socket_path();
    let endpoint_str = endpoint.to_string_lossy().to_string();

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    let bin = env!("CARGO_BIN_EXE_daedalus-ctl");
    let authenticated = || {
        let mut command = Command::new(bin);
        command.args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
        ]);
        command
    };

    let unauth_ping = Command::new(bin)
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .args(["--socket", &endpoint_str, "ping"])
        .output()
        .await
        .unwrap();
    assert!(
        !unauth_ping.status.success(),
        "ping without --auth-token should be rejected"
    );

    let bad_auth_ping = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "wrong-token",
            "ping",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        !bad_auth_ping.status.success(),
        "ping with wrong --auth-token should be rejected"
    );

    let ok_ping = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
            "ping",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        ok_ping.status.success(),
        "authenticated ping failed: {}",
        String::from_utf8_lossy(&ok_ping.stderr)
    );

    let create_ws = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
            "workspace",
            "create",
            "action-smoke",
            "--dir",
            ws_dir.to_str().unwrap(),
            "--provision",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        create_ws.status.success(),
        "workspace create failed: {}",
        String::from_utf8_lossy(&create_ws.stderr)
    );
    let ws_id = String::from_utf8_lossy(&create_ws.stdout)
        .trim()
        .to_string();

    let workspace_id = WorkspaceId(ws_id.parse().unwrap());
    let state_call = ActionCall {
        request_id: None,
        session_id: None,
        request: ActionRequest::WorkspaceState { workspace_id },
    };
    let state_file = dir.path().join("workspace-state.json");
    std::fs::write(&state_file, serde_json::to_vec(&state_call).unwrap()).unwrap();
    let state = authenticated()
        .args(["rpc", "run", "--file"])
        .arg(&state_file)
        .output()
        .await
        .unwrap();
    assert!(state.status.success(), "{state:?}");
    let state: ActionReply = serde_json::from_slice(&state.stdout).unwrap();
    let ActionValue::Rpc(state) = state.result else {
        panic!("expected typed workspace state");
    };
    let ResponsePayload::WorkspaceResolved(workspace) = *state else {
        panic!("expected the provisioned workspace");
    };
    let runners: Vec<_> = workspace
        .panes
        .iter()
        .filter(|pane| pane.role == PaneRole::Runner)
        .collect();
    let [runner] = runners.as_slice() else {
        panic!("expected one provisioned Runner: {runners:?}");
    };
    let pane_id = runner.id.to_string();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let snapshot = authenticated()
                .args(["pane", "snapshot", &pane_id])
                .output()
                .await
                .unwrap();
            assert!(snapshot.status.success(), "{snapshot:?}");
            if String::from_utf8_lossy(&snapshot.stdout)
                .lines()
                .any(|line| line.trim() == "CLI_RUNNER_READY")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the configured manifest Runner did not start");

    let list_json = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
            "action",
            "list",
            "--dir",
            ws_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        list_json.status.success(),
        "action list --json failed: {}",
        String::from_utf8_lossy(&list_json.stderr)
    );
    let parsed_actions: Vec<daedalus_proto::CustomAction> =
        serde_json::from_slice(&list_json.stdout).expect("valid JSON CustomAction array");
    assert_eq!(
        parsed_actions,
        vec![daedalus_proto::CustomAction {
            id: "runner-ok".to_string(),
            label: "Run Marker".to_string(),
            target: daedalus_proto::PaneRole::Runner,
            command: "echo CLI_ACTION_OK".to_string(),
            shortcut: Some("Ctrl+R".to_string()),
        }]
    );

    let list_plain = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
            "action",
            "list",
            "--workspace",
            &ws_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(list_plain.status.success());
    let list_plain_out = String::from_utf8_lossy(&list_plain.stdout);
    assert!(list_plain_out.contains("runner-ok"));
    assert!(list_plain_out.contains("Run Marker"));

    let initial = authenticated()
        .args(["rpc", "events", "--v2"])
        .output()
        .await
        .unwrap();
    assert!(initial.status.success(), "{initial:?}");
    let initial: EventPage = serde_json::from_slice(&initial.stdout).unwrap();
    let run_action = authenticated()
        .args(["action", "run", "runner-ok", "--workspace", &ws_id])
        .output()
        .await
        .unwrap();
    assert!(
        run_action.status.success(),
        "action run failed: {}",
        String::from_utf8_lossy(&run_action.stderr)
    );

    let call_file = dir.path().join("run-manifest-action.json");
    let call = ActionCall {
        request_id: Some(uuid::Uuid::new_v4()),
        session_id: None,
        request: ActionRequest::RunWorkspaceAction {
            workspace_id,
            action_id: "runner-ok".into(),
        },
    };
    std::fs::write(&call_file, serde_json::to_vec(&call).unwrap()).unwrap();
    let mut replies = Vec::new();
    for _ in 0..2 {
        let reply = authenticated()
            .args(["rpc", "run", "--file"])
            .arg(&call_file)
            .output()
            .await
            .unwrap();
        assert!(reply.status.success(), "{reply:?}");
        replies.push(serde_json::from_slice::<ActionReply>(&reply.stdout).unwrap());
    }
    assert_eq!(
        replies[0].result,
        daedalus_proto::ResponsePayload::Ok.into()
    );
    assert_eq!(replies[0], replies[1]);

    let events = authenticated()
        .args([
            "rpc",
            "events",
            "--after",
            &initial.cursor.sequence.to_string(),
            "--epoch",
            &initial.cursor.epoch.to_string(),
        ])
        .output()
        .await
        .unwrap();
    assert!(events.status.success(), "{events:?}");
    let events: EventPage = serde_json::from_slice(&events.stdout).unwrap();
    assert!(!events.gap);
    let recorded: Vec<_> = events
        .events
        .iter()
        .filter(|event| {
            event.action == call.request.id() && event.workspace_id == Some(workspace_id)
        })
        .collect();
    assert_eq!(recorded.len(), 2, "one legacy commit and one typed commit");
    assert_eq!(recorded[1].cursor, replies[0].cursor);

    let mut last_snapshot = String::new();
    let observed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let snapshot = authenticated()
                .args(["pane", "snapshot", &pane_id])
                .output()
                .await
                .unwrap();
            assert!(snapshot.status.success(), "{snapshot:?}");
            last_snapshot = String::from_utf8(snapshot.stdout).unwrap();
            // The PTY may echo the command itself. Count only program output lines.
            let markers = last_snapshot
                .lines()
                .filter(|line| line.trim() == "CLI_ACTION_OK")
                .count();
            if markers >= 2 {
                break markers;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("expected both manifest actions in the Runner output: {last_snapshot:?}")
    });
    assert_eq!(observed, 2, "the repeated v2 request must run only once");

    let close = Command::new(bin)
        .args([
            "--socket",
            &endpoint_str,
            "--auth-token",
            "cli-secret-token",
            "workspace",
            "close",
            &ws_id,
        ])
        .output()
        .await
        .unwrap();
    assert!(close.status.success());

    let _ = shutdown_tx.send(());
    srv_handle.await.unwrap();
}

#[tokio::test]
async fn service_plist_can_be_generated_offline_with_escaped_user_paths() {
    let out = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .args([
            "--socket",
            "/offline/demo&test.sock",
            "service",
            "print-launchd",
            "--label",
            "  demo<&>  ",
            "--binary",
            "/path/with spaces/daemon",
        ])
        .env("HOME", "/Users/test&demo")
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plist = String::from_utf8(out.stdout).unwrap();
    for value in [
        "demo&lt;&amp;&gt;",
        "/offline/demo&amp;test.sock",
        "/path/with spaces/daemon",
        "/Users/test&amp;demo/Library/Logs/daedalusd.out.log",
    ] {
        assert!(
            plist.contains(&format!("<string>{value}</string>")),
            "{plist}"
        );
    }
}

#[tokio::test]
async fn workspace_recent_lists_closed_project() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("daedalusd.sock");
    let runtime = dir.path().join("runtime");
    let server = DaemonServer::bind_with_supervisor(sock.clone(), runtime, test_supervisor())
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let srv_handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });
    let dir_path = dir.path().to_path_buf();
    let body = tokio::spawn(async move {
        let bin = env!("CARGO_BIN_EXE_daedalus-ctl");
        let run = |args: Vec<String>| {
            let sock = sock.clone();
            async move {
                Command::new(bin)
                    .kill_on_drop(true)
                    .arg("--socket")
                    .arg(sock)
                    .args(args)
                    .output()
                    .await
                    .unwrap()
            }
        };

        let empty = run(vec!["workspace".into(), "recent".into()]).await;
        assert!(empty.status.success());
        assert_eq!(
            String::from_utf8_lossy(&empty.stdout),
            "No recent projects.\n"
        );

        let project_dir = dir_path.join("proj");
        std::fs::create_dir(&project_dir).unwrap();
        let create = run(vec![
            "workspace".into(),
            "create".into(),
            "recent-demo".into(),
            "--dir".into(),
            project_dir.to_str().unwrap().into(),
        ])
        .await;
        assert!(create.status.success());
        let id = String::from_utf8_lossy(&create.stdout).trim().to_string();
        let close = run(vec!["workspace".into(), "close".into(), id]).await;
        assert!(close.status.success());

        let recent = run(vec!["workspace".into(), "recent".into()]).await;
        assert!(recent.status.success());
        let out = String::from_utf8_lossy(&recent.stdout);
        let fields: Vec<&str> = out.trim_end().split('\t').collect();
        assert_eq!(fields.len(), 3, "{out}");
        assert_eq!(fields[0], "recent-demo");
        assert!(fields[1].ends_with("proj"), "{out}");
        assert_eq!(fields[2].len(), "YYYY-MM-DD HH:MM".len(), "{out}");
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), body).await;
    let _ = shutdown_tx.send(());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), srv_handle).await;
    result
        .expect("workspace recent e2e timed out")
        .expect("workspace recent e2e body panicked");
}

#[tokio::test]
async fn workspace_recent_reports_unsupported_daemon() {
    // The file-level protocol imports are Unix-only; this mock speaks TCP on every platform.
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{
        ClientMessage, Request, ResponsePayload, ServerMessage, read_frame, write_frame,
    };
    let mut listener = IpcListener::bind(std::path::Path::new("tcp://127.0.0.1:0"))
        .await
        .unwrap();
    let endpoint = listener.local_endpoint();
    let mock = tokio::spawn(async move {
        let mut stream = listener.accept().await.unwrap();
        let req: Request = read_frame(&mut stream).await.unwrap().unwrap();
        assert_eq!(req.payload, ClientMessage::Ping);
        write_frame(
            &mut stream,
            &ServerMessage::Response {
                id: req.id,
                result: Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                    version: "0.0.1".into(),
                    vt_backend: "test".into(),
                    isolation_mode: "test".into(),
                    ..Default::default()
                })),
            },
        )
        .await
        .unwrap();
    });
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
            .kill_on_drop(true)
            .env_remove("DAEDALUS_AUTH_TOKEN")
            .arg("--socket")
            .arg(endpoint)
            .args(["workspace", "recent"])
            .output()
            .await
            .unwrap();
        mock.await.unwrap();
        output
    })
    .await
    .expect("CLI or mock daemon timed out");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("This daemon does not keep recent projects. Upgrade daedalusd.")
    );
}

#[tokio::test]
async fn temporary_persistence_warns_on_stderr() {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("test.sock");
    let state = dir.path().join("state.json");
    std::fs::write(&state, b"bad json").unwrap();
    let server = DaemonServer::bind_with_options(
        sock.clone(),
        dir.path().join("runtime"),
        None,
        Some(state.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let create = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .arg("--socket")
        .arg(&sock)
        .args(["workspace", "create", "temporary", "--dir"])
        .arg(dir.path())
        .output()
        .await
        .unwrap();
    assert!(create.status.success());
    let id = String::from_utf8(create.stdout).unwrap();
    uuid::Uuid::parse_str(id.trim()).unwrap();
    assert!(String::from_utf8_lossy(&create.stderr).contains("temporary"));
    let close = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .arg("--socket")
        .arg(&sock)
        .args(["workspace", "close", id.trim()])
        .output()
        .await
        .unwrap();
    assert!(close.status.success());
    assert_eq!(
        String::from_utf8(close.stdout).unwrap().trim(),
        format!("closed {}", id.trim())
    );
    assert!(String::from_utf8_lossy(&close.stderr).contains("temporary"));
    #[cfg(target_os = "linux")]
    {
        let cli = || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
            cmd.arg("--socket")
                .arg(&sock)
                .arg("workspace")
                .stdout(std::process::Stdio::piped())
                .stderr(
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open("/dev/full")
                        .unwrap(),
                );
            cmd
        };
        let create = cli()
            .args(["create", "full", "--dir"])
            .arg(dir.path())
            .spawn()
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert!(
            create.status.success(),
            "failed stderr write changed create status"
        );
        let id = String::from_utf8(create.stdout).unwrap();
        uuid::Uuid::parse_str(id.trim()).unwrap();
        let close = cli()
            .args(["close", id.trim()])
            .spawn()
            .unwrap()
            .wait_with_output()
            .await
            .unwrap();
        assert!(
            close.status.success(),
            "failed stderr write changed close status"
        );
        assert_eq!(
            String::from_utf8(close.stdout).unwrap().trim(),
            format!("closed {}", id.trim())
        );
    }
    assert_eq!(std::fs::read(state).unwrap(), b"bad json");
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}

const TEMPORARY_PERSISTENCE_WARNING: &str =
    "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.";

#[tokio::test]
async fn worktree_create_warns_when_persistence_is_temporary() {
    check_worktree_create_persistence(Some(b"{ invalid JSON")).await;
}

#[tokio::test]
async fn worktree_create_is_quiet_when_persistence_is_durable() {
    check_worktree_create_persistence(None).await;
}

async fn check_worktree_create_persistence(rejected_snapshot: Option<&[u8]>) {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("test.sock");
    let state = dir.path().join("state.json");
    if let Some(bytes) = rejected_snapshot {
        std::fs::write(&state, bytes).unwrap();
    }
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init"]).await;
    run_git(&repo, &["config", "user.name", "Smoke Test"]).await;
    run_git(&repo, &["config", "user.email", "smoke@example.com"]).await;
    run_git(&repo, &["commit", "--allow-empty", "-m", "initial"]).await;

    let server = DaemonServer::bind_with_options(
        sock.clone(),
        dir.path().join("runtime"),
        None,
        Some(state.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    server.set_worktrees_dir(dir.path().join("worktrees"));
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let cli = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
        cmd.kill_on_drop(true).arg("--socket").arg(&sock);
        cmd
    };
    let created = cli()
        .args(["worktree", "create", "feature/persistence", "--dir"])
        .arg(&repo)
        .output()
        .await
        .unwrap();
    let listed = cli()
        .args(["workspace", "list", "--json"])
        .output()
        .await
        .unwrap();
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();

    assert_eq!(created.status.code(), Some(0), "{created:?}");
    let stdout = std::str::from_utf8(&created.stdout).unwrap();
    let id = uuid::Uuid::parse_str(stdout.trim_end()).unwrap();
    assert_eq!(stdout, format!("{id}\n"));
    assert!(listed.status.success(), "{listed:?}");
    let workspaces: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(workspaces[0]["id"], id.to_string());
    let snapshot = std::fs::read(state).unwrap();
    if let Some(bytes) = rejected_snapshot {
        assert_eq!(snapshot, bytes);
        assert_eq!(
            String::from_utf8_lossy(&created.stderr).trim_end(),
            TEMPORARY_PERSISTENCE_WARNING
        );
    } else {
        let persisted: serde_json::Value = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(persisted["workspaces"][0]["id"], id.to_string());
        assert!(created.stderr.is_empty(), "{created:?}");
    }
}

const PORTABLE_WORKSPACE: &str = "version = 1\nname = 'Portable fixture'\n";

#[tokio::test]
async fn new_workspace_import_warns_when_persistence_is_temporary() {
    check_new_workspace_import_persistence(Some(b"{ invalid JSON")).await;
}

#[tokio::test]
async fn new_workspace_import_is_quiet_when_persistence_is_durable() {
    check_new_workspace_import_persistence(None).await;
}

async fn check_new_workspace_import_persistence(rejected_snapshot: Option<&[u8]>) {
    let dir = TempDir::new().unwrap();
    let sock = dir.path().join("test.sock");
    let state = dir.path().join("state.json");
    if let Some(bytes) = rejected_snapshot {
        std::fs::write(&state, bytes).unwrap();
    }
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let portable = dir.path().join("workspace.toml");
    std::fs::write(&portable, PORTABLE_WORKSPACE).unwrap();

    let server = DaemonServer::bind_with_options(
        sock.clone(),
        dir.path().join("runtime"),
        None,
        Some(state.clone()),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let workspace = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"));
        cmd.kill_on_drop(true)
            .arg("--socket")
            .arg(&sock)
            .arg("workspace");
        cmd
    };
    let import = || {
        let mut cmd = workspace();
        cmd.args(["import", "--new"])
            .arg(&project)
            .arg("--file")
            .arg(&portable)
            .arg("--json");
        cmd
    };

    let preview = import().arg("--dry-run").output().await.unwrap();
    let before = workspace().args(["list", "--json"]).output().await.unwrap();
    let applied = import().output().await.unwrap();
    let after = workspace().args(["list", "--json"]).output().await.unwrap();
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();

    assert!(preview.status.success(), "{preview:?}");
    let preview_json: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(preview_json["incoming"]["name"], "Portable fixture");
    assert!(preview.stderr.is_empty(), "{preview:?}");
    assert!(before.status.success(), "{before:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&before.stdout).unwrap(),
        serde_json::json!([])
    );
    assert_eq!(applied.status.code(), Some(0), "{applied:?}");
    let id: uuid::Uuid = serde_json::from_slice(&applied.stdout).unwrap();
    assert!(after.status.success(), "{after:?}");
    let listed: serde_json::Value = serde_json::from_slice(&after.stdout).unwrap();
    assert_eq!(listed[0]["id"], id.to_string());
    let snapshot = std::fs::read(state).unwrap();
    if let Some(bytes) = rejected_snapshot {
        assert_eq!(snapshot, bytes);
        assert_eq!(
            String::from_utf8_lossy(&applied.stderr).trim_end(),
            TEMPORARY_PERSISTENCE_WARNING,
            "successful new-workspace import should warn when persistence is temporary"
        );
    } else {
        let persisted: serde_json::Value = serde_json::from_slice(&snapshot).unwrap();
        assert_eq!(persisted["workspaces"][0]["id"], id.to_string());
        assert!(applied.stderr.is_empty(), "{applied:?}");
    }
}

mod workspace_import_peer {
    use super::{Command, PORTABLE_WORKSPACE, TempDir};
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::workbench::{
        WorkbenchState, WorkspaceCreationPreview, WorkspaceDocument, WorkspaceImportPreview,
        WorkspaceImportSource,
    };
    use daedalus_proto::{
        ClientMessage, PersistenceHealth, ProtoError, Request, ResponsePayload, ServerMessage,
        WorkspaceId, WorkspaceInfo, read_frame, write_frame,
    };
    use std::path::Path;
    use std::process::Output;
    use std::time::Duration;

    fn pong(persistence_health: Option<PersistenceHealth>) -> ResponsePayload {
        ResponsePayload::Pong(daedalus_proto::PongInfo {
            version: "0.0.1".into(),
            vt_backend: "test".into(),
            isolation_mode: "test".into(),
            workbench_supported: true,
            persistence_health,
            ..Default::default()
        })
    }

    async fn import(
        target: [&str; 2],
        exchanges: Vec<(ClientMessage, Result<ResponsePayload, ProtoError>)>,
    ) -> Output {
        let dir = TempDir::new().unwrap();
        let portable = dir.path().join("workspace.toml");
        std::fs::write(&portable, PORTABLE_WORKSPACE).unwrap();
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let peer = tokio::spawn(async move {
            let mut stream = listener.accept().await.unwrap();
            for (expected, result) in exchanges {
                let request: Request = read_frame(&mut stream).await.unwrap().unwrap();
                assert_eq!(request.payload, expected);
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
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
                .kill_on_drop(true)
                .env_remove("DAEDALUS_AUTH_TOKEN")
                .arg("--socket")
                .arg(endpoint)
                .args(["workspace", "import"])
                .args(target)
                .arg("--file")
                .arg(portable)
                .arg("--json")
                .output()
                .await
                .unwrap();
            peer.await.unwrap();
            output
        })
        .await
        .expect("CLI or mock daemon timed out")
    }

    fn creation_preview(root_dir: &Path) -> WorkspaceCreationPreview {
        WorkspaceCreationPreview {
            root_dir: root_dir.into(),
            incoming: WorkspaceDocument::new("Portable fixture".into()),
            linked: false,
        }
    }

    fn preview_exchange(
        preview: &WorkspaceCreationPreview,
    ) -> (ClientMessage, Result<ResponsePayload, ProtoError>) {
        (
            ClientMessage::PreviewWorkspaceCreation {
                root_dir: preview.root_dir.clone(),
                source: WorkspaceImportSource::Text(PORTABLE_WORKSPACE.into()),
                linked: false,
            },
            Ok(ResponsePayload::WorkspaceCreationPreview(preview.clone())),
        )
    }

    #[tokio::test]
    async fn new_workspace_import_accepts_legacy_pong_without_health() {
        let dir = TempDir::new().unwrap();
        let preview = creation_preview(dir.path());
        let id = WorkspaceId(uuid::Uuid::new_v4());
        let workspace = WorkspaceInfo {
            id,
            name: preview.incoming.name.clone(),
            root_dir: preview.root_dir.clone(),
            project: Default::default(),
            setup: None,
            default_panes_pending: None,
            stopped: false,
            slot_index: 0,
            injected_env: Default::default(),
            panes: Vec::new(),
            port_offset: 0,
            compose_project_name: None,
            compose_teardown_available: None,
            git_branch: None,
            git_status: None,
            bound_ports: Vec::new(),
            containers: Vec::new(),
            external_statuses: Vec::new(),
            manifest: None,
        };
        let output = import(
            ["--new", dir.path().to_str().unwrap()],
            vec![
                preview_exchange(&preview),
                (ClientMessage::Ping, Ok(pong(None))),
                (
                    ClientMessage::ApplyWorkspaceCreation { preview },
                    Ok(ResponsePayload::WorkbenchCreated(workspace)),
                ),
            ],
        )
        .await;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            serde_json::from_slice::<WorkspaceId>(&output.stdout).unwrap(),
            id
        );
        assert!(output.stderr.is_empty(), "{output:?}");
    }

    #[tokio::test]
    async fn rejected_new_workspace_import_reports_only_the_apply_error() {
        let dir = TempDir::new().unwrap();
        let preview = creation_preview(dir.path());
        let output = import(
            ["--new", dir.path().to_str().unwrap()],
            vec![
                preview_exchange(&preview),
                (
                    ClientMessage::Ping,
                    Ok(pong(Some(PersistenceHealth::TemporarySnapshotRejected))),
                ),
                (
                    ClientMessage::ApplyWorkspaceCreation { preview },
                    Err(ProtoError::InvalidRequest("creation rejected".into())),
                ),
            ],
        )
        .await;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            output.stderr,
            b"Error: InvalidRequest(\"creation rejected\")\n"
        );
    }

    #[tokio::test]
    async fn new_workspace_import_stops_before_apply_if_persistence_preflight_fails() {
        let dir = TempDir::new().unwrap();
        let preview = creation_preview(dir.path());
        let output = import(
            ["--new", dir.path().to_str().unwrap()],
            vec![
                preview_exchange(&preview),
                (
                    ClientMessage::Ping,
                    Err(ProtoError::Internal("health unavailable".into())),
                ),
            ],
        )
        .await;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(output.stderr, b"Error: Internal(\"health unavailable\")\n");
    }

    #[tokio::test]
    async fn existing_workspace_import_skips_persistence_preflight() {
        let workspace_id = WorkspaceId(uuid::Uuid::new_v4());
        let document = WorkspaceDocument::new("Portable fixture".into());
        let output = import(
            ["--workspace", &workspace_id.to_string()],
            vec![
                (
                    ClientMessage::PreviewWorkspaceImport {
                        workspace_id,
                        source: WorkspaceImportSource::Text(PORTABLE_WORKSPACE.into()),
                        linked: false,
                    },
                    Ok(ResponsePayload::WorkspaceImportPreview(
                        WorkspaceImportPreview {
                            workspace_id,
                            revision: 1,
                            incoming: document.clone(),
                            current: WorkspaceDocument::new("Original workspace".into()),
                            proposed: document.clone(),
                            linked: false,
                            conflicts: Vec::new(),
                        },
                    )),
                ),
                (
                    ClientMessage::ApplyWorkspaceImport {
                        workspace_id,
                        revision: 1,
                        incoming: document.clone(),
                        linked: false,
                        resolutions: Default::default(),
                        expected_assignments: Some(Vec::new()),
                    },
                    Ok(ResponsePayload::Workbench(WorkbenchState {
                        revision: 2,
                        document: document.clone(),
                        repo_baseline: None,
                    })),
                ),
            ],
        )
        .await;
        assert!(output.status.success(), "{output:?}");
        let state: WorkbenchState = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(state.revision, 2);
        assert_eq!(state.document, document);
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

#[test]
fn provider_hook_roundtrip_offline_catalog() {
    let dir = TempDir::new().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .arg("--socket")
        .arg(dir.path().join("offline.sock"))
        .args(["detector", "providers"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8(output.stdout).unwrap();
    for program in ["codex", "claude", "agy"]
        .into_iter()
        .chain(daedalus_proto::diagnostic_executables())
    {
        let row = report
            .lines()
            .find(|line| line.split_whitespace().next() == Some(program))
            .unwrap();
        assert_eq!(
            row.contains("SessionStart"),
            matches!(program, "codex" | "claude")
        );
        assert_eq!(
            row.contains("Linux only"),
            matches!(program, "opencode" | "pi")
        );
        assert_eq!(
            row.contains("manual"),
            !matches!(program, "codex" | "claude" | "agy" | "opencode" | "pi")
        );
    }
    assert!(report.contains("POSIX") && report.contains("Windows"));
}
