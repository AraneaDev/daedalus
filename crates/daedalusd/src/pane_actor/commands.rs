use super::output::PaneOutput;
use super::{
    PaneActivity, PaneCmd, ScrollbackAt, ScrollbackPage, WriteRequest,
    native_terminal_grid_dimensions, pane_is_live,
};
use crate::agent_detector::AgentStateDetector;
use crate::agent_nudge::guard::{Guard, prompt_bytes};
use crate::process::monitor_root::MonitorRoot;
use crate::terminal_wire::bound_history;
use daedalus_proto::AgentState;
use daedalus_proto::types::PaneTabActivity;
use daedalus_proto::{PaneRole, PaneSummary, ProtoError, single_line_paste, wrap_bracketed_paste};
use daedalus_vt::VtEngine;
use portable_pty::PtySize;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

fn local_authority(host: &str) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    #[cfg(unix)]
    let name = nix::unistd::gethostname().ok();
    #[cfg(windows)]
    let name = std::env::var_os("COMPUTERNAME");
    name.as_deref()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(host))
}

pub(super) struct PaneCommands {
    pub(super) master: Box<dyn portable_pty::MasterPty + Send>,
    pub(super) write_tx: mpsc::Sender<WriteRequest>,
    launch_preset: Option<String>,
    size: PtySize,
    resize_owner: Option<Uuid>,
    monitor_root: Option<MonitorRoot>,
    verified_stopped: bool,
    guard: Guard,
    written: Option<Arc<AtomicBool>>,
    pub(super) last_input: Option<Instant>,
}

impl PaneCommands {
    pub(super) fn new(
        master: Box<dyn portable_pty::MasterPty + Send>,
        write_tx: mpsc::Sender<WriteRequest>,
        launch_preset: Option<String>,
        size: PtySize,
        monitor_root: Option<MonitorRoot>,
    ) -> Self {
        Self {
            master,
            write_tx,
            launch_preset,
            size,
            resize_owner: None,
            monitor_root,
            verified_stopped: false,
            guard: Guard::default(),
            written: None,
            last_input: None,
        }
    }

    pub(super) fn retire_monitor_root(&self) {
        if let Some(root) = &self.monitor_root {
            root.retire();
        }
    }

    fn check_guard(
        &self,
        output: &PaneOutput,
        observed_exit: bool,
        expected: AgentState,
    ) -> Result<(), ProtoError> {
        if !pane_is_live(output.tracker.status(), observed_exit) {
            return Err(ProtoError::PaneNotFound(output.pane_id));
        }
        if self
            .written
            .as_ref()
            .is_some_and(|flag| !flag.load(Ordering::Acquire))
        {
            return Err(ProtoError::InvalidRequest(
                "The last terminal write is unconfirmed.".into(),
            ));
        }
        self.guard.check(
            output.detector.as_ref().map(AgentStateDetector::state),
            expected,
            output.tracker.program_status().map(|p| p.state),
            self.last_input,
            Instant::now(),
        )
    }

    fn queue_input(
        &mut self,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), ProtoError>>,
        track: bool,
    ) -> bool {
        let written = track.then(|| Arc::new(AtomicBool::new(false)));
        if let Err(err) = self.write_tx.try_send(WriteRequest {
            data,
            reply,
            written: written.clone(),
        }) {
            let (msg, request) = match err {
                mpsc::error::TrySendError::Full(req) => ("PTY input queue full", req),
                mpsc::error::TrySendError::Closed(req) => ("PTY writer closed", req),
            };
            let _ = request.reply.send(Err(ProtoError::IoError(msg.into())));
            return false;
        }
        self.written = written;
        true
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

    pub(super) async fn handle(
        &mut self,
        output: &mut PaneOutput,
        command: PaneCmd,
        process: &mut crate::supervisor::ProcessHandle,
        observed_exit: bool,
    ) -> Option<oneshot::Sender<bool>> {
        match command {
            PaneCmd::SendInput { data, reply } => {
                self.last_input = Some(Instant::now());
                let resolves = resolves_draft(&data);
                if self.queue_input(data, reply, resolves) {
                    self.guard.attended(resolves);
                }
            }
            PaneCmd::AgentTurn {
                turn,
                acknowledge,
                reply,
            } => {
                let _ = reply.send(self.guard.turn(turn, acknowledge));
            }
            PaneCmd::GuardedInput {
                turn,
                expected,
                text,
                keys,
                reply,
            } => {
                let data = self
                    .check_guard(output, observed_exit, expected)
                    .and_then(|()| {
                        prompt_bytes(
                            &text,
                            &keys,
                            output.tracker.engine().terminal_modes().bracketed_paste,
                            self.launch_preset.as_deref(),
                        )
                    });
                match data {
                    Err(error) => {
                        let _ = reply.send(Err(error));
                    }
                    Ok(data) => {
                        if self.queue_input(data, reply, true) {
                            self.guard.sent(turn, Instant::now());
                        }
                    }
                }
            }
            PaneCmd::Paste {
                data,
                submit,
                attended,
                reply,
            } => {
                if observed_exit {
                    let _ = reply.send(Err(ProtoError::PaneNotFound(output.pane_id)));
                    return None;
                }
                if !attended {
                    if submit {
                        let _ = reply.send(Err(ProtoError::InvalidRequest(
                            "Use guarded input to submit automatically.".into(),
                        )));
                        return None;
                    }
                    if let Err(error) = self.check_guard(output, observed_exit, AgentState::Idle) {
                        let _ = reply.send(Err(error));
                        return None;
                    }
                }
                if attended {
                    self.last_input = Some(Instant::now());
                }
                let mut data = if output.tracker.engine().terminal_modes().bracketed_paste {
                    wrap_bracketed_paste(&data)
                } else {
                    single_line_paste(&data)
                };
                if submit {
                    data.push(b'\r');
                }
                if self.queue_input(data, reply, submit) {
                    self.guard.attended(submit);
                }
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
            PaneCmd::Recovery {
                record,
                captured,
                reply,
            } => {
                let history = output
                    .last_output
                    .filter(|at| record && Some(*at) != captured)
                    .map(|at| {
                        let engine = output.tracker.engine();
                        let (rows, _) = engine.scrollback_page(0, super::MAX_SCROLLBACK_ROWS);
                        // Offset zero already includes the live viewport.
                        (at, crate::recovery::render(rows.into_iter()))
                    });
                let _ = reply.send(super::RecoveryUpdate {
                    cwd: output.tracker.cwd().filter(|_|local_authority(output.tracker.cwd_host())).cloned(),
                    status: Some(output.tracker.status()),
                    failed: matches!(output.tracker.status(), daedalus_proto::PaneStatus::Exited {code} if code != Some(0)),
                    history,
                });
            }
            PaneCmd::ExplainDetection { reply } => {
                let _ = reply.send(
                    output
                        .detector
                        .as_ref()
                        .map(|detector| detector.explanation()),
                );
            }
            PaneCmd::GetDetectionWindow { reply } => {
                let _ = reply.send(
                    output
                        .detector
                        .as_ref()
                        .map(|detector| detector.detection_window()),
                );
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
                let _ = reply.send(scrollback_at(
                    engine,
                    abs_row,
                    history_generation,
                    count,
                    self.size.rows,
                ));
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
            PaneCmd::SetPinned { pinned, reply } => {
                let result = if pane_is_live(output.tracker.status(), observed_exit) {
                    Ok(output.set_pinned(pinned))
                } else {
                    Err(ProtoError::PaneNotFound(output.pane_id))
                };
                let _ = reply.send(result);
            }
            PaneCmd::GetSummary { reply } => {
                let status = output.tracker.status();
                let agent_state = output.detector.as_ref().map(AgentStateDetector::state);
                let tab_activity = (output.role == PaneRole::Agent).then(|| {
                    PaneTabActivity::from_terminal(status, agent_state, output.tracker.activity())
                });
                let summary = PaneSummary {
                    id: output.pane_id,
                    workspace_id: output.owner.get().0,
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
                    assignment_id: None,
                    session_name: None,
                    default_shell_fallback: None,
                    pinned: output.pinned && !observed_exit,
                    agent_state,
                    program_status: output.program_status(),
                    tab_activity,
                };
                let _ = reply.send((summary, local_authority(output.tracker.cwd_host())));
            }
            PaneCmd::GetActivity { reply } => {
                let _ = reply.send(PaneActivity {
                    last_input: self.last_input,
                    last_output: output.last_output,
                    last_output_wall_ms: output.last_output_wall_ms,
                    agent_state: output.detector.as_ref().map(AgentStateDetector::state),
                    last_line: output.last_line(std::time::Instant::now()),
                });
            }
            PaneCmd::SetAgentState {
                state,
                require_live,
                reply,
            } => {
                let result =
                    if require_live && !pane_is_live(output.tracker.status(), observed_exit) {
                        Ok(None)
                    } else if let Some(detector) = output.detector.as_mut() {
                        let update =
                            detector.set_override(state, Instant::now(), Duration::from_secs(30));
                        output.publish_status(update);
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

fn scrollback_at(
    engine: &dyn VtEngine,
    abs_row: u64,
    history_generation: u64,
    count: usize,
    live_rows: u16,
) -> ScrollbackAt {
    let current_generation = engine.history_generation();
    let anchor_offset = if history_generation == current_generation && count > 0 {
        engine.history_offset_at(abs_row, 1)
    } else {
        None
    };
    let mut offset_from_bottom = anchor_offset.and_then(|anchor_offset| {
        let outside_live = anchor_offset >= usize::from(live_rows);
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
    ScrollbackAt {
        history_generation: current_generation,
        total_scrollback: engine.scrollback_len(),
        offset_from_bottom: page
            .map(|page| page.offset_from_bottom)
            .or(offset_from_bottom),
        rows,
        page,
    }
}

// A pasted newline, Ctrl+J or Alt+Enter can edit a draft without submitting it.
fn resolves_draft(data: &[u8]) -> bool {
    matches!(data, [3] | [13])
}

#[test]
fn automation_draft_requires_standalone_enter_or_cancel() {
    for input in [b"\x1b\r".as_slice(), b"a\nb", b"\n", b"a\rb", b"a\x03"] {
        assert!(!resolves_draft(input));
    }
    assert!(resolves_draft(b"\r"));
    assert!(resolves_draft(b"\x03"));
}
