//! Ephemeral PTYs. Only the authenticated owner can address a job, and its
//! output never enters the workspace journal, event stream or recovery data.
use super::{
    Registry,
    panes::{PaneInstallKind, PaneLaunch},
};
use crate::pane_actor::PaneHandle;
use daedalus_proto::{JobKey, JobPage, PaneRole, ProtoError, WorkspaceId};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

const CAPACITY: usize = 64;
const HISTORY: usize = 1 << 20;
const PAGE: usize = 64 << 10;
const RETENTION: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobOwner {
    Local,
    Token([u8; 32]),
}

#[derive(Default)]
pub(crate) struct Log {
    #[cfg(unix)]
    pub(crate) draining: bool,
    bytes: VecDeque<u8>,
    end: u64,
    turn: u64,
    exit: Option<(Instant, Option<i32>)>,
}

pub(crate) type JobOutput = Arc<Mutex<Log>>;

impl Log {
    pub(crate) fn append(&mut self, bytes: &[u8], completed_turns: u64) {
        self.turn += completed_turns;
        self.end += bytes.len() as u64;
        let keep = &bytes[bytes.len().saturating_sub(HISTORY)..];
        let discard = (self.bytes.len() + keep.len()).saturating_sub(HISTORY);
        self.bytes.drain(..discard);
        self.bytes.extend(keep);
    }

    pub(crate) fn finish(&mut self, code: Option<i32>) {
        self.exit = Some((Instant::now(), code));
    }

    fn page(&self, after: u64) -> Result<JobPage, ProtoError> {
        if after > self.end {
            return Err(ProtoError::InvalidRequest(
                "Job offset exceeds output length.".into(),
            ));
        }
        let base = self.end - self.bytes.len() as u64;
        let start = after.max(base);
        let next = self.end.min(start.saturating_add(PAGE as u64));
        Ok(JobPage {
            next,
            bytes: self
                .bytes
                .range((start - base) as usize..(next - base) as usize)
                .copied()
                .collect(),
            truncated: after < base,
            exit: self.exit.filter(|_| next == self.end).map(|(_, code)| code),
            turn: self.turn,
        })
    }
}

struct Entry {
    workspace: WorkspaceId,
    owner: JobOwner,
    output: JobOutput,
    handle: Option<PaneHandle>,
}

type Entries = HashMap<JobKey, Entry>;

#[derive(Default)]
pub(crate) struct Jobs {
    entries: Arc<Mutex<Entries>>,
    cleanup: OnceLock<()>,
}

fn unavailable() -> ProtoError {
    ProtoError::InvalidRequest("Job unavailable on this daemon or expired.".into())
}

impl Entry {
    fn expired(&self) -> bool {
        self.output
            .lock()
            .unwrap()
            .exit
            .is_some_and(|(end, _)| end.elapsed() >= RETENTION)
    }
}

fn expire(entries: &mut Entries) {
    entries.retain(|_, entry| !entry.expired());
}

// A cancelled launch must also return its slot.
struct Reservation<'a> {
    jobs: &'a Jobs,
    key: JobKey,
    installed: bool,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.installed {
            self.jobs.entries.lock().unwrap().remove(&self.key);
        }
    }
}

impl Jobs {
    fn reserve(
        &self,
        key: JobKey,
        workspace: WorkspaceId,
        owner: JobOwner,
        output: JobOutput,
    ) -> Result<Reservation<'_>, ProtoError> {
        let mut entries = self.entries.lock().unwrap();
        expire(&mut entries);
        if entries.len() >= CAPACITY {
            return Err(ProtoError::InvalidRequest(
                "Job limit reached. Remove a completed job.".into(),
            ));
        }
        self.cleanup.get_or_init(|| {
            let weak = Arc::downgrade(&self.entries);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let Some(entries) = weak.upgrade() else { break };
                    expire(&mut entries.lock().unwrap());
                }
            });
        });
        entries.insert(
            key,
            Entry {
                workspace,
                owner,
                output,
                handle: None,
            },
        );
        Ok(Reservation {
            jobs: self,
            key,
            installed: false,
        })
    }

    fn get(entries: &Entries, key: JobKey, owner: JobOwner) -> Result<&Entry, ProtoError> {
        entries
            .get(&key)
            .filter(|entry| entry.owner == owner && !entry.expired())
            .ok_or_else(unavailable)
    }

    pub(crate) fn read(
        &self,
        key: JobKey,
        owner: JobOwner,
        after: u64,
    ) -> Result<JobPage, ProtoError> {
        let output = Self::get(&self.entries.lock().unwrap(), key, owner)?
            .output
            .clone();
        output.lock().unwrap().page(after)
    }

    pub(crate) fn remove(&self, key: JobKey, owner: JobOwner) -> Result<(), ProtoError> {
        let mut entries = self.entries.lock().unwrap();
        let entry = Self::get(&entries, key, owner)?;
        if entry.output.lock().unwrap().exit.is_none() {
            return Err(ProtoError::InvalidRequest(
                "Interrupt the running job before removing it.".into(),
            ));
        }
        entries.remove(&key);
        Ok(())
    }

    pub(crate) async fn interrupt(
        &self,
        key: JobKey,
        owner: JobOwner,
    ) -> Result<WorkspaceId, ProtoError> {
        let (workspace, handle) = {
            let entries = self.entries.lock().unwrap();
            let entry = Self::get(&entries, key, owner)?;
            (
                entry.workspace,
                entry.handle.clone().ok_or_else(unavailable)?,
            )
        };
        handle.close().await;
        Ok(workspace)
    }

    pub(super) fn running(&self, workspace: WorkspaceId) -> Vec<PaneHandle> {
        self.entries
            .lock()
            .unwrap()
            .values()
            .filter(|entry| {
                entry.workspace == workspace && entry.output.lock().unwrap().exit.is_none()
            })
            .filter_map(|entry| entry.handle.clone())
            .collect()
    }

    pub(super) async fn stop_workspace(&self, workspace: WorkspaceId) {
        for handle in self.running(workspace) {
            handle.close().await;
        }
    }

    #[cfg(all(test, unix))]
    fn finished(&self, key: JobKey) -> bool {
        self.entries.lock().unwrap()[&key]
            .output
            .lock()
            .unwrap()
            .exit
            .is_some()
    }
}

impl Registry {
    pub(crate) async fn run_job(
        &self,
        workspace: WorkspaceId,
        argv: Vec<String>,
        authorize: impl FnOnce() -> Result<JobOwner, ProtoError>,
    ) -> Result<JobKey, ProtoError> {
        if argv.first().is_none_or(|arg| arg.is_empty())
            || argv.iter().any(|arg| arg.contains('\0'))
        {
            return Err(ProtoError::InvalidRequest(
                "Provide an executable and valid arguments.".into(),
            ));
        }
        let _lifecycle = self.lock_workspace_lifecycle(workspace).await?;
        let launch = PaneLaunch::new(
            workspace,
            PaneRole::Service,
            Some(argv),
            80,
            24,
            PaneInstallKind::Extra,
        );
        let key = JobKey {
            instance: self.action_cursor().await.epoch,
            job: Uuid::new_v4(),
            pane: launch.pane_id,
        };
        let owner = authorize()?;
        let output = JobOutput::default();
        let mut reservation = self.jobs.reserve(key, workspace, owner, output.clone())?;
        let handle = Box::pin(self.prepare_pty(launch, Some(output)))
            .await?
            .handle;
        self.jobs
            .entries
            .lock()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .handle = Some(handle);
        reservation.installed = true;
        Ok(key)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        shell_integration::ShellIntegration,
        supervisor::{IsolationMode, Supervisor},
    };
    use tokio::time::{sleep, timeout};

    async fn start(registry: &Registry, workspace: WorkspaceId, script: &str) -> JobKey {
        registry
            .run_job(
                workspace,
                vec!["/bin/sh".into(), "-c".into(), script.into()],
                || Ok(OWNER),
            )
            .await
            .unwrap()
    }
    const OWNER: JobOwner = JobOwner::Local;

    async fn setup() -> (tempfile::TempDir, Registry, WorkspaceId) {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(dir.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
        );
        let ws = registry
            .create_workspace("alpha".into(), dir.path().to_owned(), Default::default())
            .await
            .unwrap();
        (dir, registry, ws.id)
    }

    async fn completed(registry: &Registry, key: JobKey) -> JobPage {
        timeout(Duration::from_secs(8), async {
            while !registry.jobs.finished(key) {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        registry.jobs.read(key, OWNER, 0).unwrap()
    }

    #[tokio::test]
    async fn job_exit_before_first_read() {
        let (_dir, r, w) = setup().await;
        let key = start(&r, w, "printf done; exit 17").await;
        let last = completed(&r, key).await;
        assert_eq!(last.exit, Some(Some(17)));
        assert_eq!(last.bytes, b"done");
        assert_eq!(r.jobs.read(key, OWNER, 0).unwrap(), last);
        assert!(r.jobs.read(key, JobOwner::Token([1; 32]), 0).is_err());
        assert!(
            r.jobs
                .read(
                    JobKey {
                        instance: Uuid::new_v4(),
                        ..key
                    },
                    OWNER,
                    0
                )
                .is_err()
        );
        assert!(r.get_pane(key.pane).await.is_err());
        let signalled = start(&r, w, "kill -TERM $$").await;
        assert_eq!(completed(&r, signalled).await.exit, Some(None));
        let late = start(&r, w, "exec </dev/null >/dev/null 2>&1; sleep 0.4; exit 19").await;
        assert_eq!(completed(&r, late).await.exit, Some(Some(19)));
    }

    #[tokio::test]
    async fn job_writer_close_preserves_exact_bytes_with_open_slave() {
        use std::os::unix::fs::OpenOptionsExt;
        let (dir, r, w) = setup().await;
        let key = start(&r, w, "tty > slave; printf running; while [ ! -e unblock ]; do sleep .1; done; printf persisted").await;
        timeout(Duration::from_secs(5), async {
            while r.jobs.read(key, OWNER, 0).unwrap().bytes != b"running" {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let path = std::fs::read_to_string(dir.path().join("slave")).unwrap();
        let _slave = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOCTTY)
            .open(path.trim())
            .unwrap();
        std::fs::write(dir.path().join("unblock"), "").unwrap();
        let page = completed(&r, key).await;
        assert_eq!(page.exit, Some(Some(0)));
        assert_eq!(page.bytes, b"runningpersisted");
    }

    #[tokio::test]
    async fn job_writer_close_does_not_submit_input_on_interrupt() {
        let (_dir, r, w) = setup().await;
        let key = start(
            &r,
            w,
            "trap 'printf stopped; exit 23' TERM; printf ready; read line; printf injected",
        )
        .await;
        timeout(Duration::from_secs(5), async {
            while r.jobs.read(key, OWNER, 0).unwrap().bytes != b"ready" {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        r.jobs.interrupt(key, OWNER).await.unwrap();
        let page = completed(&r, key).await;
        assert_eq!(page.bytes, b"readystopped");
        assert_eq!(page.exit, Some(Some(23)));
    }

    #[tokio::test]
    async fn job_writer_close_preserves_quick_commands_and_real_newlines() {
        let (_dir, r, w) = setup().await;
        for _ in 0..8 {
            let key = start(&r, w, "printf running; printf persisted").await;
            assert_eq!(completed(&r, key).await.bytes, b"runningpersisted");
        }
        let key = start(&r, w, r"stty onlcr opost; printf 'done\n'").await;
        assert_eq!(completed(&r, key).await.bytes, b"done\r\n");
    }

    #[tokio::test]
    async fn job_limits() {
        let (_dir, r, w) = setup().await;
        let key = start(&r, w, "exec sleep 30").await;
        assert!(r.jobs.remove(key, OWNER).is_err());
        r.jobs.interrupt(key, OWNER).await.unwrap();
        assert_eq!(completed(&r, key).await.exit, Some(None));
        r.jobs.remove(key, OWNER).unwrap();
        assert!(r.jobs.read(key, OWNER, 0).is_err());
        let mut log = Log::default();
        log.append(&vec![1; 1_048_584], 2);
        log.finish(Some(17));
        let overflow = log.page(0).unwrap();
        assert!(overflow.truncated && log.bytes.len() <= 1_048_576);
        assert_eq!(overflow.turn, 2);
        assert_eq!(overflow.next, 65_544);
        assert_eq!(overflow.exit, None);
        assert_eq!(log.page(1_048_584).unwrap().exit, Some(Some(17)));
    }

    #[tokio::test]
    async fn job_slow_reader_drains_final_page() {
        let (_dir, r, w) = setup().await;
        let key = start(
            &r,
            w,
            "dd if=/dev/zero bs=4096 count=257 2>/dev/null; printf tail; exit 17",
        )
        .await;
        let mut page = completed(&r, key).await;
        assert!(page.truncated);
        assert_eq!(page.next, 4096 + 4 + PAGE as u64);
        for _ in 1..HISTORY / PAGE {
            assert_eq!(page.exit, None);
            assert_eq!(page.bytes.len(), PAGE);
            page = r.jobs.read(key, OWNER, page.next).unwrap();
            assert!(!page.truncated);
        }
        assert_eq!(page.exit, Some(Some(17)));
        assert!(page.bytes.ends_with(b"tail"));
    }

    #[tokio::test]
    async fn job_turns_and_interrupt_drain() {
        let (_dir, r, w) = setup().await;
        let script = r#"trap 'printf tail; exit 23' TERM
for state in working idle idle working blocked:kind=permission idle working done; do
    printf '\033]7501;state=%s\007' "$state"
done
printf ready
while :; do read line; done"#;
        let key = start(&r, w, script).await;
        timeout(Duration::from_secs(5), async {
            while !r
                .jobs
                .read(key, OWNER, 0)
                .unwrap()
                .bytes
                .ends_with(b"ready")
            {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        r.jobs.interrupt(key, OWNER).await.unwrap();
        let page = completed(&r, key).await;
        assert!(page.bytes.ends_with(b"tail"));
        assert_eq!(page.exit, Some(Some(23)));
        assert_eq!(page.turn, 2);
    }

    #[tokio::test]
    async fn job_capacity_expiry_and_workspace_stop() {
        let (dir, r, w) = setup().await;
        assert!(
            r.run_job(w, vec!["/missing-job-executable".into()], || Ok(OWNER))
                .await
                .is_err()
        );
        assert!(r.jobs.entries.lock().unwrap().is_empty());
        let key = start(&r, w, "exec sleep 30").await;
        let mut reserved = Vec::new();
        for _ in 1..CAPACITY {
            reserved.push(
                r.jobs
                    .reserve(
                        JobKey {
                            job: Uuid::new_v4(),
                            ..key
                        },
                        w,
                        OWNER,
                        JobOutput::default(),
                    )
                    .unwrap(),
            );
        }
        let argv = vec!["/bin/sh".into(), "-c".into(), "touch unexpected".into()];
        assert!(r.run_job(w, argv, || Ok(OWNER)).await.is_err());
        drop(reserved);
        r.stop_workspace(w).await.unwrap();
        assert_eq!(completed(&r, key).await.exit, Some(None));
        assert!(!dir.path().join("unexpected").exists());
        r.jobs.entries.lock().unwrap()[&key]
            .output
            .lock()
            .unwrap()
            .exit = Some((Instant::now() - RETENTION, None));
        assert!(r.jobs.read(key, OWNER, 0).is_err());
    }
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn job_windows_exit_259_is_not_still_active() {
    use crate::{shell_integration::ShellIntegration, supervisor::Supervisor};
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::new(
        Supervisor::detect(),
        ShellIntegration::prepare(dir.path()).unwrap(),
        tokio::sync::broadcast::channel(16).0,
    );
    let ws = registry
        .create_workspace("alpha".into(), dir.path().to_owned(), Default::default())
        .await
        .unwrap();
    let key = registry
        .run_job(
            ws.id,
            vec![
                std::env::var("ComSpec").unwrap(),
                "/d".into(),
                "/c".into(),
                "exit 259".into(),
            ],
            || Ok(JobOwner::Local),
        )
        .await
        .unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some(code) = registry.jobs.read(key, JobOwner::Local, 0).unwrap().exit {
                break code;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(exit, Some(259));
}
