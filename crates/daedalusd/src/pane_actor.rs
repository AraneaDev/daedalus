use crate::event_broadcast::EventPublisher;
use crate::process::monitor_root::MonitorRoot;
use crate::supervisor::SpawnedPty;
use daedalus_proto::actions_v2::{TerminalUpdate, terminal_grid_dimensions};
use daedalus_proto::{
    AgentState, Assignment, FailureTrace, GridRow, GridSnapshot, HistoryPageBounds, PaneId,
    PaneRole, PaneStatus, PaneSummary, ProtoError, SearchMatch, ServerEvent, WorkspaceId,
};
use portable_pty::PtySize;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use uuid::Uuid;

#[cfg(any(windows, test))]
mod codex_link;
mod commands;
mod dispatch;
use daedalus_proto::ObservedTurn;
use dispatch::Dispatch;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod live;
mod output;

use commands::PaneCommands;
use output::{DirectRunner, PaneOutput};

const MAX_SCROLLBACK_ROWS: usize = 256;

/// Coalesces runner completion signals until the widget scheduler receives them.
#[derive(Default)]
pub(crate) struct RunnerCompletions {
    pending: Mutex<HashSet<WorkspaceId>>,
    ready: Notify,
}

impl RunnerCompletions {
    fn record(&self, workspace: WorkspaceId) {
        if self
            .pending
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(workspace)
        {
            self.ready.notify_one();
        }
    }

    pub(crate) async fn next(&self) -> HashSet<WorkspaceId> {
        loop {
            let pending =
                std::mem::take(&mut *self.pending.lock().unwrap_or_else(|err| err.into_inner()));
            if !pending.is_empty() {
                return pending;
            }
            self.ready.notified().await;
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    any(target_os = "linux", target_os = "macos", windows),
    derive(serde::Serialize, serde::Deserialize)
)]
pub(crate) struct ScrollbackPage {
    pub total_scrollback: usize,
    pub rows: Vec<GridRow>,
    pub page: Option<HistoryPageBounds>,
}

#[derive(Debug)]
#[cfg_attr(
    any(target_os = "linux", target_os = "macos", windows),
    derive(serde::Serialize, serde::Deserialize)
)]
pub(crate) struct ScrollbackAt {
    pub history_generation: u64,
    pub total_scrollback: usize,
    pub offset_from_bottom: Option<usize>,
    pub rows: Vec<GridRow>,
    pub page: Option<HistoryPageBounds>,
}

pub(crate) fn native_terminal_grid_dimensions(
    cols: u16,
    rows: u16,
) -> Result<(u16, u16), ProtoError> {
    let (cols, rows) = terminal_grid_dimensions(cols, rows)?;
    if cfg!(windows) {
        validate_conpty_dimensions(cols, rows)?;
    }
    Ok((cols, rows))
}

fn validate_conpty_dimensions(cols: u16, rows: u16) -> Result<(), ProtoError> {
    // ConPTY stores each axis as a signed 16-bit coordinate.
    let max_axis = i16::MAX as u16;
    if cols > max_axis || rows > max_axis {
        return Err(ProtoError::InvalidRequest(format!(
            "Windows terminal dimensions are limited to {max_axis} columns and {max_axis} rows."
        )));
    }
    Ok(())
}

fn pane_is_live(status: PaneStatus, observed_exit: bool) -> bool {
    !observed_exit && !matches!(status, PaneStatus::Exited { .. })
}

/// Both views come from one actor turn so a transition cannot mix revisions.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct PaneCompletions {
    pub pane_id: PaneId,
    pub visible: Option<u64>,
    pub retained: Vec<u64>,
}

#[derive(Debug)]
enum PaneCmd {
    Dispatch {
        generation: Option<Uuid>,
        request: Dispatch,
        reply: oneshot::Sender<Result<(), ProtoError>>,
    },
    Generation {
        reply: oneshot::Sender<Result<Uuid, ProtoError>>,
    },
    WaitingForPasteEcho {
        reply: oneshot::Sender<Result<bool, ProtoError>>,
    },
    ShellGeneration {
        generation: Uuid,
        reply: oneshot::Sender<Result<bool, ProtoError>>,
    },
    ObservedTurn {
        turn: Uuid,
        reply: oneshot::Sender<Result<ObservedTurn, ProtoError>>,
    },
    GuardedInput {
        require_observed: bool,
        turn: Uuid,
        expected: AgentState,
        text: String,
        keys: Vec<String>,
        reply: oneshot::Sender<Result<(), ProtoError>>,
    },
    AgentTurn {
        turn: Uuid,
        acknowledge: bool,
        reply: oneshot::Sender<Result<bool, ProtoError>>,
    },
    SendInput {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), ProtoError>>,
    },
    Paste {
        data: Vec<u8>,
        submit: bool,
        /// False for daemon-originated pastes, which must not count as someone typing.
        attended: bool,
        reply: oneshot::Sender<Result<(), ProtoError>>,
    },
    Resize {
        session: Option<Uuid>,
        cols: u16,
        rows: u16,
        reply: oneshot::Sender<Result<bool, ProtoError>>,
    },
    TakeResizeOwnership {
        session: Uuid,
        reply: oneshot::Sender<bool>,
    },
    Recovery {
        record: bool,
        captured: Option<Instant>,
        reply: oneshot::Sender<RecoveryUpdate>,
    },
    ExplainDetection {
        reply: oneshot::Sender<Option<String>>,
    },
    GetDetectionWindow {
        reply: oneshot::Sender<Option<String>>,
    },
    GetSnapshot {
        reply: oneshot::Sender<GridSnapshot>,
    },
    GetUpdates {
        after: Option<u64>,
        reply: oneshot::Sender<TerminalUpdate>,
    },
    GetScrollback {
        offset_from_bottom: usize,
        count: usize,
        reply: oneshot::Sender<ScrollbackPage>,
    },
    GetScrollbackAt {
        abs_row: u64,
        history_generation: u64,
        count: usize,
        reply: oneshot::Sender<ScrollbackAt>,
    },
    Search {
        query: String,
        case_sensitive: bool,
        reply: oneshot::Sender<(usize, Vec<SearchMatch>)>,
    },
    GetFailureTrace {
        reply: oneshot::Sender<Option<FailureTrace>>,
    },
    SetPinned {
        pinned: bool,
        reply: oneshot::Sender<Result<bool, ProtoError>>,
    },
    GetCompletions {
        reply: oneshot::Sender<PaneCompletions>,
    },
    GetSummary {
        reply: oneshot::Sender<(PaneSummary, bool)>,
    },
    GetActivity {
        reply: oneshot::Sender<PaneActivity>,
    },
    SetAgentState {
        state: AgentState,
        require_live: bool,
        reply: oneshot::Sender<Result<Option<bool>, ProtoError>>,
    },
    VerifyStopped {
        reply: oneshot::Sender<bool>,
    },
    Close {
        reply: oneshot::Sender<bool>,
    },
}

enum PtyOutput {
    Bytes(Vec<u8>),
    Closed,
}

// A process outside the job can hold the PTY slave open after teardown.
// End the drain on idle or after a second of continued writes. Only gate
// descriptor reads, so a pending channel send is always delivered.
#[cfg(unix)]
struct JobReader {
    file: std::fs::File,
    job: std::sync::Weak<Mutex<crate::registry::jobs::Log>>,
    drain_deadline: Option<Instant>,
}

#[cfg(unix)]
impl Read for JobReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use nix::libc;
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let Some(job) = self.job.upgrade() else {
                return Ok(0);
            };
            let draining = job.lock().unwrap().draining;
            let timeout = if draining {
                // Start on the first read after teardown. If the reader was
                // blocked sending to the actor, still admit the buffered tail.
                let deadline = self
                    .drain_deadline
                    .get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(0);
                }
                remaining.as_millis().min(250) as i32
            } else {
                250
            };
            // SAFETY: fd holds one writable pollfd and self owns its file for this call.
            match unsafe { libc::poll(&mut fd, 1, timeout) } {
                -1 => return Err(std::io::Error::last_os_error()),
                0 if draining => return Ok(0),
                0 => continue,
                _ => return self.file.read(buf),
            }
        }
    }
}

#[cfg(unix)]
pub(crate) fn prepare_job_reader(
    pty: &mut SpawnedPty,
    job: &crate::registry::jobs::JobOutput,
) -> std::io::Result<()> {
    pty.reader = Box::new(JobReader {
        file: crate::supervisor::clone_master(pty.master.as_ref())?,
        job: Arc::downgrade(job),
        drain_deadline: None,
    });
    Ok(())
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn job_reader_drains_pending_send_then_retires_with_open_peer() {
    use std::os::fd::OwnedFd;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (input, mut peer) = std::io::pipe().unwrap();
    let job = crate::registry::jobs::JobOutput::default();
    let mut reader = JobReader {
        file: OwnedFd::from(input).into(),
        job: Arc::downgrade(&job),
        drain_deadline: None,
    };
    let (tx, mut rx) = mpsc::channel(1);
    let unread = Arc::new(AtomicUsize::new(0));
    let queued = unread.clone();
    let worker = std::thread::spawn(move || read_pty_output(&mut reader, tx, queued));
    for count in 1..=2 {
        peer.write_all(b"chunk").unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while unread.load(Ordering::Acquire) < count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    job.lock().unwrap().draining = true;
    // Keep a send blocked longer than the old receiver deadline.
    tokio::time::sleep(Duration::from_millis(350)).await;
    peer.write_all(b"tail").unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(PtyOutput::Bytes(chunk)) = rx.recv().await {
            bytes.extend(chunk);
        }
    })
    .await
    .unwrap();
    worker.join().unwrap();
    assert_eq!(bytes, b"chunkchunktail");
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn job_reader_retires_even_when_peer_keeps_writing() {
    use std::os::fd::OwnedFd;
    let (input, mut peer) = std::io::pipe().unwrap();
    let job = crate::registry::jobs::JobOutput::default();
    let mut reader = JobReader {
        file: OwnedFd::from(input).into(),
        job: Arc::downgrade(&job),
        drain_deadline: None,
    };
    let (tx, mut rx) = mpsc::channel(1);
    let worker = std::thread::spawn(move || read_pty_output(&mut reader, tx, Default::default()));
    peer.write_all(b"tail").unwrap();
    job.lock().unwrap().draining = true;
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        loop {
            tokio::select! {
                _ = tick.tick() => { let _ = peer.write_all(b"x"); }
                message = rx.recv() => match message {
                    Some(PtyOutput::Bytes(chunk)) => bytes.extend(chunk),
                    _ => break,
                }
            }
        }
    })
    .await
    .expect("an unrelated peer must not hold the job open");
    worker.join().unwrap();
    assert!(bytes.starts_with(b"tail"));
}

fn read_pty_output(
    reader: &mut impl Read,
    tx: mpsc::Sender<PtyOutput>,
    unread: Arc<std::sync::atomic::AtomicUsize>,
) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => {
                unread.fetch_add(1, std::sync::atomic::Ordering::Release);
                let _ = tx.blocking_send(PtyOutput::Closed);
                return;
            }
            Ok(n) if !tx.is_closed() => {
                unread.fetch_add(1, std::sync::atomic::Ordering::Release);
                let _ = tx.blocking_send(PtyOutput::Bytes(buf[..n].to_vec()));
            }
            // ClosePseudoConsole can wait for pending output to be read. Keep
            // draining the pipe even after the actor has stopped accepting bytes.
            Ok(_) => {}
        }
    }
}

// portable-pty asks ConPTY to inherit the cursor. An immediate close can
// discard its first query before the actor replies, blocking ClosePseudoConsole.
// Let the reader answer that query even if the actor has already stopped.
#[cfg(any(windows, test))]
fn conpty_reader(mut reader: impl Read, writer: mpsc::OwnedPermit<WriteRequest>) -> impl Read {
    const QUERY: &[u8] = b"\x1b[6n";
    let mut prefix = Vec::with_capacity(QUERY.len());
    for expected in QUERY {
        let mut byte = [0];
        if reader.read_exact(&mut byte).is_err() {
            break;
        }
        prefix.push(byte[0]);
        if byte[0] != *expected {
            break;
        }
    }
    if prefix == QUERY {
        // A newly allocated pane starts at row 1, column 1. Consume only
        // this request, leaving all subsequent replies to the VT engine.
        let (reply, _) = oneshot::channel();
        writer.send(WriteRequest {
            proof: None,
            written: None,
            data: b"\x1b[1;1R".to_vec(),
            reply,
        });
        prefix.clear();
    }
    std::io::Cursor::new(prefix).chain(reader)
}

struct WriteRequest {
    proof: Option<(dispatch::Proof, oneshot::Sender<()>)>,
    written: Option<Arc<std::sync::atomic::AtomicBool>>,
    data: Vec<u8>,
    reply: oneshot::Sender<Result<(), ProtoError>>,
}

impl WriteRequest {
    fn write_to(self, writer: &mut impl Write) {
        let Self {
            proof,
            data,
            reply,
            written,
        } = self;
        if let Some((proof, accepted)) = proof
            && (reply.is_closed() || proof.verify().is_err() || accepted.send(()).is_err())
        {
            // No byte was written. Preserve the prior guard and launch.
            if let Some(written) = written {
                written.store(true, std::sync::atomic::Ordering::Release);
            }
            let _ = reply.send(Err(dispatch::rejected()));
            return;
        }
        let res = writer
            .write_all(&data)
            .and_then(|_| writer.flush())
            .map_err(|e| ProtoError::IoError(e.to_string()));
        if let Some(written) = written {
            written.store(res.is_ok(), std::sync::atomic::Ordering::Release);
        }
        let _ = reply.send(res);
    }
}

/// When a pane last took input from a client and last produced output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneActivity {
    /// Last input from a person or client. Daemon pastes do not count.
    pub last_input: Option<Instant>,
    pub last_output: Option<Instant>,
    /// Unix milliseconds of the last output, refreshed at most every `OUTPUT_WALL_THROTTLE_MS`.
    pub last_output_wall_ms: Option<u64>,
    pub agent_state: Option<AgentState>,
    /// The last non-blank row of the visible screen, trimmed and cut to 160 characters,
    /// refreshed on the same throttle as `last_output_wall_ms`.
    pub last_line: Option<String>,
}

#[derive(Debug)]
pub(crate) struct RecoveryUpdate {
    pub status: Option<daedalus_proto::PaneStatus>,
    pub failed: bool,
    pub cwd: Option<PathBuf>,
    pub history: Option<(Instant, String)>,
}

/// Shared by the actor and every handle, including subscriptions held across a move.
#[derive(Clone)]
struct PaneOwner(std::sync::Arc<std::sync::Mutex<(WorkspaceId, crate::journal::Journal)>>);

impl std::fmt::Debug for PaneOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().0.fmt(f)
    }
}
impl PaneOwner {
    fn new(id: WorkspaceId, journal: crate::journal::Journal) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new((id, journal))))
    }
    fn get(&self) -> std::sync::MutexGuard<'_, (WorkspaceId, crate::journal::Journal)> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[derive(Debug, Clone)]
pub struct PaneHandle {
    #[cfg(windows)]
    codex_link: Option<codex_link::Link>,
    exit: Arc<std::sync::OnceLock<Option<i32>>>,
    id: PaneId,
    owner: PaneOwner,
    pub(crate) movable_shell: bool,
    /// Kept separate from recovery's mutable current directory for checkout protection.
    pub(crate) agent_launch_dir: Option<Arc<std::path::Path>>,
    role: PaneRole,
    monitor_root: Option<MonitorRoot>,
    assignment: Option<std::sync::Arc<Assignment>>,
    // Panel placement only. Recovery must never make an old assignment executable.
    recovered: Option<(Option<String>, String)>,
    cmd_tx: mpsc::Sender<PaneCmd>,
}

impl PaneHandle {
    #[cfg(test)]
    pub(crate) fn availability_fixture(
        mut summary: PaneSummary,
        status: impl Fn() -> daedalus_proto::PaneStatus + Send + 'static,
        verify_stopped: impl Fn() -> bool + Send + 'static,
        activity: impl Fn() -> PaneActivity + Send + 'static,
    ) -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::channel(4);
        let handle = Self {
            #[cfg(windows)]
            codex_link: Default::default(),
            exit: Default::default(),
            id: summary.id,
            owner: PaneOwner::new(summary.workspace_id, Default::default()),
            movable_shell: false,
            agent_launch_dir: None,
            role: summary.role,
            monitor_root: None,
            assignment: None,
            recovered: None,
            cmd_tx,
        };
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    PaneCmd::Generation { reply } => {
                        let _ = reply.send(Ok(summary.id.0));
                    }
                    PaneCmd::GetSummary { reply } => {
                        summary.status = status();
                        let _ = reply.send((summary.clone(), true));
                    }
                    PaneCmd::VerifyStopped { reply } | PaneCmd::Close { reply } => {
                        let _ = reply.send(verify_stopped());
                    }
                    PaneCmd::GetActivity { reply } => {
                        let _ = reply.send(activity());
                    }
                    _ => panic!("Unexpected command sent to availability fixture: {cmd:?}"),
                }
            }
        });
        handle
    }

    pub fn spawn(
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cols: u16,
        rows: u16,
        spawned: SpawnedPty,
        event_tx: broadcast::Sender<ServerEvent>,
    ) -> Self {
        Self::spawn_journaled(
            workspace_id,
            pane_id,
            role,
            cols,
            rows,
            spawned,
            EventPublisher::new(event_tx),
            Default::default(),
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_journaled(
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cols: u16,
        rows: u16,
        spawned: SpawnedPty,
        event_tx: EventPublisher,
        journal: crate::journal::Journal,
        command_launch: Option<(Vec<String>, PathBuf)>,
        runner_completions: Option<Arc<RunnerCompletions>>,
        job: Option<crate::registry::jobs::JobOutput>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(128);
        let (pty_tx, pty_rx) = mpsc::channel(256);
        let (write_tx, mut write_rx) = mpsc::channel::<WriteRequest>(128);

        let SpawnedPty {
            #[cfg(windows)]
            integrated_pwsh,
            direct,
            launch_preset,
            master,
            reader,
            mut writer,
            handle: proc_handle,
        } = spawned;
        let monitor_root = proc_handle.root_pid().map(MonitorRoot::new);

        let unread = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let queued = unread.clone();
        #[cfg(windows)]
        let startup_writer = write_tx
            .clone()
            .try_reserve_owned()
            .expect("new writer queue has a free slot");
        std::thread::Builder::new()
            .name(format!("pty-reader-{}", pane_id.short()))
            .spawn(move || {
                #[cfg(windows)]
                let reader = conpty_reader(reader, startup_writer);
                let mut reader = reader;
                read_pty_output(&mut reader, pty_tx, queued);
            })
            .expect("failed to spawn PTY reader thread");

        let writer_handle = std::thread::Builder::new()
            .name(format!("pty-writer-{}", pane_id.short()))
            .spawn(move || {
                while let Some(request) = write_rx.blocking_recv() {
                    request.write_to(&mut writer);
                }
                drop(writer);
            })
            .expect("failed to spawn PTY writer thread");

        let size = PtySize {
            cols: cols.max(1),
            rows: rows.max(1),
            pixel_width: 0,
            pixel_height: 0,
        };
        let mut output = PaneOutput::with_job(
            workspace_id,
            pane_id,
            role,
            size.cols,
            size.rows,
            event_tx,
            journal,
            job,
        );
        output.observations.unread = unread;
        let exit = output.exit.clone();
        output.runner_completions = runner_completions;
        if let (Some(detector), Some((argv, _))) = (&mut output.detector, &command_launch) {
            detector.configure(argv);
        }
        let agent_launch_dir = if role == PaneRole::Agent {
            command_launch
                .as_ref()
                .map(|(_, cwd)| Arc::from(cwd.as_path()))
        } else {
            None
        };
        if direct && role == PaneRole::Runner {
            let (command, cwd) = command_launch
                .map(|(argv, cwd)| (Some(argv.join(" ")), Some(cwd)))
                .unwrap_or_default();
            output.direct_runner = Some(DirectRunner { command, cwd });
        }
        let owner = output.owner.clone();
        tokio::spawn(run_pane_actor(
            direct,
            output,
            PaneCommands::new(
                master,
                write_tx,
                launch_preset,
                size,
                monitor_root.clone(),
                direct,
            ),
            writer_handle,
            proc_handle,
            pty_rx,
            cmd_rx,
        ));

        Self {
            #[cfg(windows)]
            codex_link: integrated_pwsh.then(codex_link::Link::default),
            exit,
            id: pane_id,
            owner,
            movable_shell: false,
            agent_launch_dir,
            role,
            monitor_root,
            assignment: None,
            recovered: None,
            cmd_tx,
        }
    }

    pub(crate) fn exit_status(&self) -> Option<PaneStatus> {
        self.exit.get().map(|&code| PaneStatus::Exited { code })
    }

    pub fn id(&self) -> PaneId {
        self.id
    }

    pub fn workspace_id(&self) -> WorkspaceId {
        self.owner.get().0
    }

    pub(crate) fn transfer(&self, id: WorkspaceId, journal: crate::journal::Journal) {
        *self.owner.get() = (id, journal);
    }

    pub fn role(&self) -> PaneRole {
        self.role
    }

    pub(crate) fn with_assignment(mut self, assignment: Option<Assignment>) -> Self {
        self.assignment = assignment.map(Into::into);
        self
    }

    pub(crate) fn recovered(mut self, id: Option<String>, name: String) -> Self {
        self.recovered = Some((id, name));
        self
    }

    pub(crate) fn assignment_id(&self) -> Option<&str> {
        self.assignment().map(|assignment| assignment.id.as_str())
    }

    pub(crate) fn assignment(&self) -> Option<&Assignment> {
        self.assignment.as_deref()
    }

    #[cfg(test)]
    pub fn root_pid(&self) -> Option<u32> {
        self.monitor_root.as_ref()?.live_pid()
    }

    pub(crate) fn monitor_root(&self) -> Option<MonitorRoot> {
        self.monitor_root
            .as_ref()
            .filter(|root| root.live_pid().is_some())
            .cloned()
    }

    pub(crate) async fn set_pinned(&self, pinned: bool) -> Result<bool, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::SetPinned { pinned, reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub(crate) async fn recovery(
        &self,
        record: bool,
        captured: Option<Instant>,
    ) -> Option<RecoveryUpdate> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Recovery {
                record,
                captured,
                reply,
            })
            .await
            .ok()?;
        rx.await.ok()
    }

    pub(crate) async fn completions(&self) -> Result<PaneCompletions, ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetCompletions { reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub async fn summary(&self) -> Result<PaneSummary, ProtoError> {
        Ok(self.summary_with_cwd_origin().await?.0)
    }

    /// The local-origin bit must be sampled with the same path we checked.
    pub(crate) async fn summary_with_cwd_origin(&self) -> Result<(PaneSummary, bool), ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetSummary { reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        let (mut summary, local) = rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?;
        summary.assignment_id = self.assignment_id().map(str::to_owned);
        summary.session_name = self.assignment().map(|assignment| assignment.name.clone());
        if let Some((id, name)) = &self.recovered {
            summary.assignment_id.clone_from(id);
            summary.session_name = Some(name.clone());
        }
        Ok((summary, local))
    }

    pub async fn activity(&self) -> Result<PaneActivity, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetActivity { reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub async fn send_input(&self, data: Vec<u8>) -> Result<(), ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::SendInput { data, reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub async fn paste(&self, data: Vec<u8>) -> Result<(), ProtoError> {
        self.paste_input(data, false, true).await
    }

    pub(crate) async fn paste_and_submit(&self, data: Vec<u8>) -> Result<(), ProtoError> {
        self.paste_input(data, true, true).await
    }

    pub(crate) async fn guarded_prompt(&self, text: String) -> Result<Uuid, ProtoError> {
        self.guarded_input(AgentState::Idle, text, vec![], false)
            .await
    }

    pub(crate) async fn guarded_input(
        &self,
        expected: AgentState,
        text: String,
        keys: Vec<String>,
        expand_turn: bool,
    ) -> Result<Uuid, ProtoError> {
        let turn = Uuid::new_v4();
        let text = if expand_turn && text.len() <= 65536 {
            text.replace("{{turn_id}}", &turn.to_string())
        } else {
            text
        };
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GuardedInput {
                require_observed: expand_turn,
                turn,
                expected,
                text,
                keys,
                reply,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))??;
        Ok(turn)
    }

    pub(crate) async fn agent_turn(
        &self,
        turn: Uuid,
        acknowledge: bool,
    ) -> Result<bool, ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::AgentTurn {
                turn,
                acknowledge,
                reply,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    async fn paste_input(
        &self,
        data: Vec<u8>,
        submit: bool,
        attended: bool,
    ) -> Result<(), ProtoError> {
        let rx = self.queue_paste(data, submit, attended).await?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    /// Keep target validation and dispatch together without holding a lifecycle
    /// lock while a full PTY blocks the writer.
    pub(crate) async fn queue_paste(
        &self,
        data: Vec<u8>,
        submit: bool,
        attended: bool,
    ) -> Result<oneshot::Receiver<Result<(), ProtoError>>, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Paste {
                data,
                submit,
                attended,
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        Ok(rx)
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<(), ProtoError> {
        self.resize_for(None, cols, rows).await.map(|_| ())
    }

    pub(crate) async fn resize_for(
        &self,
        session: Option<Uuid>,
        cols: u16,
        rows: u16,
    ) -> Result<bool, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Resize {
                session,
                cols,
                rows,
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub(crate) async fn take_resize_ownership(&self, session: Uuid) -> Result<bool, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::TakeResizeOwnership { session, reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub(crate) async fn explain_detection(&self) -> Result<String, ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::ExplainDetection { reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?
            .ok_or_else(|| ProtoError::InvalidRequest("Detection requires an agent pane.".into()))
    }

    pub(crate) async fn detection_window(&self) -> Result<String, ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetDetectionWindow { reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?
            .ok_or_else(|| ProtoError::InvalidRequest("Detection requires an agent pane.".into()))
    }

    pub async fn snapshot(&self) -> Result<GridSnapshot, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetSnapshot { reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub(crate) async fn updates(&self, after: Option<u64>) -> Result<TerminalUpdate, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetUpdates { after, reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub(crate) async fn scrollback_page(
        &self,
        offset_from_bottom: usize,
        count: usize,
    ) -> Result<ScrollbackPage, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetScrollback {
                offset_from_bottom,
                count: count.min(MAX_SCROLLBACK_ROWS),
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub(crate) async fn scrollback_at(
        &self,
        abs_row: u64,
        history_generation: u64,
        count: usize,
    ) -> Result<ScrollbackAt, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetScrollbackAt {
                abs_row,
                history_generation,
                count: count.min(MAX_SCROLLBACK_ROWS),
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub async fn search(
        &self,
        query: String,
        case_sensitive: bool,
    ) -> Result<(usize, Vec<SearchMatch>), ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Search {
                query,
                case_sensitive,
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub async fn failure_trace(&self) -> Result<Option<FailureTrace>, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetFailureTrace { reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))
    }

    pub(crate) async fn set_agent_state_tracked(
        &self,
        state: AgentState,
    ) -> Result<bool, ProtoError> {
        self.send_agent_state(state, false)
            .await
            .map(|changed| changed.unwrap_or(false))
    }

    pub(crate) async fn set_live_agent_state(
        &self,
        state: AgentState,
    ) -> Result<Option<bool>, ProtoError> {
        self.send_agent_state(state, true).await
    }

    async fn send_agent_state(
        &self,
        state: AgentState,
        require_live: bool,
    ) -> Result<Option<bool>, ProtoError> {
        if self.role != PaneRole::Agent {
            return Err(ProtoError::InvalidRequest(format!(
                "pane {} is not an agent pane",
                self.id
            )));
        }
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::SetAgentState {
                state,
                require_live,
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub async fn close(&self) {
        self.close_confirmed().await;
    }

    pub(crate) async fn verify_stopped(&self) -> bool {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::VerifyStopped { reply: tx })
            .await
            .is_ok()
            && rx.await.unwrap_or(false)
    }

    pub(crate) async fn close_confirmed(&self) -> bool {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx.send(PaneCmd::Close { reply: tx }).await.is_ok() && rx.await.unwrap_or(false)
    }
}

// ConPTY does not guarantee EOF on child exit. Allow the reader to deliver trailing
// output, then stop admitting bytes and process everything already in its queue.
const CONPTY_EXIT_DRAIN: Duration = Duration::from_millis(250);

async fn next_pty_output(
    receiver: &mut mpsc::Receiver<PtyOutput>,
    deadline: Option<tokio::time::Instant>,
) -> Option<PtyOutput> {
    if let Some(deadline) = deadline {
        if tokio::time::Instant::now() < deadline
            && let Ok(output) = tokio::time::timeout_at(deadline, receiver.recv()).await
        {
            return output;
        }
        receiver.close();
    }
    receiver.recv().await
}

async fn finish_pty_output(
    output: &mut PaneOutput,
    process: &mut crate::supervisor::ProcessHandle,
    observed_exit: Option<i32>,
) {
    let mut exit_code = observed_exit.or_else(|| process.try_wait_exit());
    for _ in 0..20 {
        if exit_code.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        exit_code = process.try_wait_exit();
    }
    output.finish(exit_code);
}

async fn run_pane_actor(
    direct: bool,
    mut output: PaneOutput,
    mut commands: PaneCommands,
    writer_handle: std::thread::JoinHandle<()>,
    mut proc_handle: crate::supervisor::ProcessHandle,
    mut pty_rx: mpsc::Receiver<PtyOutput>,
    mut cmd_rx: mpsc::Receiver<PaneCmd>,
) {
    let mut child_exit: Option<(i32, tokio::time::Instant)> = None;
    let role = output.role;
    if direct && role != PaneRole::Agent {
        output.tracker.start_direct_command();
    }
    if output.job.is_some() {
        return run_job_actor(output, commands, writer_handle, proc_handle, pty_rx, cmd_rx).await;
    }
    let mut pty_open = true;
    let mut delta_tick = tokio::time::interval(Duration::from_millis(16));
    delta_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut agent_tick = tokio::time::interval(Duration::from_millis(250));
    agent_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    #[cfg(windows)]
    let mut exit_tick = {
        let mut t = tokio::time::interval(Duration::from_millis(50));
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        t
    };

    let close_reply = loop {
        tokio::select! {
            maybe_out = next_pty_output(&mut pty_rx, child_exit.map(|(_, deadline)| deadline)), if pty_open => {
                match maybe_out {
                    Some(PtyOutput::Bytes(bytes)) => {
                        let prompt = output.tracker.prompt_revision();
                        output.feed(&bytes, &commands.write_tx);
                        if !direct && output.tracker.prompt_revision() != prompt {
                            commands.prompt_started(&mut output);
                        } else if !direct {
                            commands.bind_ready_alias(&output);
                        }
                        output.observations.unread.fetch_sub(1, std::sync::atomic::Ordering::Release);
                    },
                    Some(PtyOutput::Closed) | None => {
                        pty_open = false;
                        commands.retire_monitor_root();
                        finish_pty_output(&mut output, &mut proc_handle, child_exit.map(|(code, _)| code)).await;
                    }
                }
            }
            _ = delta_tick.tick(), if output.dirty || output.runner_metadata_dirty => {
                output.flush_delta();
            }
            _ = agent_tick.tick(), if output.detector.is_some() || (role==PaneRole::Runner && pty_open) => {
                if role==PaneRole::Runner && pty_open {
                    output.tick_runner_metadata();
                }
                output.tick_agent(Instant::now());
            }
            _ = async {
                #[cfg(windows)]
                {
                    exit_tick.tick().await;
                }
                #[cfg(not(windows))]
                {
                    std::future::pending::<()>().await;
                }
            }, if pty_open && child_exit.is_none() => {
                if let Some(code) = proc_handle.try_wait_exit() {
                    commands.retire_monitor_root();
                    child_exit = Some((code, tokio::time::Instant::now() + CONPTY_EXIT_DRAIN));
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                let Some(command) = maybe_cmd else {
                    break None;
                };
                if let Some(reply) = commands
                    .handle(&mut output, command, &mut proc_handle, child_exit.is_some())
                    .await
                {
                    break Some(reply);
                }
            }
        }
    };

    commands.retire_monitor_root();
    pty_rx.close();
    let (stopped, _) = teardown_pane(
        commands.write_tx,
        commands.master,
        writer_handle,
        proc_handle,
    )
    .await;
    if let Some(reply) = close_reply {
        let _ = reply.send(stopped);
    }
}

// A job has no interactive viewers. Drain its PTY concurrently with process
// teardown so a signal handler can write its last bytes even on a full pipe.
async fn run_job_actor(
    mut output: PaneOutput,
    commands: PaneCommands,
    writer_handle: std::thread::JoinHandle<()>,
    mut process: crate::supervisor::ProcessHandle,
    mut reader: mpsc::Receiver<PtyOutput>,
    mut control: mpsc::Receiver<PaneCmd>,
) {
    let mut open = true;
    let mut poll = tokio::time::interval(Duration::from_millis(50));
    let (observed, reply) = loop {
        tokio::select! {
            message = reader.recv(), if open => match message {
                Some(PtyOutput::Bytes(bytes)) => output.feed(&bytes, &commands.write_tx),
                // Closing stdio alone says nothing about the child exit status.
                _ => open = false,
            },
            _ = poll.tick() => if let Some(code) = process.job_exit() {
                break (Some(code), None);
            },
            command = control.recv() => match command {
                Some(PaneCmd::Close { reply }) => break (None, Some(reply)),
                None => break (None, None),
                _ => continue,
            }
        }
    };
    commands.retire_monitor_root();
    #[cfg(unix)]
    let job = output.job.clone().expect("private job actor");
    let teardown = async {
        let status =
            teardown_pane(commands.write_tx, commands.master, writer_handle, process).await;
        #[cfg(unix)]
        {
            job.lock().unwrap().draining = true;
        }
        status
    };
    // Closing ConPTY closes its output pipe. Unix bounds the descriptor
    // drain. Both deliver already-read bytes while teardown runs.
    let drain = async {
        let (closed_tx, _) = mpsc::channel(1);
        if open {
            while let Some(PtyOutput::Bytes(bytes)) = reader.recv().await {
                output.feed(&bytes, &closed_tx);
            }
        }
    };
    let ((stopped, exit), ()) = tokio::join!(teardown, drain);
    output.finish(observed.or(exit).flatten());
    if let Some(reply) = reply {
        let _ = reply.send(stopped);
    }
}

async fn teardown_pane(
    write_tx: mpsc::Sender<WriteRequest>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer_handle: std::thread::JoinHandle<()>,
    mut proc_handle: crate::supervisor::ProcessHandle,
) -> (bool, Option<Option<i32>>) {
    drop(write_tx);
    tokio::task::spawn_blocking(move || {
        // Give the writer thread a brief window to observe channel closure and drop the writer fd
        // before process teardown; if it is blocked on a full PTY, teardown kills the child to unblock it.
        let deadline = Instant::now() + Duration::from_millis(50);
        while !writer_handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        proc_handle.teardown();
        drop(master);
        let writer_stopped = writer_handle.join().is_ok();
        (
            writer_stopped && proc_handle.is_stopped(),
            proc_handle.job_exit(),
        )
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
#[path = "pane_actor/output_tests.rs"]
mod output_tests;

#[cfg(test)]
#[path = "pane_actor/activity_tests.rs"]
mod activity_tests;
