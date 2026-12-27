use super::{RunnerCompletions, WriteRequest};
use crate::agent_detector::AgentStateDetector;
use crate::event_broadcast::{EventPublisher, Observation};
use crate::terminal_wire::{MAX_GRID_ROW_BYTES, bound_viewport};
use daedalus_proto::actions_v2::TerminalUpdate;
use daedalus_proto::{
    AgentState, FailureTrace, GridDelta, GridSnapshot, PaneId, PaneRole, ServerEvent, WorkspaceId,
};
use daedalus_vt::{CommandTracker, VtConfig, create_vt_engine};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

const MAX_UPDATE_FRAMES: usize = 32;
const MAX_UPDATE_CELLS: usize = 64 * 1024;
const MAX_DIRECT_TRACE_ROWS: usize = 200;
/// The wall-clock output time is refreshed at most this often, so busy panes do not churn it.
const OUTPUT_WALL_THROTTLE_MS: u64 = 5_000;
/// A pane's last line is read from the screen at most this often.
const LAST_LINE_THROTTLE: Duration = Duration::from_millis(OUTPUT_WALL_THROTTLE_MS);
const RUNNER_EXIT_DEDUP: Duration = Duration::from_millis(250);
/// A pane's last line is cut to this many characters.
const LAST_LINE_CHARS: usize = 160;

/// The wall clock in Unix milliseconds, 0 if it is set before 1970.
pub(super) fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub(super) struct DirectRunner {
    pub(super) command: Option<String>,
    pub(super) cwd: Option<PathBuf>,
}

/// Only a complete, exact copy of the pending paste is terminal echo.
/// A mismatch restores the entire prefix for ordinary prompt detection.
pub(super) struct PasteEcho {
    bytes: Vec<u8>,
    matched: usize,
}

impl PasteEcho {
    pub(super) fn expected(master: &dyn portable_pty::MasterPty, data: &[u8]) -> Option<Self> {
        #[cfg(unix)]
        if master
            .get_termios()
            .is_some_and(|t| t.local_flags.bits() & nix::libc::ECHO != 0)
            && !data.iter().any(u8::is_ascii_control)
        {
            return Some(Self {
                bytes: data.to_vec(),
                matched: 0,
            });
        }
        #[cfg(not(unix))]
        let _ = (master, data);
        None
    }

    fn filter<'a>(pending: &mut Option<Self>, input: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        use std::borrow::Cow;
        let Some(mut echo) = pending.take() else {
            return Cow::Borrowed(input);
        };
        let remaining = &echo.bytes[echo.matched..];
        if let Some(after) = input.strip_prefix(remaining) {
            return Cow::Borrowed(after);
        }
        if remaining.starts_with(input) {
            echo.matched += input.len();
            *pending = Some(echo);
            return Cow::Borrowed(&[]);
        }
        echo.bytes.truncate(echo.matched);
        echo.bytes.extend_from_slice(input);
        Cow::Owned(echo.bytes)
    }
}

#[test]
fn template_ready_once_replays_mismatches_and_keeps_real_prompts_after_echo() {
    let paste = || {
        Some(PasteEcho {
            bytes: b"Do not approve.".to_vec(),
            matched: 0,
        })
    };
    let mut pending = paste();
    assert!(PasteEcho::filter(&mut pending, b"Do not ").is_empty());
    assert!(pending.is_some());
    assert_eq!(
        PasteEcho::filter(&mut pending, b"approve.Continue (y/n)").as_ref(),
        b"Continue (y/n)"
    );
    assert!(pending.is_none());

    let mut pending = paste();
    assert!(PasteEcho::filter(&mut pending, b"Do ").is_empty());
    assert_eq!(
        PasteEcho::filter(&mut pending, b"you want to proceed?").as_ref(),
        b"Do you want to proceed?"
    );
    assert!(pending.is_none());
}

pub(super) struct PaneOutput {
    pub(super) paste_echo: Option<PasteEcho>,
    pub(super) starting_alias: bool,
    pub(super) job: Option<crate::registry::jobs::JobOutput>,
    pub(super) observations: super::dispatch::Observations,
    pub(super) exit: Arc<std::sync::OnceLock<Option<i32>>>,
    last_frame: Option<GridDelta>,
    frames: VecDeque<(GridDelta, usize, usize)>,
    retained_cells: usize,
    retained_bytes: usize,
    pub(super) direct_runner: Option<DirectRunner>,
    pub(super) direct_failure: Option<FailureTrace>,
    pub(super) pinned: bool,
    received_output: bool,
    pub(super) owner: super::PaneOwner,
    pub(super) role: PaneRole,

    pub(super) pane_id: PaneId,
    pub(super) tracker: CommandTracker,
    pub(super) detector: Option<AgentStateDetector>,
    last_program_revision: u64,
    announced_program: Option<daedalus_proto::ProgramStatus>,
    seq: u64,
    pub(super) dirty: bool,
    pub(super) runner_metadata_dirty: bool,
    pub(super) runner_completions: Option<Arc<RunnerCompletions>>,
    last_runner_command: Option<Instant>,
    pub(super) last_output: Option<Instant>,
    pub(super) last_output_wall_ms: Option<u64>,
    last_line: Option<String>,
    /// When `last_line` was read from the screen. Monotonic, so a wall clock set back does
    /// not hold the line.
    last_line_at: Option<Instant>,
    /// Output arrived since `last_line` was read.
    last_line_stale: bool,
    events: EventPublisher,
}

/// A cell-less update that carries the current grid metadata, for runner metadata changes
/// before any frame was sent.
fn metadata_only_delta(pane_id: PaneId, seq: u64, snapshot: GridSnapshot) -> GridDelta {
    GridDelta {
        terminal_modes: snapshot.terminal_modes,
        pane_id,
        seq,
        cols: snapshot.cols,
        rows: snapshot.rows,
        cursor: snapshot.cursor,
        dirty_rows: Vec::new(),
        history_generation: snapshot.history_generation,
        scrollback_len: Some(snapshot.scrollback_len),
        insight: None,
        activity: None,
    }
}

impl PaneOutput {
    #[cfg(test)]
    pub(super) fn new(
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cols: u16,
        rows: u16,
        events: EventPublisher,
        journal: crate::journal::Journal,
    ) -> Self {
        Self::with_job(
            workspace_id,
            pane_id,
            role,
            cols,
            rows,
            events,
            journal,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn with_job(
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cols: u16,
        rows: u16,
        events: EventPublisher,
        journal: crate::journal::Journal,
        job: Option<crate::registry::jobs::JobOutput>,
    ) -> Self {
        let engine = create_vt_engine(VtConfig {
            cols,
            rows,
            scrollback_limit: if job.is_some() { 0 } else { 10_000 },
        });
        Self {
            starting_alias: false,
            paste_echo: None,
            job,
            observations: Default::default(),
            owner: super::PaneOwner::new(workspace_id, journal),
            pane_id,
            role,
            exit: Default::default(),
            last_frame: None,
            frames: VecDeque::new(),
            retained_cells: 0,
            retained_bytes: 0,
            direct_runner: None,
            direct_failure: None,
            pinned: false,
            received_output: false,
            tracker: {
                let mut tracker = CommandTracker::new(pane_id, engine);
                if role == PaneRole::Runner {
                    tracker.enable_runner();
                }
                tracker
            },
            detector: (role == PaneRole::Agent).then(AgentStateDetector::new),
            last_program_revision: 0,
            announced_program: None,
            seq: 0,
            dirty: false,
            runner_metadata_dirty: false,
            runner_completions: None,
            last_runner_command: None,
            last_output: None,
            last_output_wall_ms: None,
            last_line: None,
            last_line_at: None,
            last_line_stale: false,
            events,
        }
    }

    pub(super) fn program_status(&self) -> Option<daedalus_proto::ProgramStatus> {
        if self
            .detector
            .as_ref()
            .is_some_and(AgentStateDetector::overridden)
        {
            return None;
        }
        self.tracker.program_status()
    }

    /// Keep terminal reports out of the Board and journal's agent state.
    /// Membership watchers also cover panes without a grid subscription.
    pub(super) fn publish_status(&mut self, state: Option<AgentState>) {
        let program = self.program_status();
        if self.announced_program != program || (state.is_some() && program.is_none()) {
            // Uncovering an earlier report must not run a rule a second time.
            if let Some(status) = program
                && status.revision > self.last_program_revision
            {
                self.last_program_revision = status.revision;
                self.events
                    .observe(Observation::Program(self.pane_id, status.state));
            }
            self.announced_program = program;
            let _ = self.events.send(ServerEvent::WorkspaceMembershipChanged);
        }

        if let Some(state) = state {
            let owner = self.owner.get();
            owner.1.record(daedalus_proto::ActivityKind::Agent {
                pane_id: self.pane_id,
                state,
            });
            let _ = self.events.send(ServerEvent::AgentStateChanged {
                workspace_id: owner.0,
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
        completions.record(self.owner.get().0);
    }

    /// Records an output chunk. The wall-clock time only moves when the previous value is old enough.
    pub(super) fn note_output(&mut self, now: Instant, wall_ms: u64) {
        self.last_output = Some(now);
        if self
            .last_output_wall_ms
            .is_none_or(|last| wall_ms.saturating_sub(last) >= OUTPUT_WALL_THROTTLE_MS)
        {
            self.last_output_wall_ms = Some(wall_ms);
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8], writer: &mpsc::Sender<WriteRequest>) {
        self.feed_at(bytes, writer, Instant::now(), wall_clock_ms());
    }

    /// The last non-blank row of the visible screen, as of the last capture. Output that came
    /// within the throttle window after a capture is caught up once the window has passed.
    pub(super) fn last_line(&mut self, now: Instant) -> Option<String> {
        self.capture_last_line(now);
        self.last_line.clone()
    }

    fn capture_last_line(&mut self, now: Instant) {
        if !self.last_line_stale
            || self
                .last_line_at
                .is_some_and(|last| now.saturating_duration_since(last) < LAST_LINE_THROTTLE)
        {
            return;
        }
        self.last_line_stale = false;
        self.last_line_at = Some(now);
        let screen = self.tracker.engine().snapshot(self.pane_id, self.seq);
        self.last_line = screen.rows_data.iter().rev().find_map(|row| {
            let text: String = row.cells.iter().map(|cell| cell.text.as_str()).collect();
            let text = text.trim_end();
            (!text.trim().is_empty()).then(|| text.chars().take(LAST_LINE_CHARS).collect())
        });
    }

    pub(super) fn feed_at(
        &mut self,
        bytes: &[u8],
        writer: &mpsc::Sender<WriteRequest>,
        now: Instant,
        wall_ms: u64,
    ) {
        if !bytes.is_empty() {
            self.note_output(now, wall_ms);
        }
        self.observations.advance();
        let outcome = self.tracker.feed(bytes);
        let overridden = self
            .detector
            .as_ref()
            .is_some_and(AgentStateDetector::overridden);
        let mut completed_turns = 0;
        for status in outcome.program_changes {
            completed_turns += u64::from(self.observations.program(status, overridden));
        }
        // A reader taking a turn baseline must see the markers and their count together.
        if let Some(job) = &self.job {
            job.lock().unwrap().append(bytes, completed_turns);
        }
        if self.job.is_none() && !bytes.is_empty() {
            self.last_line_stale = true;
            self.capture_last_line(now);
        }
        if !outcome.terminal_replies.is_empty() {
            let (reply, _) = oneshot::channel();
            if let Err(error) = writer.try_send(WriteRequest {
                proof: None,
                data: outcome.terminal_replies,
                written: None,
                reply,
            }) {
                tracing::warn!(pane_id = %self.pane_id, %error, "could not queue terminal reply");
            }
        }
        if self.job.is_some() {
            return;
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
        let mut commands = outcome.command_finished.into_iter().peekable();
        while let Some((command, exit_code, has_failure_trace)) = commands.next() {
            if self.role == PaneRole::Runner && exit_code != 0 {
                // A batch exposes only its final trace. Never forward a later
                // command's output on behalf of an earlier failure.
                let trace = if commands.peek().is_none() {
                    self.tracker.last_failure_trace().cloned().map(Arc::new)
                } else {
                    None
                };
                self.events
                    .observe(Observation::Failure(self.pane_id, trace));
            }
            self.owner
                .get()
                .1
                .record(daedalus_proto::ActivityKind::Command {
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
        // An echoed shell command is never evidence that its child is ready.
        let bytes = if self.starting_alias {
            if let Some(offset) = outcome.command_output_start {
                self.starting_alias = false;
                &bytes[offset..]
            } else {
                &[][..]
            }
        } else {
            bytes
        };
        let bytes = PasteEcho::filter(&mut self.paste_echo, bytes);
        let state = self
            .detector
            .as_mut()
            .and_then(|detector| detector.observe_output(&bytes, now));
        if let Some(state) = state
            && !overridden
        {
            self.observations.agent(state);
        }
        self.publish_status(state);
    }

    pub(super) fn tick_agent(&mut self, now: Instant) {
        let Some(detector) = self.detector.as_mut() else {
            return;
        };
        // A tick can clear a forced Thinking and surface Idle in one step.
        // Only a transition following observed output can prove readiness.
        let overridden = detector.overridden();
        let state = detector.observe_tick(now);
        if let Some(state) = state
            && !overridden
            && self.observations.detector_seen
        {
            self.observations.agent(state);
        }
        self.publish_status(state);
    }

    pub(super) fn tick_runner_metadata(&mut self) -> Option<daedalus_proto::RunnerInsight> {
        let insight = self.tracker.runner_insight();
        self.runner_metadata_dirty |= match &self.last_frame {
            Some(old) => old.insight != insight,
            None => {
                self.direct_runner.is_some()
                    && insight
                        .as_ref()
                        .is_some_and(|insight| insight.elapsed_secs > 0)
            }
        };
        insight
    }

    pub(super) fn flush_delta(&mut self) {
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
                    Some(metadata_only_delta(self.pane_id, seq, snapshot))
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
                if received_output {
                    self.record_agent_output(&delta);
                }
                let delta = self.retain_frame(delta);
                let _ = self.events.send(ServerEvent::GridDelta(delta));
            }
        }
    }

    /// Journals the last row of an agent pane's output that carries visible text.
    fn record_agent_output(&self, delta: &GridDelta) {
        if self.role == PaneRole::Agent
            && let Some(row) = delta
                .dirty_rows
                .iter()
                .rev()
                .find(|row| {
                    row.cells
                        .iter()
                        .any(|cell| cell.width > 0 && cell.text.chars().any(char::is_alphanumeric))
                })
                .or_else(|| delta.dirty_rows.last())
        {
            self.owner
                .get()
                .1
                .record(daedalus_proto::ActivityKind::AgentOutput {
                    pane_id: self.pane_id,
                    abs_row: row.abs_row,
                    pane_seq: delta.seq,
                    history_generation: delta.history_generation,
                });
        }
    }

    /// Bounds the delta's viewport, keeps a copy for replay within the frame, cell and byte
    /// budgets, and returns the bounded delta to broadcast.
    fn retain_frame(&mut self, mut delta: GridDelta) -> GridDelta {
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
        delta
    }

    pub(super) fn snapshot(&mut self) -> GridSnapshot {
        // Elapsed time can change between timer ticks. Publish any change before
        // taking the snapshot and use the exact sample associated with its sequence.
        let initial_insight = self.tick_runner_metadata();
        self.flush_delta();
        let mut snapshot = self.tracker.engine().snapshot(self.pane_id, self.seq);
        snapshot.activity = self.tracker.activity().cloned();
        snapshot.insight = match &self.last_frame {
            Some(frame) => frame.insight.clone(),
            None => initial_insight,
        };
        bound_viewport(&mut snapshot.rows_data, snapshot.cols, snapshot.rows);
        snapshot
    }

    pub(super) fn updates(
        &mut self,
        after: Option<u64>,
        resize_owner: Option<Uuid>,
    ) -> TerminalUpdate {
        self.flush_delta();
        let Some(after) = after.filter(|after| {
            *after == self.seq
                || (*after < self.seq
                    && self
                        .frames
                        .front()
                        .is_some_and(|(frame, _, _)| frame.seq <= *after + 1)
                    // Retained animation timestamps describe the earlier send.
                    // A viewer catching up needs the current playback position.
                    && !self.frames.iter().any(|(frame,_,_)| frame.seq > *after && frame.dirty_rows.iter()
                        .flat_map(|row|&row.images)
                        .any(|image| image.animation.as_ref().is_some_and(|a| a.playing))))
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

    pub(super) fn set_pinned(&mut self, pinned: bool) -> bool {
        if self.pinned == pinned {
            return false;
        }
        self.pinned = pinned;
        // Wake viewers that reconcile pane summaries, including on process exit.
        let _ = self.events.send(ServerEvent::WorkspaceMembershipChanged);
        true
    }

    pub(super) fn finish(&mut self, exit_code: Option<i32>) {
        // Publish before any exit events. Detach can beat the event receiver.
        if let Some(job) = &self.job {
            job.lock().unwrap().finish(exit_code);
            return;
        }
        let _ = self.exit.set(exit_code);
        self.tracker.mark_exited(exit_code);
        self.set_pinned(false);
        if let (Some(runner), Some(code)) = (self.direct_runner.take(), exit_code)
            && code != 0
            && self.tracker.last_failure_trace().is_none()
        {
            let engine = self.tracker.engine();
            self.direct_failure = Some(FailureTrace {
                pane_id: self.pane_id,
                command: runner.command,
                exit_code: code,
                cwd: self.tracker.cwd().cloned().or(runner.cwd),
                output: engine.recent_failure_output(MAX_DIRECT_TRACE_ROWS),
                captured_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_millis() as u64),
                git_branch: None,
                git_diff_stat: None,
                runner_assignment: None,
            });
            self.events.observe(Observation::Failure(
                self.pane_id,
                self.direct_failure.clone().map(Arc::new),
            ));
            let _ = self.events.send(ServerEvent::CommandFinished {
                pane_id: self.pane_id,
                command: None,
                exit_code: code,
                has_failure_trace: true,
            });
        }
        self.dirty |= self.role == PaneRole::Runner;
        self.flush_delta();
        let state = self
            .detector
            .as_mut()
            .and_then(|detector| detector.observe_exit(exit_code));
        self.publish_status(state);
        self.owner
            .get()
            .1
            .record(daedalus_proto::ActivityKind::Exit {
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

    pub(super) fn failure_trace(&self) -> Option<&FailureTrace> {
        self.tracker
            .last_failure_trace()
            .or(self.direct_failure.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast;

    #[test]
    fn direct_failure_keeps_primary_output_across_alternate_screen_id_gaps() {
        let (events, _receiver) = broadcast::channel(4);
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            PaneId::new(),
            PaneRole::Runner,
            12,
            2,
            EventPublisher::new(events),
            Default::default(),
        );
        output.direct_runner = Some(DirectRunner {
            command: None,
            cwd: None,
        });
        output.tracker.start_direct_command();
        let data = format!(
            "error\x1b[?1049h{}\x1b[?1049l\r\ndetail\r\n",
            "alt\r\n".repeat(MAX_DIRECT_TRACE_ROWS + 1)
        );
        let (writer, _writes) = mpsc::channel(8);
        output.feed_at(data.as_bytes(), &writer, Instant::now(), 0);
        output.finish(Some(1));
        assert_eq!(output.direct_failure.unwrap().output, "error\ndetail");
    }

    #[test]
    fn runner_snapshot_sequences_elapsed_time_before_periodic_tick() {
        let cases = [false, true].map(|silent| {
            let (events, _receiver) = broadcast::channel(4);
            let mut output = PaneOutput::new(
                WorkspaceId::new(),
                PaneId::new(),
                PaneRole::Runner,
                8,
                2,
                EventPublisher::new(events),
                Default::default(),
            );
            output.direct_runner = Some(DirectRunner {
                command: None,
                cwd: None,
            });
            output.tracker.start_direct_command();
            if !silent {
                let (writer, _writes) = mpsc::channel(8);
                output.feed_at(b"running", &writer, Instant::now(), 0);
            }
            let before = output.snapshot();
            assert_eq!(before.seq, if silent { 0 } else { 1 });
            (output, before)
        });
        // No actor loop is running, so the metadata timer cannot fire.
        std::thread::sleep(Duration::from_secs(1));
        for (mut output, before) in cases {
            let after = output.snapshot();
            assert_eq!(after.rows_data, before.rows_data);
            assert!(
                after.insight.as_ref().unwrap().elapsed_secs > before.insight.unwrap().elapsed_secs
            );
            assert_eq!(after.seq, before.seq + 1);
            let replay = output.updates(Some(before.seq), None);
            assert_eq!(replay.deltas.len(), 1);
            assert!(replay.deltas[0].dirty_rows.is_empty());
            assert_eq!(replay.deltas[0].insight, after.insight);
        }
    }

    #[test]
    fn program_status_respects_overrides_and_never_issues_input() {
        let (events, mut receiver) = broadcast::channel(16);
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            PaneId::new(),
            PaneRole::Agent,
            80,
            10,
            EventPublisher::new(events),
            Default::default(),
        );
        let now = Instant::now();
        let (writer, mut writes) = mpsc::channel(8);
        for _ in 0..2 {
            output.feed_at(
                b"\x1b]7501;state=blocked:kind=permission:msg=eWVz\x07",
                &writer,
                now,
                0,
            );
        }
        let blocked = output.program_status().unwrap();
        assert_eq!(blocked.state, daedalus_proto::ProgramState::Blocked);
        assert!(matches!(
            receiver.try_recv(),
            Ok(ServerEvent::WorkspaceMembershipChanged)
        ));
        assert!(receiver.try_recv().is_err());
        assert_eq!(output.detector.as_ref().unwrap().state(), AgentState::Idle);
        output.feed_at(b"Working...", &writer, now, 0);
        assert_eq!(output.program_status(), Some(blocked));
        let state = output.detector.as_mut().unwrap().set_override(
            AgentState::Idle,
            now,
            Duration::from_secs(30),
        );
        output.publish_status(state);
        assert_eq!(output.program_status(), None);
        output.feed_at(b"\x1b]7501;state=done\x07", &writer, now, 0);
        assert_eq!(output.program_status(), None);
        let state = output
            .detector
            .as_mut()
            .unwrap()
            .observe_tick(now + Duration::from_secs(31));
        output.publish_status(state);
        assert_eq!(
            output.program_status().unwrap().state,
            daedalus_proto::ProgramState::Done
        );
        assert!(writes.try_recv().is_err());
    }

    #[test]
    fn retain_frame_evicts_oldest_past_frame_budget_and_keeps_totals() {
        let (events, _receiver) = broadcast::channel(4);
        let pane_id = PaneId::new();
        let mut output = PaneOutput::new(
            WorkspaceId::new(),
            pane_id,
            PaneRole::Service,
            8,
            2,
            EventPublisher::new(events),
            Default::default(),
        );
        let total = MAX_UPDATE_FRAMES as u64 + 3;
        for seq in 1..=total {
            let mut snapshot = output.tracker.engine().snapshot(pane_id, seq);
            let mut delta = metadata_only_delta(pane_id, seq, snapshot.clone());
            delta.dirty_rows = std::mem::take(&mut snapshot.rows_data);
            let sent = output.retain_frame(delta);
            assert_eq!(sent.seq, seq);
        }
        assert_eq!(output.frames.len(), MAX_UPDATE_FRAMES);
        assert_eq!(output.frames.front().unwrap().0.seq, 4);
        assert_eq!(output.frames.back().unwrap().0.seq, total);
        let cells: usize = output.frames.iter().map(|(_, cells, _)| cells).sum();
        let bytes: usize = output.frames.iter().map(|(_, _, bytes)| bytes).sum();
        assert!(cells > 0);
        assert_eq!(output.retained_cells, cells);
        assert_eq!(output.retained_bytes, bytes);
    }
}
