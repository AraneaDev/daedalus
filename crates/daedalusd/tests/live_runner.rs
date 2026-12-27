#![cfg(any(target_os = "linux", target_os = "macos"))]

use daedalus_proto::{
    ClientMessage, PaneId, Request, ResponsePayload, ServerMessage, read_frame,
    transport::IpcStream, write_frame,
};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

async fn request(client: &mut IpcStream, payload: ClientMessage) -> ResponsePayload {
    write_frame(client, &Request { id: 1, payload })
        .await
        .unwrap();
    let Some(ServerMessage::Response { id: 1, result }) = read_frame(client).await.unwrap() else {
        panic!("expected reply")
    };
    result.unwrap()
}

async fn connect(socket: &Path) -> IpcStream {
    let mut client = IpcStream::connect(socket).await.unwrap();
    assert_eq!(
        request(
            &mut client,
            ClientMessage::Authenticate {
                token: "test-session-only".into()
            }
        )
        .await,
        ResponsePayload::Ok
    );
    client
}

async fn pane(client: &mut IpcStream) -> PaneId {
    let ResponsePayload::Workspaces(workspaces) =
        request(client, ClientMessage::ListWorkspaces).await
    else {
        panic!("expected workspace")
    };
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0].panes.len(), 1);
    workspaces[0].panes[0].id
}

async fn screen(client: &mut IpcStream, pane_id: PaneId, needle: &str) -> String {
    loop {
        let ResponsePayload::Snapshot(frame) =
            request(client, ClientMessage::GetSnapshot { pane_id }).await
        else {
            panic!("expected screen")
        };
        let text = frame
            .rows_data
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        if text.contains(needle) {
            return text;
        }
        sleep(Duration::from_millis(40)).await;
    }
}

async fn until(log: &Path, needle: &str) {
    timeout(Duration::from_secs(18), async {
        while !fs::read_to_string(log).unwrap().contains(needle) {
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {needle}: {}", fs::read_to_string(log).unwrap()));
}

#[tokio::test]
async fn failed_candidate_keeps_socket_then_success_keeps_screen_pid_and_one_reconnect() {
    timeout(Duration::from_secs(60), handoff()).await.unwrap();
}

#[tokio::test]
async fn impossible_socket_path_rejected_before_launch() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .current_dir(dir.path())
        .arg("--socket")
        .arg(dir.path().join("x".repeat(120)))
        .args(["--live-runner", "/bin/sh", "-c", "touch started"])
        .output()
        .await
        .unwrap();
    assert!(!result.status.success());
    assert!(!dir.path().join("started").exists());
}

async fn handoff() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let dir = root.path();
    let socket = dir.join("session/daemon.sock");
    let log = dir.join("output");
    let executable = dir.join("daedalusd");
    let program = env!("CARGO_BIN_EXE_daedalusd");
    fs::copy(program, &executable).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut parent=Command::new(&executable).current_dir(dir)
        .env_clear().env("PATH","/usr/bin:/bin").env("HOME",dir)
        .env("DAEDALUS_AUTH_TOKEN","test-session-only")
        .arg("--socket").arg(&socket).args(["--live-runner","/bin/sh","-c",
        "echo $$ >> starts; echo BEFORE-$$; while [ ! -e proceed ]; do sleep 0.05; done; echo DURING-$$; read line; echo AFTER-$$-$line; exec sleep 90"])
        .stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap()).kill_on_drop(true).spawn().unwrap();
    let pid = Pid::from_raw(parent.id().unwrap() as i32);
    until(&log, "ready, daemon").await;
    let mut client = connect(&socket).await;
    let id = pane(&mut client).await;
    screen(&mut client, id, "BEFORE-").await;
    let starts = fs::read_to_string(dir.join("starts")).unwrap();
    let job = starts.trim().parse::<i32>().unwrap();
    let old_daemon = owner(&client);

    fs::remove_file(&executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Keeping active daemon").await;
    assert_eq!(pane(&mut client).await, id);
    fs::write(&log, "").unwrap();

    // A replacement that cannot speak the protocol never receives the public path.
    fs::write(dir.join("broken"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(dir.join("broken"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(dir.join("broken"), &executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Keeping active daemon").await;
    assert_eq!(pane(&mut client).await, id);
    assert_eq!(pane(&mut connect(&socket).await).await, id);
    kill(Pid::from_raw(job), None).unwrap();

    fs::copy(program, dir.join("replacement")).unwrap();
    fs::set_permissions(dir.join("replacement"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(dir.join("replacement"), &executable).unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    fs::write(dir.join("proceed"), "").unwrap();
    until(&log, "Live daemon ready").await;
    assert!(exited(old_daemon));
    assert!(
        read_frame::<_, ServerMessage>(&mut client)
            .await
            .unwrap()
            .is_none()
    );
    let mut replacement = connect(&socket).await;
    assert_eq!(pane(&mut replacement).await, id);
    let response = request(
        &mut replacement,
        ClientMessage::SendInput {
            pane_id: id,
            data: b"continue\r".to_vec(),
        },
    )
    .await;
    assert_eq!(response, ResponsePayload::Ok);
    let frame = screen(&mut replacement, id, &format!("AFTER-{job}-continue")).await;
    assert!(
        frame.contains(&format!("BEFORE-{job}")) && frame.contains(&format!("DURING-{job}")),
        "{frame}"
    );
    assert_eq!(fs::read_to_string(dir.join("starts")).unwrap(), starts);
    kill(Pid::from_raw(job), None).unwrap();
    // Identify the worker on this connection, independently of interleaved stderr.
    let worker = owner(&replacement);
    assert!(worker > 1 && worker != pid.as_raw() && worker != old_daemon);
    kill(Pid::from_raw(worker), Signal::SIGKILL).unwrap();
    until(&log, "Runner retained").await;
    kill(Pid::from_raw(job), None).unwrap();
    // An unexpected entry must block publication. Once it is removed, a
    // separate reload of the restored binary can republish the retained job.
    fs::remove_file(&socket).unwrap();
    fs::write(&socket, "occupied").unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Runner retained offline: Active socket changed").await;
    assert_eq!(fs::read_to_string(&socket).unwrap(), "occupied");
    fs::remove_file(&socket).unwrap();
    fs::copy(program, dir.join("restored")).unwrap();
    fs::set_permissions(dir.join("restored"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(dir.join("restored"), &executable).unwrap();
    fs::write(&log, "").unwrap();
    kill(pid, Signal::SIGUSR2).unwrap();
    until(&log, "Live daemon ready").await;
    screen(
        &mut connect(&socket).await,
        id,
        &format!("AFTER-{job}-continue"),
    )
    .await;
    assert_eq!(fs::read_to_string(dir.join("starts")).unwrap(), starts);
    kill(pid, Signal::SIGTERM).unwrap();
    assert!(parent.wait().await.unwrap().success());
    assert!(!socket.exists());
}

#[tokio::test]
async fn handoff_preserves_independent_pty_roles_dimensions_history_and_input() {
    timeout(Duration::from_secs(60), async {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let dir = root.path();
        let socket = dir.join("session/daemon.sock");
        let log = dir.join("output");
        let jobs = ["service", "runner", "agent"].map(|role| serde_json::json!({
            "role": role,
            "argv": ["/bin/sh", "-c", format!("echo $$ > {role}; seq 1 50; echo READY-$$; read line; echo {role}-$$-$line; exec sleep 90")]
        }));
        let mut parent=Command::new(env!("CARGO_BIN_EXE_daedalusd")).current_dir(dir)
            .env_clear().env("PATH","/usr/bin:/bin").env("HOME",dir)
            .env("DAEDALUS_AUTH_TOKEN","test-session-only")
            .arg("--socket").arg(&socket).arg("--live-panes").arg(serde_json::to_string(&jobs).unwrap())
            .stdout(Stdio::null()).stderr(fs::File::create(&log).unwrap()).kill_on_drop(true).spawn().unwrap();
        let pid = Pid::from_raw(parent.id().unwrap() as i32);
        until(&log,"ready, daemon").await;
        let mut client = connect(&socket).await;
        let ResponsePayload::Workspaces(workspaces) = request(&mut client,ClientMessage::ListWorkspaces).await else {panic!()};
        assert_eq!(workspaces.len(),1);
        assert_eq!(workspaces[0].panes.len(),3);
        let mut jobs = Vec::new();
        for (index,pane) in workspaces[0].panes.iter().enumerate() {
            let role = pane.role.label().to_lowercase();
            let id = pane.id;
            let cols = 90 + index as u16;
            screen(&mut client,id,"READY-").await;
            let job = fs::read_to_string(dir.join(&role)).unwrap().trim().to_owned();
            request(&mut client,ClientMessage::ResizePane {pane_id:id,cols,rows:18}).await;
            let history = ClientMessage::GetScrollback { pane_id:id, offset_from_bottom: 18, count: 10 };
            let before = request(&mut client,history.clone()).await;
            assert!(matches!(&before,ResponsePayload::ScrollbackRows{rows,..} if !rows.is_empty()));
            jobs.push((id,role,job,cols,history,before));
        }
        kill(pid,Signal::SIGUSR2).unwrap();
        until(&log,"Live daemon ready").await;
        let mut client=connect(&socket).await;
        for (id,role,job,cols,history,before) in jobs {
            assert_eq!(request(&mut client,history).await,before);
            let ResponsePayload::Snapshot(frame) = request(&mut client,ClientMessage::GetSnapshot{pane_id:id}).await else {panic!()};
            assert_eq!((frame.cols,frame.rows),(cols,18));
            request(&mut client,ClientMessage::SendInput{pane_id:id,data:format!("hello-{cols}\r").into_bytes()}).await;
            screen(&mut client,id,&format!("{role}-{job}-hello-{cols}")).await;
        }
        kill(pid,Signal::SIGTERM).unwrap();
        assert!(parent.wait().await.unwrap().success());
    }).await.unwrap();
}

#[tokio::test]
async fn handoff_full_screen_editor_and_shell_across_batches() {
    for count in [65, 1, 16, 17, 64] {
        timeout(Duration::from_secs(90), full_screen_session(count, false))
            .await
            .unwrap();
    }
}

fn exited(pid: i32) -> bool {
    assert!(pid > 1);
    kill(Pid::from_raw(pid), None) == Err(nix::errno::Errno::ESRCH)
}

fn owner(client: &IpcStream) -> i32 {
    let IpcStream::Unix(stream) = client else {
        panic!("expected Unix socket")
    };
    stream.peer_cred().unwrap().pid().unwrap()
}

#[tokio::test]
async fn handoff_second_batch_interrupted() {
    // The supervisor passes a duplex control socket as stdin to its candidate.
    if std::env::var_os("INTERRUPT_LIVE_BATCH").is_some() {
        use daedalusd::supervisor::LiveCapabilities;
        use std::os::fd::AsFd;
        let fd = std::io::stdin().as_fd().try_clone_to_owned().unwrap();
        let stream = std::os::unix::net::UnixStream::from(fd);
        stream.set_nonblocking(true).unwrap();
        let mut stream = tokio::net::UnixStream::from_std(stream).unwrap();
        #[derive(serde::Deserialize)]
        struct Offer {
            limits: LiveCapabilities,
            count: usize,
        }
        let Offer { limits, count } = read_frame(&mut stream).await.unwrap().unwrap();
        assert_eq!(count, 17);
        write_frame(&mut stream, &limits).await.unwrap();
        let _: serde::de::IgnoredAny = read_frame(&mut stream).await.unwrap().unwrap();
        let (offset, batch): (usize, Vec<(daedalus_proto::PaneSummary, u32)>) =
            read_frame(&mut stream).await.unwrap().unwrap();
        assert_eq!((offset, batch.len()), (0, 16));
        fs::write("first-batch", std::process::id().to_string()).unwrap();
        return;
    }
    timeout(Duration::from_secs(90), full_screen_session(17, true))
        .await
        .unwrap();
}

async fn reload(dir: &Path, pid: Pid, mut client: IpcStream, interrupt: bool) -> IpcStream {
    let socket = dir.join("session/daemon.sock");
    let log = dir.join("output");
    let old_owner = owner(&client);
    let inode = socket.metadata().unwrap().ino();
    if interrupt {
        let script = dir.join("candidate");
        fs::write(
            &script,
            r#"#!/bin/sh
export INTERRUPT_LIVE_BATCH=1
exec "$LIVE_TEST_BIN" --nocapture --exact handoff_second_batch_interrupted
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(script, dir.join("daedalusd")).unwrap();
    }
    kill(pid, Signal::SIGUSR2).unwrap();
    if interrupt {
        until(&log, "Keeping active daemon").await;
        let candidate = fs::read_to_string(dir.join("first-batch"))
            .unwrap_or_else(|_| panic!("{}", fs::read_to_string(&log).unwrap()));
        let candidate = candidate.trim().parse().unwrap();
        while !exited(candidate) {
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(socket.metadata().unwrap().ino(), inode);
        assert_eq!(owner(&connect(&socket).await), old_owner);
    } else {
        until(&log, "Live daemon ready").await;
        assert!(
            read_frame::<_, ServerMessage>(&mut client)
                .await
                .unwrap()
                .is_none()
        );
        assert!(exited(old_owner));
        client = connect(&socket).await;
        assert_ne!(owner(&client), old_owner);
        assert_ne!(socket.metadata().unwrap().ino(), inode);
    }
    client
}

async fn full_screen_session(count: usize, interrupt: bool) {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let dir = root.path();
    let socket = dir.join("session/daemon.sock");
    let log = dir.join("output");
    // A deterministic editor fixture enters the alternate screen and keeps
    // an unfinished line in the PTY while the daemon changes.
    let jobs: Vec<_> = (0..count).map(|i| {
        let setup = if i == 0 {
            r"printf '\033[?1049h\033[?2004h\033[?1h\033[?25l\033[7;9HEDITOR'"
        } else {
            // Shell builtins keep all 64 fixtures idle between input writes.
            "i=0; while [ $i -lt 50 ]; do echo $i; i=$((i+1)); done; echo SHELL"
        };
        let script = format!(r#"echo $$ >> starts; stty -echo; {setup}; while read -r line; do echo "$line" >> input-{i}; echo "saved-$line"; done"#);
        serde_json::json!({"role":if i==0 {"runner"} else {"service"}, "argv":["/bin/sh","-c",script]})
    }).collect();
    let mut executable = Path::new(env!("CARGO_BIN_EXE_daedalusd")).to_owned();
    if interrupt {
        let copy = dir.join("daedalusd");
        fs::copy(&executable, &copy).unwrap();
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o700)).unwrap();
        executable = copy;
    }
    let mut parent = Command::new(&executable)
        .env_clear()
        .env("LIVE_TEST_BIN", std::env::current_exe().unwrap())
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("DAEDALUS_AUTH_TOKEN", "test-session-only")
        .env("TOKIO_WORKER_THREADS", "2")
        .arg("--socket")
        .arg(&socket)
        .arg("--live-panes")
        .arg(serde_json::to_string(&jobs).unwrap())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log).unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    if count > 64 {
        assert!(!parent.wait().await.unwrap().success());
        assert!(fs::read_to_string(log).unwrap().contains("over capacity"));
        assert!(!dir.join("starts").exists());
        return;
    }
    let pid = Pid::from_raw(parent.id().unwrap() as i32);
    until(&log, "ready, daemon").await;
    let mut client = connect(&socket).await;
    let ResponsePayload::Workspaces(workspaces) =
        request(&mut client, ClientMessage::ListWorkspaces).await
    else {
        panic!()
    };
    assert_eq!(workspaces[0].panes.len(), count);
    let mut frames = Vec::new();
    for pane in &workspaces[0].panes {
        let pane_id = pane.id;
        let editor = pane.role == daedalus_proto::PaneRole::Runner;
        screen(
            &mut client,
            pane_id,
            if editor { "EDITOR" } else { "SHELL" },
        )
        .await;
        assert_eq!(
            request(
                &mut client,
                ClientMessage::SendInput {
                    pane_id,
                    data: b"part".to_vec()
                }
            )
            .await,
            ResponsePayload::Ok
        );
        let ResponsePayload::Snapshot(frame) =
            request(&mut client, ClientMessage::GetSnapshot { pane_id }).await
        else {
            panic!()
        };
        assert_eq!(frame.terminal_modes.alternate_screen, editor);
        if editor {
            assert!(
                frame.terminal_modes.bracketed_paste && frame.terminal_modes.application_cursor
            );
            assert!(!frame.cursor.visible);
            assert_eq!((frame.cursor.row, frame.cursor.col), (6, 14));
        } else {
            assert!(frame.scrollback_len > 0);
        }
        let history = ClientMessage::GetScrollback {
            pane_id,
            offset_from_bottom: 0,
            count: 100,
        };
        let before = request(&mut client, history.clone()).await;
        if !editor {
            assert!(
                matches!(&before, ResponsePayload::ScrollbackRows { rows, .. } if !rows.is_empty())
            );
        }
        frames.push((frame, history, before));
    }
    let starts = fs::read_to_string(dir.join("starts")).unwrap();
    assert_eq!(starts.lines().count(), count);
    client = reload(dir, pid, client, interrupt).await;
    for job in starts.lines() {
        kill(Pid::from_raw(job.parse().unwrap()), None).unwrap();
    }
    for (frame, history, before) in frames {
        assert_eq!(request(&mut client, history).await, before);
        let pane_id = frame.pane_id;
        let ResponsePayload::Snapshot(mut after) =
            request(&mut client, ClientMessage::GetSnapshot { pane_id }).await
        else {
            panic!("missing replacement screen")
        };
        // Runner elapsed time can emit metadata-only deltas during handoff.
        // Compare terminal state independently of the advancing clock.
        assert!(after.seq >= frame.seq);
        after.seq = frame.seq;
        if let (Some(a), Some(b)) = (&mut after.insight, &frame.insight) {
            assert!(a.elapsed_secs >= b.elapsed_secs);
            a.elapsed_secs = b.elapsed_secs;
        }
        assert!(
            after == frame,
            "terminal state changed during handoff for {pane_id}"
        );
        assert_eq!(
            request(
                &mut client,
                ClientMessage::SendInput {
                    pane_id,
                    data: b"ial\rend\r".to_vec()
                }
            )
            .await,
            ResponsePayload::Ok
        );
        screen(&mut client, pane_id, "saved-end").await;
    }
    for i in 0..count {
        assert_eq!(
            fs::read_to_string(dir.join(format!("input-{i}"))).unwrap(),
            "partial\nend\n"
        );
    }
    assert_eq!(fs::read_to_string(dir.join("starts")).unwrap(), starts);
    kill(pid, Signal::SIGTERM).unwrap();
    assert!(parent.wait().await.unwrap().success());
}

#[tokio::test]
async fn handoff_preserves_playing_graphics_while_pty_is_idle() {
    async fn image(client: &mut IpcStream, pane_id: PaneId) -> daedalus_proto::InlineImage {
        let ResponsePayload::Snapshot(frame) =
            request(client, ClientMessage::GetSnapshot { pane_id }).await
        else {
            panic!("expected screen")
        };
        let mut images = frame.rows_data.into_iter().flat_map(|row| row.images);
        let image = images.next().expect("missing animated image");
        assert!(images.next().is_none());
        image
    }

    timeout(Duration::from_secs(60), async {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let dir = root.path();
        let socket = dir.join("session/daemon.sock");
        let log = dir.join("output");
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../daedalus-vt/tests/graphics.json")).unwrap();
        let mut output: String = fixture["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| command.as_str().unwrap())
            .collect();
        // Keep the fixture looping even on a slow handoff.
        output.push_str("\x1b_Ga=a,i=3,s=3,v=1\x1b\\PLAYING");
        let mut parent = Command::new(env!("CARGO_BIN_EXE_daedalusd"))
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir)
            .env("DAEDALUS_AUTH_TOKEN", "test-session-only")
            .arg("--socket")
            .arg(&socket)
            .args([
                "--live-runner",
                "/bin/sh",
                "-c",
                r#"stty -echo; read start; printf '%s' "$1"; exec sleep 90"#,
                "sh",
            ])
            .arg(output)
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = Pid::from_raw(parent.id().unwrap() as i32);
        until(&log, "ready, daemon").await;
        let mut client = connect(&socket).await;
        let pane_id = pane(&mut client).await;
        assert_eq!(
            request(
                &mut client,
                ClientMessage::SendInput {
                    pane_id,
                    data: b"start\r".to_vec(),
                }
            )
            .await,
            ResponsePayload::Ok
        );
        screen(&mut client, pane_id, "PLAYING").await;
        sleep(Duration::from_millis(40)).await;
        let before = image(&mut client, pane_id).await;
        let animation = before.animation.as_ref().unwrap();
        assert!(animation.playing && animation.elapsed_ms > 0);
        assert_eq!(animation.frames.len(), 2);

        kill(pid, Signal::SIGUSR2).unwrap();
        until(&log, "Live daemon ready").await;
        let mut replacement = connect(&socket).await;
        let mut after = image(&mut replacement, pane_id).await;
        let resumed = after.animation.as_mut().unwrap();
        assert!(resumed.elapsed_ms > animation.elapsed_ms);
        resumed.elapsed_ms = animation.elapsed_ms;
        assert_eq!(after, before);
        kill(pid, Signal::SIGTERM).unwrap();
        assert!(parent.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
