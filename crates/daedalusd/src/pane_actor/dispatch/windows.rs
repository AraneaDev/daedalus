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
    use std::{collections::HashMap, path::Path, time::Duration};
    use tokio::{
        sync::broadcast,
        time::{sleep, timeout},
    };

    fn console(dir: &Path) -> PaneHandle {
        let workspace = WorkspaceId::new();
        let id = PaneId::new();
        let spawned = Supervisor::detect()
            .spawn_pty(
                workspace,
                id,
                PaneRole::Agent,
                dir,
                240,
                24,
                &ShellLaunchSpec {
                    direct: false,
                    program: std::env::var("ComSpec").unwrap(),
                    args: vec!["/d".into()],
                    extra_env: HashMap::from([("PROMPT".into(), "shell-ready$G".into())]),
                },
                &HashMap::new(),
            )
            .unwrap();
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

    #[tokio::test]
    async fn windows_foreground_identity() {
        let dir = tempfile::tempdir().unwrap();
        let pane = console(dir.path());
        let other = console(dir.path());
        let root = pane.monitor_root().unwrap();
        let parallel = other.monitor_root().unwrap();
        let outcome =
            tokio::spawn(exercise(pane.clone(), other.clone(), dir.path().to_owned())).await;
        let closed = tokio::join!(pane.close_confirmed(), other.close_confirmed());
        outcome.unwrap();
        assert_eq!(closed, (true, true));
        assert_eq!(root.live_pid(), None);
        assert_eq!(parallel.live_pid(), None);
    }

    async fn exercise(pane: PaneHandle, other: PaneHandle, dir: std::path::PathBuf) {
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
                "[Console]::WriteLine('background-'+'ready'); Start-Sleep 60\"",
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
    }
}
