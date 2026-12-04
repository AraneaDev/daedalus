use crate::agent_detector::AgentStateDetector;
use crate::event_broadcast::EventPublisher;
use crate::process::monitor_root::MonitorRoot;
use crate::supervisor::SpawnedPty;
use crate::terminal_wire::{MAX_GRID_ROW_BYTES, bound_history, bound_viewport};
use daedalus_proto::actions_v2::{TerminalUpdate, terminal_grid_dimensions};
use daedalus_proto::types::PaneTabActivity;
use daedalus_proto::{
    AgentState, Assignment, FailureTrace, GridDelta, GridRow, GridSnapshot, HistoryPageBounds,
    PaneId, PaneRole, PaneStatus, PaneSummary, ProtoError, SearchMatch, ServerEvent, WorkspaceId,
    single_line_paste, wrap_bracketed_paste,
};
use daedalus_vt::{CommandTracker, VtConfig, create_vt_engine};
use portable_pty::PtySize;
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use uuid::Uuid;

const MAX_UPDATE_FRAMES: usize = 32;
const MAX_UPDATE_CELLS: usize = 64 * 1024;
const MAX_SCROLLBACK_ROWS: usize = 256;
const MAX_DIRECT_TRACE_ROWS: u64 = 200;
const RUNNER_EXIT_DEDUP: Duration = Duration::from_millis(250);

/// Coalesces runner completion signals until the widget scheduler receives them.
#[derive(Default)]
pub(crate) struct RunnerCompletions {
    pending: Mutex<HashSet<WorkspaceId>>,
    ready: Notify,
}

impl RunnerCompletions {
    fn record(&self, workspace: WorkspaceId) {
        if self.pending.lock().unwrap().insert(workspace) {
            self.ready.notify_one();
        }
    }

    pub(crate) async fn next(&self) -> HashSet<WorkspaceId> {
        loop {
            let pending = std::mem::take(&mut *self.pending.lock().unwrap());
            if !pending.is_empty() {
                return pending;
            }
            self.ready.notified().await;
        }
    }
}

#[derive(Debug)]
pub(crate) struct ScrollbackPage {
    pub total_scrollback: usize,
    pub rows: Vec<GridRow>,
    pub page: Option<HistoryPageBounds>,
}

#[derive(Debug)]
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

fn agent_state_target_is_live(status: PaneStatus, observed_exit: bool) -> bool {
    !observed_exit && !matches!(status, PaneStatus::Exited { .. })
}

#[derive(Debug)]
enum PaneCmd {
    SendInput {
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), ProtoError>>,
    },
    Paste {
        data: Vec<u8>,
        submit: bool,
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
    GetSummary {
        reply: oneshot::Sender<PaneSummary>,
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

fn read_pty_output(reader: &mut impl Read, tx: mpsc::Sender<PtyOutput>) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => {
                let _ = tx.blocking_send(PtyOutput::Closed);
                return;
            }
            Ok(n) if !tx.is_closed() => {
                let _ = tx.blocking_send(PtyOutput::Bytes(buf[..n].to_vec()));
            }
            // ClosePseudoConsole can wait for pending output to be read. Keep
            // draining the pipe even after the actor has stopped accepting bytes.
            Ok(_) => {}
        }
    }
}

struct WriteRequest {
    data: Vec<u8>,
    reply: oneshot::Sender<Result<(), ProtoError>>,
}

#[derive(Debug, Clone)]
pub struct PaneHandle {
    id: PaneId,
    workspace_id: WorkspaceId,
    role: PaneRole,
    monitor_root: Option<MonitorRoot>,
    assignment: Option<std::sync::Arc<Assignment>>,
    cmd_tx: mpsc::Sender<PaneCmd>,
}

impl PaneHandle {
    #[cfg(test)]
    pub(crate) fn availability_fixture(
        mut summary: PaneSummary,
        status: impl Fn() -> daedalus_proto::PaneStatus + Send + 'static,
        verify_stopped: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::channel(4);
        let handle = Self {
            id: summary.id,
            workspace_id: summary.workspace_id,
            role: summary.role,
            monitor_root: None,
            assignment: None,
            cmd_tx,
        };
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    PaneCmd::GetSummary { reply } => {
                        summary.status = status();
                        let _ = reply.send(summary.clone());
                    }
                    PaneCmd::VerifyStopped { reply } => {
                        let _ = reply.send(verify_stopped());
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
        runner_launch: Option<(Vec<String>, PathBuf)>,
        runner_completions: Option<Arc<RunnerCompletions>>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(128);
        let (pty_tx, pty_rx) = mpsc::channel(256);
        let (write_tx, mut write_rx) = mpsc::channel::<WriteRequest>(128);

        let SpawnedPty {
            direct,
            launch_preset,
            master,
            mut reader,
            mut writer,
            handle: proc_handle,
        } = spawned;
        let monitor_root = proc_handle.root_pid().map(MonitorRoot::new);

        std::thread::Builder::new()
            .name(format!("pty-reader-{}", pane_id.short()))
            .spawn(move || read_pty_output(&mut reader, pty_tx))
            .expect("failed to spawn PTY reader thread");

        let writer_handle = std::thread::Builder::new()
            .name(format!("pty-writer-{}", pane_id.short()))
            .spawn(move || {
                while let Some(WriteRequest { data, reply }) = write_rx.blocking_recv() {
                    let res = writer
                        .write_all(&data)
                        .and_then(|_| writer.flush())
                        .map_err(|e| ProtoError::IoError(e.to_string()));
                    let _ = reply.send(res);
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
        let mut output = PaneOutput::new(
            workspace_id,
            pane_id,
            role,
            size.cols,
            size.rows,
            event_tx,
            journal,
        );
        output.runner_completions = runner_completions;
        if direct && role == PaneRole::Runner {
            let (command, cwd) = runner_launch
                .map(|(argv, cwd)| (Some(argv.join(" ")), Some(cwd)))
                .unwrap_or_default();
            output.direct_runner = Some(DirectRunner { command, cwd });
        }
        tokio::spawn(run_pane_actor(
            direct,
            output,
            PaneCommands {
                master,
                write_tx,
                launch_preset,
                size,
                resize_owner: None,
                monitor_root: monitor_root.clone(),
                verified_stopped: false,
            },
            writer_handle,
            proc_handle,
            pty_rx,
            cmd_rx,
        ));

        Self {
            id: pane_id,
            workspace_id,
            role,
            monitor_root,
            assignment: None,
            cmd_tx,
        }
    }

    pub fn id(&self) -> PaneId {
        self.id
    }

    pub fn workspace_id(&self) -> WorkspaceId {
        self.workspace_id
    }

    pub fn role(&self) -> PaneRole {
        self.role
    }

    pub(crate) fn with_assignment(mut self, assignment: Option<Assignment>) -> Self {
        self.assignment = assignment.map(Into::into);
        self
    }

    pub(crate) fn assignment_id(&self) -> Option<&str> {
        self.assignment().map(|assignment| assignment.id.as_str())
    }

    pub(crate) fn assignment(&self) -> Option<&Assignment> {
        self.assignment.as_deref()
    }

    pub fn root_pid(&self) -> Option<u32> {
        self.monitor_root.as_ref()?.live_pid()
    }

    pub(crate) fn monitor_root(&self) -> Option<MonitorRoot> {
        self.monitor_root
            .as_ref()
            .filter(|root| root.live_pid().is_some())
            .cloned()
    }

    pub async fn summary(&self) -> Result<PaneSummary, ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::GetSummary { reply: tx })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        let mut summary = rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?;
        summary.session_name = self.assignment().map(|assignment| assignment.name.clone());
        Ok(summary)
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
        self.paste_input(data, false).await
    }

    pub(crate) async fn paste_and_submit(&self, data: Vec<u8>) -> Result<(), ProtoError> {
        self.paste_input(data, true).await
    }

    async fn paste_input(&self, data: Vec<u8>, submit: bool) -> Result<(), ProtoError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Paste {
                data,
                submit,
                reply: tx,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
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

    pub async fn scrollback(
        &self,
        offset_from_bottom: usize,
        count: usize,
    ) -> Result<(usize, Vec<GridRow>), ProtoError> {
        let history = self.scrollback_page(offset_from_bottom, count).await?;
        Ok((history.total_scrollback, history.rows))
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

    pub async fn set_agent_state(&self, state: AgentState) -> Result<(), ProtoError> {
        self.set_agent_state_tracked(state).await.map(|_| ())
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

struct DirectRunner {
    command: Option<String>,
    cwd: Option<PathBuf>,
}

struct PaneOutput {
    last_frame: Option<GridDelta>,
    frames: VecDeque<(GridDelta, usize, usize)>,
    retained_cells: usize,
    retained_bytes: usize,
    direct_runner: Option<DirectRunner>,
    direct_failure: Option<FailureTrace>,
    received_output: bool,
    journal: crate::journal::Journal,
    role: PaneRole,
    workspace_id: WorkspaceId,
    pane_id: PaneId,
    tracker: CommandTracker,
    detector: Option<AgentStateDetector>,
    seq: u64,
    dirty: bool,
    runner_metadata_dirty: bool,
    runner_completions: Option<Arc<RunnerCompletions>>,
    last_runner_command: Option<Instant>,
    events: EventPublisher,
}

impl PaneOutput {
    fn new(
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cols: u16,
        rows: u16,
        events: EventPublisher,
        journal: crate::journal::Journal,
    ) -> Self {
        let engine = create_vt_engine(VtConfig {
            cols,
            rows,
            scrollback_limit: 10_000,
        });
        Self {
            workspace_id,
            pane_id,
            journal,
            role,
            last_frame: None,
            frames: VecDeque::new(),
            retained_cells: 0,
            retained_bytes: 0,
            direct_runner: None,
            direct_failure: None,
            received_output: false,
            tracker: {
                let mut tracker = CommandTracker::new(pane_id, engine);
                if role == PaneRole::Runner {
                    tracker.enable_runner();
                }
                tracker
            },
            detector: (role == PaneRole::Agent).then(AgentStateDetector::new),
            seq: 0,
            dirty: false,
            runner_metadata_dirty: false,
            runner_completions: None,
            last_runner_command: None,
            events,
        }
    }

    fn emit_agent_state(&self, state: Option<AgentState>) {
        if let Some(state) = state {
            self.journal.record(daedalus_proto::ActivityKind::Agent {
                pane_id: self.pane_id,
                state,
            });
            let _ = self.events.send(ServerEvent::AgentStateChanged {
                workspace_id: self.workspace_id,
                pane_id: self.pane_id,
                state,
            });
        }
    }

    fn report_runner_completion(&mut self, pane_exited: bool) {
        let Some(completions) = &self.runner_completions else {
            return;
        };
        if pane_exited {
            if self
                .last_runner_command
                .is_some_and(|last| last.elapsed() < RUNNER_EXIT_DEDUP)
            {
                return;
            }
        } else {
            self.last_runner_command = Some(Instant::now());
        }
        completions.record(self.workspace_id);
    }

    fn feed(&mut self, bytes: &[u8], writer: &mpsc::Sender<WriteRequest>) {
        let outcome = self.tracker.feed(bytes);
        if !outcome.terminal_replies.is_empty() {
            let (reply, _) = oneshot::channel();
            if let Err(error) = writer.try_send(WriteRequest {
                data: outcome.terminal_replies,
                reply,
            }) {
                tracing::warn!(pane_id = %self.pane_id, %error, "could not queue terminal reply");
            }
        }
        self.dirty = true;
        self.received_output |= !bytes.is_empty();
        for (status, cwd) in outcome.status_changed {
            let _ = self.events.send(ServerEvent::PaneStatusChanged {
                pane_id: self.pane_id,
                status,
                cwd,
            });
        }
        for (command, exit_code, has_failure_trace) in outcome.command_finished {
            self.journal.record(daedalus_proto::ActivityKind::Command {
                pane_id: self.pane_id,
                role: self.role,
                exit_code,
            });
            self.report_runner_completion(false);
            let _ = self.events.send(ServerEvent::CommandFinished {
                pane_id: self.pane_id,
                command,
                exit_code,
                has_failure_trace,
            });
        }
        if let Some(detector) = self.detector.as_mut() {
            let state = detector.observe_output(bytes, Instant::now());
            self.emit_agent_state(state);
        }
    }

    fn tick_runner_metadata(&mut self) {
        let insight = self.tracker.runner_insight();
        self.runner_metadata_dirty |= match &self.last_frame {
            Some(old) => old.insight != insight,
            None => {
                self.direct_runner.is_some()
                    && insight.is_some_and(|insight| insight.elapsed_secs > 0)
            }
        };
    }

    fn flush_delta(&mut self) {
        if self.dirty || self.runner_metadata_dirty {
            let grid_dirty = std::mem::take(&mut self.dirty);
            let metadata_dirty = std::mem::take(&mut self.runner_metadata_dirty);
            let received_output = std::mem::take(&mut self.received_output);
            let insight = self.tracker.runner_insight();
            let activity = self.tracker.activity().cloned();
            let seq = self.seq + 1;
            let grid = grid_dirty
                .then(|| {
                    self.tracker
                        .engine_mut()
                        .take_dirty_delta(self.pane_id, seq)
                })
                .flatten();
            let update = grid.or_else(|| match &self.last_frame {
                Some(old) if old.insight != insight || old.activity != activity => {
                    Some(old.clone())
                }
                None if metadata_dirty => {
                    // Leave the engine's initial grid dirtiness pending for real terminal output.
                    let snapshot = self.tracker.engine().snapshot(self.pane_id, seq);
                    Some(GridDelta {
                        terminal_modes: snapshot.terminal_modes,
                        pane_id: self.pane_id,
                        seq,
                        cols: snapshot.cols,
                        rows: snapshot.rows,
                        cursor: snapshot.cursor,
                        dirty_rows: Vec::new(),
                        history_generation: snapshot.history_generation,
                        scrollback_len: Some(snapshot.scrollback_len),
                        insight: None,
                        activity: None,
                    })
                }
                _ => None,
            });
            if let Some(mut delta) = update {
                self.seq = seq;
                delta.seq = seq;
                delta.insight = insight;
                delta.activity = activity;
                {
                    let rows = std::mem::take(&mut delta.dirty_rows);
                    self.last_frame = Some(delta.clone());
                    delta.dirty_rows = rows;
                }
                if received_output
                    && self.role == PaneRole::Agent
                    && let Some(row) = delta
                        .dirty_rows
                        .iter()
                        .rev()
                        .find(|row| {
                            row.cells.iter().any(|cell| {
                                cell.width > 0 && cell.text.chars().any(char::is_alphanumeric)
                            })
                        })
                        .or_else(|| delta.dirty_rows.last())
                {
                    self.journal
                        .record(daedalus_proto::ActivityKind::AgentOutput {
                            pane_id: self.pane_id,
                            abs_row: row.abs_row,
                            pane_seq: delta.seq,
                            history_generation: delta.history_generation,
                        });
                }
                let cells = delta.dirty_rows.iter().map(|row| row.cells.len()).sum();
                let bytes = bound_viewport(&mut delta.dirty_rows, delta.cols, delta.rows);
                self.frames.push_back((delta.clone(), cells, bytes));
                self.retained_cells += cells;
                self.retained_bytes += bytes;
                while self.frames.len() > MAX_UPDATE_FRAMES
                    || self.retained_cells > MAX_UPDATE_CELLS
                    || self.retained_bytes > MAX_GRID_ROW_BYTES
                {
                    if let Some((_, cells, bytes)) = self.frames.pop_front() {
                        self.retained_cells -= cells;
                        self.retained_bytes -= bytes;
                    }
                }
                let _ = self.events.send(ServerEvent::GridDelta(delta));
            }
        }
    }

    fn snapshot(&mut self) -> GridSnapshot {
        // A snapshot and journal anchor with the same sequence describe the same frame.
        self.flush_delta();
        let mut snapshot = self.tracker.engine().snapshot(self.pane_id, self.seq);
        snapshot.activity = self.tracker.activity().cloned();
        snapshot.insight = self.tracker.runner_insight();
        bound_viewport(&mut snapshot.rows_data, snapshot.cols, snapshot.rows);
        snapshot
    }

    fn updates(&mut self, after: Option<u64>, resize_owner: Option<Uuid>) -> TerminalUpdate {
        self.flush_delta();
        let Some(after) = after.filter(|after| {
            *after == self.seq
                || (*after < self.seq
                    && self
                        .frames
                        .front()
                        .is_some_and(|(frame, _, _)| frame.seq <= *after + 1))
        }) else {
            return TerminalUpdate {
                snapshot: Some(self.snapshot()),
                deltas: Vec::new(),
                resize_owner,
            };
        };
        TerminalUpdate {
            snapshot: None,
            deltas: self
                .frames
                .iter()
                .filter(|(frame, _, _)| frame.seq > after)
                .map(|(frame, _, _)| frame.clone())
                .collect(),
            resize_owner,
        }
    }

    fn finish(&mut self, exit_code: Option<i32>) {
        self.tracker.mark_exited(exit_code);
        if let (Some(runner), Some(code)) = (self.direct_runner.take(), exit_code)
            && code != 0
            && self.tracker.last_failure_trace().is_none()
        {
            let engine = self.tracker.engine();
            let end = engine.current_abs_row();
            let start = end.saturating_sub(MAX_DIRECT_TRACE_ROWS - 1);
            self.direct_failure = Some(FailureTrace {
                pane_id: self.pane_id,
                command: runner.command,
                exit_code: code,
                cwd: self.tracker.cwd().cloned().or(runner.cwd),
                output: engine.failure_output(start, end),
                captured_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_millis() as u64),
                git_branch: None,
                git_diff_stat: None,
                runner_assignment: None,
            });
            let _ = self.events.send(ServerEvent::CommandFinished {
                pane_id: self.pane_id,
                command: None,
                exit_code: code,
                has_failure_trace: true,
            });
        }
        self.dirty |= self.role == PaneRole::Runner;
        self.flush_delta();
        if let Some(detector) = self.detector.as_mut() {
            let state = detector.observe_exit(exit_code);
            self.emit_agent_state(state);
        }
        self.journal.record(daedalus_proto::ActivityKind::Exit {
            pane_id: self.pane_id,
            role: self.role,
            exit_code,
        });
        self.report_runner_completion(true);
        let _ = self.events.send(ServerEvent::PaneExited {
            pane_id: self.pane_id,
            exit_code,
        });
    }

    fn failure_trace(&self) -> Option<&FailureTrace> {
        self.tracker
            .last_failure_trace()
            .or(self.direct_failure.as_ref())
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

struct PaneCommands {
    master: Box<dyn portable_pty::MasterPty + Send>,
    write_tx: mpsc::Sender<WriteRequest>,
    launch_preset: Option<String>,
    size: PtySize,
    resize_owner: Option<Uuid>,
    monitor_root: Option<MonitorRoot>,
    verified_stopped: bool,
}

impl PaneCommands {
    fn retire_monitor_root(&self) {
        if let Some(root) = &self.monitor_root {
            root.retire();
        }
    }

    fn queue_input(&self, data: Vec<u8>, reply: oneshot::Sender<Result<(), ProtoError>>) {
        if let Err(err) = self.write_tx.try_send(WriteRequest { data, reply }) {
            let (msg, request) = match err {
                mpsc::error::TrySendError::Full(req) => ("PTY input queue full", req),
                mpsc::error::TrySendError::Closed(req) => ("PTY writer closed", req),
            };
            let _ = request.reply.send(Err(ProtoError::IoError(msg.into())));
        }
    }

    fn resize(
        &mut self,
        output: &mut PaneOutput,
        session: Option<Uuid>,
        cols: u16,
        rows: u16,
    ) -> Result<bool, ProtoError> {
        if self.resize_owner != session {
            return Err(ProtoError::InvalidRequest(
                "Take terminal resize ownership before changing its dimensions.".into(),
            ));
        }
        let (cols, rows) = native_terminal_grid_dimensions(cols, rows)?;
        let size = PtySize {
            cols,
            rows,
            ..self.size
        };
        if size.cols == self.size.cols && size.rows == self.size.rows {
            return Ok(false);
        }
        self.master
            .resize(size)
            .map_err(|err| ProtoError::IoError(err.to_string()))?;
        self.size = size;
        output.tracker.engine_mut().resize(size.cols, size.rows);
        output.dirty = true;
        Ok(true)
    }

    async fn handle(
        &mut self,
        output: &mut PaneOutput,
        command: PaneCmd,
        process: &mut crate::supervisor::ProcessHandle,
        observed_exit: bool,
    ) -> Option<oneshot::Sender<bool>> {
        match command {
            PaneCmd::SendInput { data, reply } => self.queue_input(data, reply),
            PaneCmd::Paste {
                data,
                submit,
                reply,
            } => {
                let mut data = if output.tracker.engine().terminal_modes().bracketed_paste {
                    wrap_bracketed_paste(&data)
                } else {
                    single_line_paste(&data)
                };
                if submit {
                    data.push(b'\r');
                }
                self.queue_input(data, reply);
            }
            PaneCmd::Resize {
                session,
                cols,
                rows,
                reply,
            } => {
                let _ = reply.send(self.resize(output, session, cols, rows));
            }
            PaneCmd::TakeResizeOwnership { session, reply } => {
                let changed = self.resize_owner.replace(session) != Some(session);
                let _ = reply.send(changed);
            }
            PaneCmd::GetSnapshot { reply } => {
                let _ = reply.send(output.snapshot());
            }
            PaneCmd::GetUpdates { after, reply } => {
                let _ = reply.send(output.updates(after, self.resize_owner));
            }
            PaneCmd::GetScrollback {
                offset_from_bottom,
                count,
                reply,
            } => {
                let engine = output.tracker.engine();
                let (mut rows, page) = engine.scrollback_page(offset_from_bottom, count);
                bound_history(&mut rows);
                let _ = reply.send(ScrollbackPage {
                    total_scrollback: engine.scrollback_len(),
                    rows,
                    page,
                });
            }
            PaneCmd::GetScrollbackAt {
                abs_row,
                history_generation,
                count,
                reply,
            } => {
                let engine = output.tracker.engine();
                let current_generation = engine.history_generation();
                let anchor_offset = if history_generation == current_generation && count > 0 {
                    engine.history_offset_at(abs_row, 1)
                } else {
                    None
                };
                let mut offset_from_bottom = anchor_offset.and_then(|anchor_offset| {
                    let outside_live = anchor_offset >= usize::from(self.size.rows);
                    engine
                        .history_offset_at(abs_row, count)
                        .map(|offset| offset.max(usize::from(outside_live)))
                });
                let (mut rows, mut page) = offset_from_bottom
                    .map(|offset| engine.scrollback_page(offset, count))
                    .unwrap_or_default();
                if offset_from_bottom.is_some() && !rows.iter().any(|row| row.abs_row == abs_row) {
                    offset_from_bottom = anchor_offset;
                    (rows, page) = offset_from_bottom
                        .map(|offset| engine.scrollback_page(offset, count))
                        .unwrap_or_default();
                }
                bound_history(&mut rows);
                let _ = reply.send(ScrollbackAt {
                    history_generation: current_generation,
                    total_scrollback: engine.scrollback_len(),
                    offset_from_bottom: page
                        .map(|page| page.offset_from_bottom)
                        .or(offset_from_bottom),
                    rows,
                    page,
                });
            }
            PaneCmd::Search {
                query,
                case_sensitive,
                reply,
            } => {
                let engine = output.tracker.engine();
                let _ = reply.send((
                    engine.scrollback_len(),
                    engine.search(&query, case_sensitive),
                ));
            }
            PaneCmd::GetFailureTrace { reply } => {
                let _ = reply.send(output.failure_trace().cloned());
            }
            PaneCmd::GetSummary { reply } => {
                let status = output.tracker.status();
                let agent_state = output.detector.as_ref().map(AgentStateDetector::state);
                let tab_activity = (output.role == PaneRole::Agent).then(|| {
                    PaneTabActivity::from_terminal(status, agent_state, output.tracker.activity())
                });
                let _ = reply.send(PaneSummary {
                    id: output.pane_id,
                    workspace_id: output.workspace_id,
                    role: output.role,
                    status,
                    cols: self.size.cols,
                    rows: self.size.rows,
                    cwd: output.tracker.cwd().cloned(),
                    last_exit_code: output
                        .direct_failure
                        .as_ref()
                        .map(|trace| trace.exit_code)
                        .or_else(|| output.tracker.last_exit_code()),
                    has_failure_trace: output.failure_trace().is_some(),
                    launch_preset: self.launch_preset.clone(),
                    session_name: None,
                    default_shell_fallback: None,
                    agent_state,
                    tab_activity,
                });
            }
            PaneCmd::SetAgentState {
                state,
                require_live,
                reply,
            } => {
                let result = if require_live
                    && !agent_state_target_is_live(output.tracker.status(), observed_exit)
                {
                    Ok(None)
                } else if let Some(detector) = output.detector.as_mut() {
                    let update =
                        detector.set_override(state, Instant::now(), Duration::from_secs(30));
                    output.emit_agent_state(update);
                    Ok(Some(update.is_some()))
                } else {
                    Err(ProtoError::InvalidRequest(format!(
                        "pane {} is not an agent pane",
                        output.pane_id
                    )))
                };
                let _ = reply.send(result);
            }
            PaneCmd::VerifyStopped { reply } => {
                if !self.verified_stopped {
                    self.verified_stopped = process.verify_natural_stop().await;
                }
                let _ = reply.send(self.verified_stopped);
            }
            PaneCmd::Close { reply } => return Some(reply),
        }
        None
    }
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
                    Some(PtyOutput::Bytes(bytes)) => output.feed(&bytes, &commands.write_tx),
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
                if let Some(detector) = output.detector.as_mut() {
                    let state = detector.observe_tick(Instant::now());
                    output.emit_agent_state(state);
                }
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
    let stopped = teardown_pane(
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

async fn teardown_pane(
    write_tx: mpsc::Sender<WriteRequest>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer_handle: std::thread::JoinHandle<()>,
    mut proc_handle: crate::supervisor::ProcessHandle,
) -> bool {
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
        writer_stopped && proc_handle.is_stopped()
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn implicit_agent_target_is_offline_as_soon_as_exit_is_observed() {
        assert!(agent_state_target_is_live(PaneStatus::Busy, false));
        // ConPTY can still be draining with a live-looking tracker status.
        assert!(!agent_state_target_is_live(PaneStatus::Busy, true));
        assert!(!agent_state_target_is_live(
            PaneStatus::Exited { code: Some(0) },
            false,
        ));
    }

    #[test]
    fn terminal_grid_budget_preserves_tall_panes_and_rejects_excess_cells() {
        assert_eq!(terminal_grid_dimensions(0, 0).unwrap(), (1, 1));
        assert_eq!(terminal_grid_dimensions(120, 400).unwrap(), (120, 400));
        assert_eq!(terminal_grid_dimensions(512, 512).unwrap(), (512, 512));
        assert!(matches!(
            terminal_grid_dimensions(513, 512),
            Err(ProtoError::InvalidRequest(_))
        ));
    }

    #[test]
    fn conpty_grid_axes_fit_signed_terminal_dimensions() {
        for (cols, rows) in [(120, 400), (32767, 8), (8, 32767)] {
            validate_conpty_dimensions(cols, rows).unwrap();
        }
        for (cols, rows) in [(32768, 8), (8, 32768)] {
            assert!(matches!(
                validate_conpty_dimensions(cols, rows),
                Err(ProtoError::InvalidRequest(_))
            ));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn native_grid_accepts_unsigned_dimensions_outside_windows() {
        for (cols, rows) in [(u16::MAX, 1), (1, u16::MAX)] {
            assert_eq!(
                native_terminal_grid_dimensions(cols, rows).unwrap(),
                (cols, rows)
            );
        }
    }

    #[test]
    fn closed_receiver_keeps_reader_draining_through_eof() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let mut pipe = std::io::Cursor::new(vec![0; 16_384]);
        read_pty_output(&mut pipe, tx);
        assert_eq!(pipe.position(), 16_384);
    }

    #[tokio::test]
    async fn timed_out_exit_drains_buffered_output_without_waiting_for_eof() {
        let (reader, mut receiver) = mpsc::channel(2);
        reader.send(PtyOutput::Bytes(vec![42])).await.unwrap();
        let elapsed = Some(tokio::time::Instant::now());
        assert!(
            matches!(next_pty_output(&mut receiver, elapsed).await, Some(PtyOutput::Bytes(bytes)) if bytes == [42])
        );
        assert!(next_pty_output(&mut receiver, elapsed).await.is_none());
        assert!(reader.is_closed());
    }

    #[test]
    fn activity_flushes_without_cells_and_coalesces_duplicate_titles() {
        let (events, mut receiver) = broadcast::channel(16);
        let (writer, _) = mpsc::channel(1);
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            PaneId::new(),
            PaneRole::Service,
            8,
            2,
            EventPublisher::new(events),
            Default::default(),
        );
        output.feed(b"seed", &writer);
        output.flush_delta();
        assert!(matches!(receiver.try_recv(), Ok(ServerEvent::GridDelta(_))));
        output.feed(b"\x1b]0;codex\x07", &writer);
        output.flush_delta();
        let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
            panic!("missing title delta")
        };
        assert!(delta.dirty_rows.is_empty());
        assert_eq!(delta.activity.unwrap().title, "codex");
        output.feed(b"\x1b]0;codex\x07", &writer);
        output.flush_delta();
        assert!(receiver.try_recv().is_err());
        output.feed(b"\x07\x07", &writer);
        output.flush_delta();
        let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
            panic!("missing attention delta")
        };
        assert_eq!(delta.activity.unwrap().attention_seq, 2);
    }

    #[test]
    fn terminal_mode_changes_publish_a_grid_event_without_cells() {
        let (events, mut receiver) = broadcast::channel(16);
        let (writer, _) = mpsc::channel(1);
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            PaneId::new(),
            PaneRole::Service,
            8,
            2,
            EventPublisher::new(events),
            Default::default(),
        );
        output.feed(b"seed", &writer);
        output.flush_delta();
        let _ = receiver.try_recv().unwrap();

        output.feed(b"\x1b[?1000;1006h", &writer);
        output.flush_delta();
        let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
            panic!("missing mode delta");
        };
        assert_eq!(delta.seq, 2);
        assert!(delta.dirty_rows.is_empty());
        assert_eq!(
            delta.terminal_modes.mouse,
            daedalus_proto::MouseTracking::Button
        );
        assert!(delta.terminal_modes.sgr_mouse);
    }

    #[test]
    fn terminal_updates_replay_retained_frames_and_resync_after_history_gap() {
        let (events, _) = broadcast::channel(2);
        let (writer, _reader) = mpsc::channel(1);
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            PaneId::new(),
            PaneRole::Service,
            8,
            2,
            EventPublisher::new(events),
            Default::default(),
        );
        let initial = output.updates(None, None).snapshot.unwrap();
        output.feed(b"one", &writer);
        let next = output.updates(Some(initial.seq), None);
        assert!(next.snapshot.is_none());
        assert_eq!(next.deltas.len(), 1);
        let seq = next.deltas[0].seq;
        assert_eq!(seq, initial.seq + 1);
        assert!(output.updates(Some(seq), None).deltas.is_empty());

        for _ in 0..256 {
            output.feed(b"two\r\n", &writer);
            output.flush_delta();
        }
        let gap = output.updates(Some(seq), None);
        let recovered = gap.snapshot.unwrap();
        assert!(recovered.seq > seq);
        assert!(gap.deltas.is_empty());
        assert!(
            output
                .updates(Some(recovered.seq + 1), None)
                .snapshot
                .is_some()
        );
    }

    #[tokio::test]
    async fn exits_after_queued_and_late_output_and_flushes_once() {
        let pane_id = PaneId::new();
        let (events, mut subscribed) = broadcast::channel(32);
        let (write_tx, mut write_rx) = mpsc::channel::<WriteRequest>(8);
        let journal = crate::journal::Journal::default();
        let workspace_id = WorkspaceId::new();
        let epoch = WorkspaceId::new();
        let start = journal.read(workspace_id, epoch, None).cursor;
        let mut output = PaneOutput::new(
            workspace_id,
            pane_id,
            PaneRole::Runner,
            80,
            24,
            EventPublisher::new(events),
            journal.clone(),
        );
        let (tx, mut rx) = mpsc::channel(2);
        tx.send(PtyOutput::Bytes(b"abc\x1b[6n\x1b]133;C\x07".to_vec()))
            .await
            .unwrap();
        let reader = async {
            let reply = write_rx.recv().await.unwrap();
            assert_eq!(reply.data, b"\x1b[1;4R");
            tx.send(PtyOutput::Bytes(b"late\x1b]133;D;7\x07".to_vec()))
                .await
                .unwrap();
            tx.send(PtyOutput::Closed).await.unwrap();
        };
        let drain = async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while let Some(PtyOutput::Bytes(bytes)) = next_pty_output(&mut rx, Some(deadline)).await
            {
                output.feed(&bytes, &write_tx);
            }
            output.finish(Some(7));
        };
        tokio::join!(drain, reader);
        let history = journal.read(workspace_id, epoch, Some(start));
        assert_eq!(
            history
                .entries
                .iter()
                .map(|entry| &entry.kind)
                .collect::<Vec<_>>(),
            [
                &daedalus_proto::ActivityKind::Command {
                    pane_id,
                    role: PaneRole::Runner,
                    exit_code: 7
                },
                &daedalus_proto::ActivityKind::Exit {
                    pane_id,
                    role: PaneRole::Runner,
                    exit_code: Some(7)
                },
            ]
        );
        let mut observed = Vec::new();
        while let Ok(event) = subscribed.try_recv() {
            observed.push(event);
        }
        assert!(
            matches!(
                &observed[..],
                [
                    ServerEvent::PaneStatusChanged { .. },
                    ServerEvent::CommandFinished {
                        exit_code: 7,
                        has_failure_trace: true,
                        ..
                    },
                    ServerEvent::GridDelta(_),
                    ServerEvent::PaneExited {
                        exit_code: Some(7),
                        ..
                    },
                ]
            ),
            "{observed:?}"
        );
        assert!(
            output
                .tracker
                .last_failure_trace()
                .unwrap()
                .output
                .contains("late")
        );
    }
}
