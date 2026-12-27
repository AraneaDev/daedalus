use super::{Foreground, MonitorRoot};

/// The caller has verified the root's creation time. ConPTY accepts input
/// for the console as a whole. Neither its pipes nor console membership
/// identify which process will consume the next input record. Never substitute
/// the root, a matching executable or the newest child for a verified reader.
pub(super) fn sample(_root: &MonitorRoot) -> Option<Foreground> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane_actor::PaneHandle;
    use crate::shell_integration::ShellLaunchSpec;
    use crate::supervisor::{Supervisor, collect_descendant_pids};
    use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::{collections::HashMap, path::Path, time::Duration};
    use tokio::{
        sync::broadcast,
        time::{sleep, timeout},
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };

    fn console(dir: &Path, provider: bool) -> PaneHandle {
        let workspace = WorkspaceId::new();
        let id = PaneId::new();
        let mut spawned = Supervisor::detect()
            .spawn_pty(
                workspace,
                id,
                PaneRole::Agent,
                dir,
                240,
                24,
                &ShellLaunchSpec {
                    direct: provider,
                    program: std::env::var("ComSpec").unwrap(),
                    args: vec!["/d".into()],
                    extra_env: HashMap::from([("PROMPT".into(), "shell-ready$G".into())]),
                },
                &HashMap::new(),
            )
            .unwrap();
        if provider {
            spawned.launch_preset = Some("codex".into());
        }
        PaneHandle::spawn(
            workspace,
            id,
            PaneRole::Agent,
            240,
            24,
            spawned,
            broadcast::channel(16).0,
        )
    }

    async fn wait_for(pane: &PaneHandle, marker: &str) {
        timeout(Duration::from_secs(15), async {
            while pane.search(marker.into(), true).await.unwrap().1.is_empty() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("ConPTY did not produce the expected marker");
    }

    async fn manual(pane: &PaneHandle, line: &str) {
        pane.send_input(format!("{line}\r").into_bytes())
            .await
            .unwrap();
    }

    fn watch_process(pid: u32) -> OwnedHandle {
        // SAFETY: OpenProcess returns a new handle on success. Transfer
        // ownership exactly once and keep it open across console teardown.
        let process = unsafe {
            let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            assert!(!raw.is_null(), "cannot monitor process {pid}");
            OwnedHandle::from_raw_handle(raw)
        };
        // SAFETY: the owned process handle is live through the poll.
        let status = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) };
        assert_eq!(status, WAIT_TIMEOUT);
        process
    }

    async fn assert_exited(process: OwnedHandle) {
        timeout(Duration::from_secs(10), async {
            loop {
                // SAFETY: the owned process handle is live through each poll.
                match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
                    WAIT_OBJECT_0 => break,
                    WAIT_TIMEOUT => sleep(Duration::from_millis(20)).await,
                    status => panic!("process wait failed with status {status}"),
                }
            }
        })
        .await
        .expect("ConPTY test process did not exit");
    }

    async fn close_console(pane: &PaneHandle, root: &MonitorRoot) {
        let process = watch_process(root.live_pid().unwrap());
        assert!(root.is_current());
        // Dropping the ConPTY writer can end cmd before taskkill runs. In
        // that case the supervisor cannot certify a tree-wide stop. Verify
        // the pinned shell independently, even when taskkill reports success.
        if !pane.close_confirmed().await {
            eprintln!("Console tree stop unconfirmed, checking the tracked shell directly");
        }
        assert_eq!(root.live_pid(), None);
        assert_exited(process).await;
    }

    #[tokio::test]
    async fn send_observed_turn_windows_writer() {
        let dir = tempfile::tempdir().unwrap();
        let pane = console(dir.path(), true);
        let root = pane.monitor_root().unwrap();
        let outcome = tokio::spawn(exercise_writer(pane.clone())).await;
        close_console(&pane, &root).await;
        outcome.unwrap();
    }

    async fn exercise_writer(pane: PaneHandle) {
        use super::super::{Proof, WriteRequest, rejected};
        use daedalus_proto::{AgentState, programs::SubmitKey};
        use tokio::sync::{mpsc, oneshot};

        let root = pane.monitor_root().unwrap();
        wait_for(&pane, "shell-ready>").await;
        timeout(Duration::from_secs(15), async {
            while pane.summary().await.unwrap().agent_state != Some(AgentState::Idle) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(root.is_current());
        let generation = pane.launch_generation().await.unwrap();
        assert_eq!(
            pane.guarded_prompt("echo forbidden".into()).await,
            Err(rejected())
        );
        assert_eq!(
            pane.launch_prompt(generation, "echo forbidden".into(), None, SubmitKey::Enter)
                .await,
            Err(rejected())
        );
        for state in [AgentState::Idle, AgentState::Thinking] {
            assert_eq!(
                pane.send_observed(state, "echo forbidden".into(), vec![], None)
                    .await,
                Err(rejected())
            );
        }

        // Real selection fails before queueing on ConPTY. Inject a stale entry
        // to exercise the writer independently while a child owns the prompt.
        let proof = Proof {
            target: Foreground {
                pid: root.live_pid().unwrap(),
                start: 1,
                image: std::env::var("ComSpec").unwrap().into(),
            },
            root: root.clone(),
            unread: Default::default(),
            sequence: Default::default(),
            captured: 0,
        };
        let (accepted, decision) = oneshot::channel();
        let (reply, result) = oneshot::channel();
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(WriteRequest {
            proof: Some((proof, accepted)),
            data: b"echo forbidden\r".to_vec(),
            reply,
            written: None,
        })
        .unwrap();
        let pid = root.live_pid().unwrap();
        let initial = collect_descendant_pids(pid);
        manual(&pane, "cmd /d /k prompt child-^ready$G").await;
        wait_for(&pane, "child-ready>").await;
        assert!(root.is_current());
        let mut children = collect_descendant_pids(pid);
        children.retain(|pid| !initial.contains(pid));
        assert_eq!(children.len(), 1);
        let child = watch_process(children[0]);
        let request = rx.recv().await.unwrap();
        let (proof, _) = request.proof.as_ref().unwrap();
        assert!(proof.verify().is_err());
        let mut successor_bytes = Vec::new();
        request.write_to(&mut successor_bytes);
        assert!(successor_bytes.is_empty());
        assert!(decision.await.is_err());
        assert_eq!(result.await.unwrap(), Err(rejected()));
        manual(&pane, "echo manual-^ok").await;
        wait_for(&pane, "manual-ok").await;
        assert!(
            pane.search("forbidden".into(), true)
                .await
                .unwrap()
                .1
                .is_empty()
        );
        manual(&pane, "exit").await;
        assert_exited(child).await;
    }

    #[tokio::test]
    async fn windows_foreground_identity() {
        let dir = tempfile::tempdir().unwrap();
        let pane = console(dir.path(), false);
        let other = console(dir.path(), false);
        let root = pane.monitor_root().unwrap();
        let parallel = other.monitor_root().unwrap();
        let outcome =
            tokio::spawn(exercise(pane.clone(), other.clone(), dir.path().to_owned())).await;
        std::fs::write(dir.path().join("finish"), []).unwrap();
        tokio::join!(
            close_console(&pane, &root),
            close_console(&other, &parallel)
        );
        let (reader, background) = outcome.unwrap();
        tokio::join!(assert_exited(reader), assert_exited(background));
    }

    async fn exercise(
        pane: PaneHandle,
        other: PaneHandle,
        dir: std::path::PathBuf,
    ) -> (OwnedHandle, OwnedHandle) {
        let root = pane.monitor_root().unwrap();
        let parallel = other.monitor_root().unwrap();
        wait_for(&pane, "shell-ready>").await;
        wait_for(&other, "shell-ready>").await;
        assert_ne!(root.live_pid(), parallel.live_pid());
        assert!(root.is_current() && parallel.is_current());
        assert_eq!(Foreground::current(&root), None);

        // Both children share this console. Split the output markers so that
        // command echo cannot be mistaken for a response from either child.
        manual(
            &pane,
            concat!(
                r#"start "" /b powershell.exe -NoProfile -Command ""#,
                "[IO.File]::WriteAllText('background.pid',[string]$PID); ",
                "[Console]::WriteLine('background-'+'ready'); ",
                "for($i=0;$i -lt 600 -and !(Test-Path finish);$i++){Start-Sleep -Milliseconds 100}\"",
            ),
        )
        .await;
        wait_for(&pane, "background-ready").await;
        manual(
            &pane,
            concat!(
                r#"powershell.exe -NoProfile -Command ""#,
                "[IO.File]::WriteAllText('reader.pid',[string]$PID); ",
                "[Console]::WriteLine('reader-'+'ready'); ",
                "$line=[Console]::ReadLine(); ",
                "[Console]::WriteLine('received-'+$PID+'-'+$line)\"",
            ),
        )
        .await;
        wait_for(&pane, "reader-ready").await;
        let pid = |file: &str| {
            std::fs::read_to_string(dir.join(file))
                .unwrap()
                .parse::<u32>()
                .unwrap()
        };
        let reader_pid = pid("reader.pid");
        let background_pid = pid("background.pid");
        assert_ne!(reader_pid, background_pid);
        let reader = watch_process(reader_pid);
        let background = watch_process(background_pid);
        let children = collect_descendant_pids(root.live_pid().unwrap());
        assert!(children.contains(&reader_pid));
        assert!(children.contains(&background_pid));
        assert!(root.is_current() && parallel.is_current());
        assert_eq!(Foreground::current(&root), None);
        assert_eq!(Foreground::current(&parallel), None);

        manual(&other, "echo parallel-^ok").await;
        wait_for(&other, "parallel-ok").await;
        manual(&pane, "manual-input").await;
        wait_for(&pane, &format!("received-{reader_pid}-manual-input")).await;
        assert!(
            other
                .search("manual-input".into(), true)
                .await
                .unwrap()
                .1
                .is_empty()
        );
        (reader, background)
    }
}
