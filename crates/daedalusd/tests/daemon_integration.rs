#[cfg(unix)]
use daedalus_proto::PaneRole;
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ClientMessage, ProtoError, Request, ResponsePayload, ServerEvent, ServerMessage, read_frame,
    write_frame,
};
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::{IsolationMode, Supervisor};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[path = "daemon_integration/external_status.rs"]
mod external_status;
#[path = "daemon_integration/ipc_endpoints.rs"]
mod ipc_endpoints;
#[cfg(unix)]
#[path = "daemon_integration/named_servers.rs"]
mod named_servers;
#[path = "daemon_integration/paste.rs"]
mod paste;
#[path = "daemon_integration/process_terminals.rs"]
mod process_terminals;
#[path = "daemon_integration/state_persistence.rs"]
mod state_persistence;
#[path = "daemon_integration/typed_teams.rs"]
mod typed_teams;
#[path = "daemon_integration/typed_workbench.rs"]
mod typed_workbench;
#[path = "daemon_integration/workbench_sessions.rs"]
mod workbench_sessions;
#[path = "daemon_integration/workspace_setup.rs"]
mod workspace_setup;
#[path = "daemon_integration/worktrees.rs"]
mod worktrees;

fn record_framed_action(scenario: &str, action: &str) {
    let Some(directory) = std::env::var_os("DAEDALUS_TYPED_PARITY_DIR") else {
        return;
    };
    let file = Path::new(&directory).join(format!("{}.tsv", scenario.replace("::", "-")));
    let mut trace = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)
        .unwrap();
    std::io::Write::write_all(&mut trace, format!("{scenario}\t{action}\n").as_bytes()).unwrap();
}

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

fn sleep_command() -> Vec<String> {
    #[cfg(unix)]
    {
        vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "sleep 10".to_string(),
        ]
    }
    #[cfg(windows)]
    {
        vec![
            "ping.exe".to_string(),
            "-n".to_string(),
            "11".to_string(),
            "127.0.0.1".to_string(),
        ]
    }
}

async fn send_rpc_result(
    stream: &mut IpcStream,
    id: u64,
    payload: ClientMessage,
) -> Result<ResponsePayload, ProtoError> {
    write_frame(stream, &Request { id, payload }).await.unwrap();
    loop {
        match read_frame::<_, ServerMessage>(stream)
            .await
            .unwrap()
            .unwrap()
        {
            ServerMessage::Response { id: rid, result } if rid == id => return result,
            ServerMessage::Event(_) => continue,
            other => panic!("unexpected server message: {other:?}"),
        }
    }
}

async fn send_rpc(stream: &mut IpcStream, id: u64, payload: ClientMessage) -> ResponsePayload {
    send_rpc_result(stream, id, payload).await.unwrap()
}

fn run_git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("git command should execute");
    assert!(
        output.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn start_unix_test_daemon(
    dir: &TempDir,
) -> (PathBuf, oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let sock = dir.path().join("daedalusd.sock");
    let server = DaemonServer::bind_with_supervisor(
        sock.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _ = server
            .serve(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });
    (sock, shutdown_tx, handle)
}

async fn create_ws(
    client: &mut IpcStream,
    id: u64,
    name: &str,
    root: &Path,
) -> daedalus_proto::WorkspaceInfo {
    match send_rpc(
        client,
        id,
        ClientMessage::CreateWorkspace {
            name: name.to_string(),
            root_dir: root.to_path_buf(),
            env: HashMap::new(),
        },
    )
    .await
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => panic!("expected WorkspaceCreated, got {other:?}"),
    }
}

/// Reads events until `wanted` accepts one, within three seconds overall. Responses and
/// events `wanted` rejects (such as pane output) are skipped.
async fn next_event_until(
    client: &mut IpcStream,
    timeout_message: &str,
    mut wanted: impl FnMut(&ServerEvent) -> bool,
) -> ServerEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let msg = tokio::time::timeout_at(deadline, read_frame::<_, ServerMessage>(client))
            .await
            .expect(timeout_message)
            .unwrap()
            .unwrap();
        if let ServerMessage::Event(event) = msg
            && wanted(&event)
        {
            return event;
        }
    }
}

// The workbench action inventory uses the root names of these four scenarios.
#[cfg(unix)]
#[tokio::test]
async fn terminal_paste_uses_the_current_pty_mode_over_legacy_and_v2() {
    use ResponsePayload::{Ok, PaneSpawned, WorkspaceCreated};
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest};

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, shutdown_rx) = oneshot::channel::<()>();
    let daemon = tokio::spawn(server.serve(async {
        let _ = shutdown_rx.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let WorkspaceCreated(workspace) = send_rpc(
        &mut client,
        1,
        ClientMessage::CreateWorkspace {
            name: "terminal-paste".into(),
            root_dir: dir.path().to_owned(),
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected workspace");
    };
    let PaneSpawned(pane) = send_rpc(
        &mut client,
        2,
        ClientMessage::SpawnPane {
            workspace_id: workspace.id,
            role: PaneRole::Agent,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "stty raw -echo; printf '\\033[?2004h'; dd bs=1 count=15 of=wrapped 2>/dev/null; \
                 printf '\\033[?2004l'; dd bs=1 count=3 of=plain 2>/dev/null; \
                 printf '\\033[?2004h'; dd bs=1 count=15 of=typed-wrapped 2>/dev/null; \
                 printf '\\033[?2004l'; dd bs=1 count=3 of=typed-plain 2>/dev/null"
                    .into(),
            ]),
            shell: None,
            cols: 80,
            rows: 24,
            env: HashMap::new(),
        },
    )
    .await
    else {
        panic!("expected pane");
    };

    let wrapped = &b"\x1b[200~a\nb\x1b[201~"[..];
    let plain = &b"a b"[..];
    for (enabled, path, expected, typed) in [
        (true, "wrapped", wrapped, false),
        (false, "plain", plain, false),
        (true, "typed-wrapped", wrapped, true),
        (false, "typed-plain", plain, true),
    ] {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = send_rpc(
                    &mut client,
                    3,
                    ClientMessage::GetSnapshot { pane_id: pane.id },
                )
                .await;
                let ResponsePayload::Snapshot(snapshot) = response else {
                    panic!("expected grid snapshot");
                };
                if snapshot.terminal_modes.bracketed_paste == enabled {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("terminal paste mode did not update");
        let input = "a\x1b[201~\nb";
        let request = if typed {
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: Some(uuid::Uuid::new_v4()),
                session_id: None,
                request: ActionRequest::TerminalPaste {
                    pane_id: pane.id,
                    text: input.into(),
                },
            }))
        } else {
            ClientMessage::Paste {
                pane_id: pane.id,
                data: input.as_bytes().to_vec(),
            }
        };
        let reply = send_rpc(&mut client, 4, request).await;
        if typed {
            assert!(matches!(reply, ResponsePayload::ActionV2(reply) if reply.result == Ok.into()));
        } else {
            assert_eq!(reply, Ok);
        }
        let path = dir.path().join(path);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if std::fs::read(&path).is_ok_and(|bytes| bytes == expected) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("unexpected bytes in {path:?}: {:?}", std::fs::read(&path)));
    }
    let _ = shutdown.send(());
    daemon.await.unwrap().unwrap();
}

#[tokio::test]
async fn v2_reconnect_reconciles_the_workspace_before_retrying_an_accepted_request() {
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
    use uuid::Uuid;

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daedalusd.sock");
    let mut server = DaemonServer::bind_with_options(
        socket.clone(),
        dir.path().join("runtime"),
        None,
        None,
        test_supervisor(),
    )
    .await
    .unwrap();
    server
        .configure_action_credentials(None, Some("automation-fixture".into()))
        .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut first = IpcStream::connect(&socket).await.unwrap();
    let auth = ClientMessage::Authenticate {
        token: "automation-fixture".into(),
    };
    assert_eq!(
        send_rpc(&mut first, 1, auth.clone()).await,
        ResponsePayload::Ok
    );
    let start = match send_rpc(
        &mut first,
        2,
        ClientMessage::ReadActionEventsV2 { after: None },
    )
    .await
    {
        ResponsePayload::ActionEventsV2(page) => page.cursor,
        other => panic!("unexpected action event response: {other:?}"),
    };
    let mutation = ClientMessage::ExecuteActionV2(Box::new(ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: ActionRequest::CreateWorkspaceOnly {
            name: "Recovered".into(),
            root_dir: dir.path().to_path_buf(),
            env: HashMap::from([("FIXTURE_VALUE".into(), "private-value".into())]),
        },
    }));
    write_frame(
        &mut first,
        &Request {
            id: 3,
            payload: mutation.clone(),
        },
    )
    .await
    .unwrap();
    drop(first);

    let mut reconnect = IpcStream::connect(&socket).await.unwrap();
    assert_eq!(send_rpc(&mut reconnect, 1, auth).await, ResponsePayload::Ok);
    let mut next_id = 2;
    let workspace_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = send_rpc(&mut reconnect, next_id, ClientMessage::ListWorkspaces).await;
            next_id += 1;
            if let ResponsePayload::Workspaces(items) = response
                && let [created] = &items[..]
            {
                break created.id;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("accepted mutation should complete after disconnect");

    let retry = send_rpc(&mut reconnect, next_id, mutation).await;
    assert!(matches!(&retry, ResponsePayload::ActionV2(reply)
        if matches!(&reply.result, ActionValue::Rpc(value)
            if matches!(value.as_ref(), ResponsePayload::WorkspaceCreated(info)
                if info.id == workspace_id && info.injected_env.is_empty()))));
    let events = send_rpc(
        &mut reconnect,
        next_id + 1,
        ClientMessage::ReadActionEventsV2 { after: Some(start) },
    )
    .await;
    let ResponsePayload::ActionEventsV2(events) = events else {
        panic!("expected v2 events");
    };
    let created: Vec<_> = events
        .events
        .iter()
        .filter(|event| event.action == "workspace.create")
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].workspace_id, Some(workspace_id));
    assert_eq!(
        created[0].origin,
        daedalus_proto::actions::ActionOrigin::AutomationAuthenticated
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private-value")
    );
    shutdown.send(()).unwrap();
    server_task.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn v2_workspace_and_terminal_actions_observe_the_same_pty() {
    use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions};
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest as Action, ActionValue};
    use uuid::Uuid;

    let directory = TempDir::new().unwrap();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    image::save_buffer(
        project.join("preview.png"),
        &[16, 32, 64, 255],
        1,
        1,
        image::ColorType::Rgba8,
    )
    .unwrap();
    let socket = directory.path().join("daemon.sock");
    let mut server = DaemonServer::bind_with_options(
        socket.clone(),
        directory.path().join("runtime"),
        None,
        Some(directory.path().join("state.json")),
        test_supervisor(),
    )
    .await
    .unwrap();
    server
        .configure_action_credentials(Some("review-human".into()), None)
        .unwrap();
    let (shutdown, done) = oneshot::channel();
    let server_task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut client = IpcStream::connect(&socket).await.unwrap();
    let session_id = Uuid::new_v4();
    let mut id = 0;
    let mut call = async |action: Action| {
        id += 1;
        let action_id = action.id();
        let request_id = action.mutates().then(Uuid::new_v4);
        let reply = send_rpc(
            &mut client,
            id,
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id,
                session_id: Some(session_id),
                request: action,
            })),
        )
        .await;
        match reply {
            ResponsePayload::ActionV2(reply) => {
                record_framed_action(
                    "v2_workspace_and_terminal_actions_observe_the_same_pty",
                    action_id,
                );
                reply.result
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    };
    assert!(matches!(
        call(Action::InspectSession {}).await,
        ActionValue::Session(info) if info.session_id == session_id
    ));
    let options = PaneProvisionOptions {
        agent: DefaultAgent::Shell,
        cols: 80,
        rows: 24,
        launch_project_commands: false,
    };
    let ActionValue::Provisioned(created) = call(Action::CreateWorkspace {
        name: "Terminal parity".into(),
        root_dir: project.clone(),
        options,
        env: None,
    })
    .await
    else {
        panic!("expected provisioned workspace")
    };
    let workspace_id = created.workspace_id;
    assert_eq!(created.outcomes.len(), 3);
    assert!(
        matches!(call(Action::WorkspaceList {}).await, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::Workspaces(workspaces)
            if workspaces.len() == 1 && workspaces[0].id == workspace_id))
    );
    assert!(
        matches!(call(Action::InspectWorkspace { workspace_id }).await, ActionValue::Workspace(state)
        if state.workbench_revision == 0 && state.workspace.panes.len() == 3)
    );
    assert!(
        matches!(call(Action::InspectSetup { root_dir: project.clone(), executables: vec!["sh".into()] })
        .await, ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::SetupInspection(_)))
    );
    assert!(
        matches!(call(Action::PreviewImage { workspace_id, path: "preview.png".into() })
        .await, ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::ImagePreview(image)
            if image.valid() && image.rgba == [16, 32, 64, 255]))
    );

    let ActionValue::Rpc(spawned) = call(Action::SpawnPane {
        workspace_id,
        role: PaneRole::Runner,
        command: None,
        shell: Some("/bin/sh".into()),
        cols: 80,
        rows: 24,
        env: Default::default(),
    })
    .await
    else {
        panic!("expected spawned pane")
    };
    let ResponsePayload::PaneSpawned(pane) = *spawned else {
        panic!("expected live Runner pane")
    };
    let pane_id = pane.id;
    // A plain /bin/sh has no OSC 7 integration. Require the PTY to report
    // its physical directory instead of depending on Linux's /proc fallback.
    assert_eq!(
        call(Action::TerminalInput {
            pane_id,
            text: r#"printf '\033]7;file://localhost%s\007' "$(pwd -P)""#.into(),
            submit: true,
        })
        .await,
        ActionValue::from(ResponsePayload::Ok)
    );
    let physical = project.canonicalize().unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let ActionValue::Workspace(state) =
                call(Action::InspectWorkspace { workspace_id }).await
            else {
                panic!("expected inspected workspace");
            };
            if state
                .workspace
                .panes
                .iter()
                .any(|p| p.id == pane_id && p.cwd.as_ref() == Some(&physical))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("runner did not report its workspace directory");
    let ActionValue::Files(page) = call(Action::ListFiles {
        workspace_id,
        pane_id,
        relative: None,
        offset: 0,
    })
    .await
    else {
        panic!("expected a workspace directory")
    };
    assert_eq!(page.relative, "");
    assert!(page.entries.iter().any(|entry| entry.name == "preview.png"));
    let preview = |path: &str| Action::PreviewFile {
        workspace_id,
        pane_id,
        relative: path.into(),
    };
    assert!(matches!(
        call(preview("preview.png")).await,
        ActionValue::FilePreview(value) if value.text.is_none()
    ));
    run_git(&project, &["init", "-q"]);
    std::fs::write(project.join("notes.txt"), "review me").unwrap();
    let ActionValue::Changes(changes) = call(Action::ListChanges {
        workspace_id,
        pane_id,
    })
    .await
    else {
        panic!("expected changed paths")
    };
    assert!(
        changes
            .entries
            .iter()
            .any(|entry| entry.path == "notes.txt" && entry.worktree == "?")
    );
    assert!(
        matches!(call(Action::PreviewDiff {workspace_id,pane_id,revision:changes.revision.clone(),path:"notes.txt".into(),section:daedalus_proto::actions_v2::DiffSection::Untracked}).await,
            ActionValue::FilePreview(value) if value.text.as_deref()==Some("review me")
        )
    );
    assert!(matches!(
        call(preview("notes.txt")).await,
        ActionValue::FilePreview(value) if value.text.as_deref() == Some("review me")
    ));

    run_git(&project, &["config", "user.name", "Review"]);
    run_git(&project, &["config", "user.email", "review@example.org"]);
    run_git(&project, &["config", "commit.gpgSign", "false"]);
    run_git(&project, &["config", "core.hooksPath", ".git/hooks"]);
    let mut desktop = IpcStream::connect(&socket).await.unwrap();
    let review_session = Uuid::new_v4();
    let commit = |id| {
        ClientMessage::ExecuteActionV2(Box::new(ActionCall {
            request_id: Some(id),
            session_id: Some(review_session),
            request: Action::CommitAll {
                workspace_id,
                pane_id,
                revision: changes.revision.clone(),
                message: "Review".into(),
                confirmed: true,
            },
        }))
    };
    send_rpc(
        &mut desktop,
        1,
        ClientMessage::Authenticate {
            token: "review-human".into(),
        },
    )
    .await;
    assert!(matches!(
        send_rpc_result(&mut desktop, 2, commit(Uuid::new_v4())).await,
        Err(ProtoError::Unauthorized(_))
    ));
    send_rpc(
        &mut desktop,
        3,
        ClientMessage::RegisterDesktopClient {
            session_id: review_session,
        },
    )
    .await;
    let id = Uuid::new_v4();
    let first = send_rpc(&mut desktop, 4, commit(id)).await;
    assert!(
        matches!(&first,ResponsePayload::ActionV2(reply) if matches!(&reply.result,ActionValue::Committed(oid) if oid.len()>=40))
    );
    assert_eq!(first, send_rpc(&mut desktop, 5, commit(id)).await);
    assert!(
        send_rpc_result(&mut desktop, 6, commit(Uuid::new_v4()))
            .await
            .is_err()
    );
    record_framed_action(
        "v2_workspace_and_terminal_actions_observe_the_same_pty",
        "changes.commit_all",
    );
    drop(desktop);

    {
        use daedalus_proto::actions_v2::client_local::{
            ClientCommand, ClientReply, Completion, Output, Status,
        };
        let mut viewer = IpcStream::connect(&socket).await.unwrap();
        send_rpc(
            &mut viewer,
            1,
            ClientMessage::RegisterDesktopClient { session_id },
        )
        .await;
        let poll = ClientMessage::LocalClient(ClientCommand::PollViewer);
        send_rpc(&mut viewer, 2, poll.clone()).await;
        let ActionValue::Tasks(mut tasks) = call(Action::TerminalTasks { workspace_id }).await
        else {
            panic!()
        };
        tasks.tabs.push(daedalus_proto::actions_v2::TerminalTask {
            id: Uuid::new_v4(),
            name: "View".into(),
            panes: vec![pane_id],
            vertical: false,
            ratio: 50,
        });
        let ActionValue::Tasks(saved) = call(Action::TerminalSaveTasks {
            workspace_id,
            tasks,
        })
        .await
        else {
            panic!()
        };
        let request = Action::PaneView {
            workspace_id,
            pane_id,
            revision: saved.revision,
            zoom: Some(true),
        };
        let ActionValue::ClientReceipt(receipt) = call(request.clone()).await else {
            panic!()
        };
        let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
            send_rpc(&mut viewer, 3, poll).await
        else {
            panic!()
        };
        assert_eq!(prompt.request, request);
        let approval_id = prompt.approval_id;
        send_rpc(
            &mut viewer,
            4,
            ClientMessage::LocalClient(ClientCommand::Begin { approval_id }),
        )
        .await;
        send_rpc(
            &mut viewer,
            5,
            ClientMessage::LocalClient(ClientCommand::Finish {
                approval_id,
                outcome: Completion::Completed(Output::Done),
            }),
        )
        .await;
        assert_eq!(
            call(Action::ClientRequestStatus { receipt }).await,
            ActionValue::ClientStatus(Status::Completed(Output::Done))
        );
        assert_eq!(
            call(Action::TerminalTasks { workspace_id }).await,
            ActionValue::Tasks(saved)
        );

        let poll = ClientMessage::LocalClient(ClientCommand::PollInteractive);
        send_rpc(&mut viewer, 6, poll.clone()).await;
        for (index, request) in [
            Action::NotificationShow {
                event_id: "build-1".into(),
                title: "Build".into(),
                body: "Passed".into(),
                corner: Some("top-right".into()),
                sound: Some(false),
            },
            Action::FeedbackDraft {
                origin: "agent".into(),
                text: "Review this suggestion".into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            let ActionValue::ClientReceipt(receipt) = call(request.clone()).await else {
                panic!()
            };
            let id = 7 + index as u64 * 3;
            let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
                send_rpc(&mut viewer, id, poll.clone()).await
            else {
                panic!()
            };
            assert_eq!(prompt.request, request);
            let approval_id = prompt.approval_id;
            send_rpc(
                &mut viewer,
                id + 1,
                ClientMessage::LocalClient(ClientCommand::Begin { approval_id }),
            )
            .await;
            send_rpc(
                &mut viewer,
                id + 2,
                ClientMessage::LocalClient(ClientCommand::Finish {
                    approval_id,
                    outcome: Completion::Completed(Output::Done),
                }),
            )
            .await;
            assert_eq!(
                call(Action::ClientRequestStatus { receipt }).await,
                ActionValue::ClientStatus(Status::Completed(Output::Done))
            );
        }
    }

    assert!(
        matches!(call(Action::TakeResizeOwnership { pane_id }).await,
        ActionValue::ResizeOwner { owner: Some(owner) } if owner == session_id)
    );
    let resize = Action::TerminalResize {
        pane_id,
        cols: 101,
        rows: 31,
    };
    let mut observer = IpcStream::connect(&socket).await.unwrap();
    assert!(matches!(
        send_rpc_result(
            &mut observer,
            1,
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: Some(Uuid::new_v4()),
                request: resize.clone(),
            })),
        )
        .await,
        Err(ProtoError::InvalidRequest(message)) if message.contains("resize ownership")
    ));
    let ActionValue::Terminal(initial) = call(Action::TerminalUpdates {
        pane_id,
        after: None,
    })
    .await
    else {
        panic!("expected initial terminal grid")
    };
    let initial = initial.snapshot.unwrap();
    assert_eq!((initial.cols, initial.rows), (80, 24));
    let earlier = initial.seq;
    assert_eq!(call(resize).await, ActionValue::from(ResponsePayload::Ok));
    assert_eq!(
        call(Action::TerminalInput {
            pane_id,
            text: "printf '%s\\n' 'daedalus-'parity".into(),
            submit: true,
        })
        .await,
        ActionValue::from(ResponsePayload::Ok)
    );

    let snapshot = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let ActionValue::Rpc(reply) = call(Action::TerminalSnapshot { pane_id }).await else {
                panic!("expected grid snapshot")
            };
            let ResponsePayload::Snapshot(snapshot) = *reply else {
                panic!("expected full grid")
            };
            if snapshot.rows_data.iter().any(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    // A slow shell prints its prompt after the echoed input, so the output
                    // can share the prompt's row. The echoed command ends in a quote instead.
                    .ends_with("daedalus-parity")
            }) {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the same PTY should execute the input");
    assert_eq!((snapshot.cols, snapshot.rows), (101, 31));
    assert!(snapshot.seq > earlier);
    assert!(
        matches!(call(Action::TerminalUpdates { pane_id, after: Some(earlier) }).await,
        ActionValue::Terminal(update) if update.resize_owner == Some(session_id)
            && (update.snapshot.is_some() || !update.deltas.is_empty()))
    );
    assert!(
        matches!(call(Action::SearchPane { pane_id, query: "daedalus-parity".into(), case_sensitive: true }).await,
        ActionValue::Rpc(reply) if matches!(reply.as_ref(), ResponsePayload::SearchMatches { matches, .. }
            if matches.len() == 1))
    );
    assert_eq!(
        call(Action::ClosePane { pane_id }).await,
        ActionValue::from(ResponsePayload::Ok)
    );
    assert_eq!(
        call(Action::CloseWorkspace {
            workspace_id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
            reviewed_team_worktrees: None,
        })
        .await,
        ActionValue::from(ResponsePayload::Ok)
    );
    assert!(
        matches!(call(Action::RecentProjects {}).await, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::RecentProjects(projects)
            if projects.iter().any(|entry| entry.root_dir.canonicalize().ok() == project.canonicalize().ok())))
    );
    shutdown.send(()).unwrap();
    server_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn client_local_ipc_routes_privately_and_reconciles_disconnect() {
    use daedalus_proto::actions_v2::client_local::{
        ClientCommand, ClientReply, Completion, DocumentKind, Output, Receipt, Status,
    };
    use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
    use uuid::Uuid;

    async fn execute(stream: &mut IpcStream, call: ActionCall) -> Result<ActionValue, ProtoError> {
        let action_id = call.request.id();
        match send_rpc_result(stream, 7, ClientMessage::ExecuteActionV2(Box::new(call))).await? {
            ResponsePayload::ActionV2(reply) => {
                record_framed_action(
                    "client_local_ipc_routes_privately_and_reconciles_disconnect",
                    action_id,
                );
                Ok(reply.result)
            }
            reply => panic!("Unexpected reply: {reply:?}"),
        }
    }

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("daemon.sock");
    let server = DaemonServer::bind_with_supervisor(
        socket.clone(),
        dir.path().join("runtime"),
        test_supervisor(),
    )
    .await
    .unwrap();
    let (shutdown, done) = oneshot::channel();
    let task = tokio::spawn(server.serve(async {
        let _ = done.await;
    }));
    let mut requester = IpcStream::connect(&socket).await.unwrap();
    let mut desktop = IpcStream::connect(&socket).await.unwrap();
    let mut other = IpcStream::connect(&socket).await.unwrap();
    let session_id = Uuid::new_v4();
    for (client, id) in [(&mut desktop, session_id), (&mut other, Uuid::new_v4())] {
        assert_eq!(
            send_rpc(
                client,
                1,
                ClientMessage::RegisterDesktopClient { session_id: id }
            )
            .await,
            ResponsePayload::Ok
        );
    }
    assert!(
        send_rpc_result(
            &mut requester,
            1,
            ClientMessage::RegisterDesktopClient { session_id }
        )
        .await
        .is_err()
    );
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(session_id),
        request: ActionRequest::PickOpen {
            kind: DocumentKind::Workspace,
        },
    };
    let ActionValue::ClientReceipt(receipt) = execute(&mut requester, call.clone()).await.unwrap()
    else {
        panic!("receipt")
    };
    assert_eq!(
        execute(&mut requester, call.clone()).await.unwrap(),
        ActionValue::ClientReceipt(receipt.clone())
    );
    assert!(
        execute(
            &mut requester,
            ActionCall {
                request: ActionRequest::ClipboardWriteText {
                    text: "another payload".into()
                },
                ..call.clone()
            }
        )
        .await
        .is_err()
    );
    assert!(
        execute(
            &mut requester,
            ActionCall {
                request_id: Some(Uuid::new_v4()),
                request: ActionRequest::ClipboardWriteText {
                    text: "é".repeat(131_073)
                },
                ..call.clone()
            }
        )
        .await
        .is_err()
    );
    let poll = ClientMessage::LocalClient(ClientCommand::Poll);
    assert_eq!(
        send_rpc(&mut other, 2, poll.clone()).await,
        ResponsePayload::LocalClient(ClientReply::Prompt(None))
    );
    let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
        send_rpc(&mut desktop, 2, poll.clone()).await
    else {
        panic!("prompt")
    };
    let status = |receipt| ActionCall {
        request_id: None,
        session_id: None,
        request: ActionRequest::ClientRequestStatus { receipt },
    };
    assert!(
        execute(&mut requester, status(Receipt(call.request_id.unwrap())))
            .await
            .is_err()
    );
    assert!(
        execute(&mut requester, status(Receipt(prompt.approval_id)))
            .await
            .is_err()
    );
    assert_eq!(
        execute(&mut requester, status(receipt.clone()))
            .await
            .unwrap(),
        ActionValue::ClientStatus(Status::Pending)
    );
    let approval_id = prompt.approval_id;
    let begin = ClientMessage::LocalClient(ClientCommand::Begin { approval_id });
    let finish = ClientMessage::LocalClient(ClientCommand::Finish {
        approval_id,
        outcome: Completion::Completed(Output::SelectedFile {
            basename: "private.toml".into(),
            text: "private-text".into(),
        }),
    });
    assert!(send_rpc_result(&mut other, 3, begin.clone()).await.is_err());
    assert!(
        send_rpc_result(&mut desktop, 3, finish.clone())
            .await
            .is_err()
    );
    send_rpc(&mut desktop, 4, begin).await;
    assert_eq!(
        execute(&mut requester, status(receipt.clone()))
            .await
            .unwrap(),
        ActionValue::ClientStatus(Status::Running)
    );
    assert!(
        send_rpc_result(&mut other, 4, finish.clone())
            .await
            .is_err()
    );
    drop(desktop);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if execute(&mut requester, status(receipt.clone()))
                .await
                .unwrap()
                == ActionValue::ClientStatus(Status::Indeterminate)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        execute(&mut requester, call).await.unwrap(),
        ActionValue::ClientReceipt(receipt)
    );
    let mut replacement = IpcStream::connect(&socket).await.unwrap();
    send_rpc(
        &mut replacement,
        1,
        ClientMessage::RegisterDesktopClient { session_id },
    )
    .await;
    assert_eq!(
        send_rpc(&mut replacement, 2, poll).await,
        ResponsePayload::LocalClient(ClientReply::Prompt(None))
    );
    assert!(send_rpc_result(&mut replacement, 3, finish).await.is_err());

    let editor_path = dir.path().join("preview.txt");
    std::fs::write(&editor_path, "first line\nsecond line\n").unwrap();
    for request in [
        ActionRequest::PickSave {
            kind: DocumentKind::Workspace,
            basename: "workspace.toml".into(),
            text: "version = 1\nname = 'Saved workspace'\n".into(),
        },
        ActionRequest::OpenEditor {
            path: editor_path,
            line: Some(2),
            column: Some(3),
        },
        ActionRequest::OpenUrl {
            url: "https://example.invalid/review".into(),
        },
    ] {
        let call = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: Some(session_id),
            request: request.clone(),
        };
        let ActionValue::ClientReceipt(receipt) = execute(&mut requester, call).await.unwrap()
        else {
            panic!("expected a receipt for {}", request.id());
        };
        let poll = ClientMessage::LocalClient(ClientCommand::Poll);
        assert_eq!(
            send_rpc(&mut other, 5, poll.clone()).await,
            ResponsePayload::LocalClient(ClientReply::Prompt(None))
        );
        let ResponsePayload::LocalClient(ClientReply::Prompt(Some(prompt))) =
            send_rpc(&mut replacement, 5, poll).await
        else {
            panic!("expected a desktop prompt for {}", request.id());
        };
        assert_eq!(prompt.request, request);
        let approval_id = prompt.approval_id;
        send_rpc(
            &mut replacement,
            6,
            ClientMessage::LocalClient(ClientCommand::Begin { approval_id }),
        )
        .await;
        send_rpc(
            &mut replacement,
            7,
            ClientMessage::LocalClient(ClientCommand::Finish {
                approval_id,
                outcome: Completion::Completed(Output::Done),
            }),
        )
        .await;
        assert_eq!(
            execute(&mut requester, status(receipt)).await.unwrap(),
            ActionValue::ClientStatus(Status::Completed(Output::Done))
        );
    }
    shutdown.send(()).unwrap();
    task.await.unwrap().unwrap();
}
