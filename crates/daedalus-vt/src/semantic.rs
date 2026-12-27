use crate::text_util::{MAX_TRACE_BYTES, truncate_utf8_tail};
use crate::{SemanticEvent, VtEngine};
use daedalus_proto::{FailureTrace, PaneId, PaneStatus};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn soft_wrapped_command_text<C: AsRef<str>, I: IntoIterator<Item = C>>(
    rows: impl IntoIterator<Item = (bool, I)>,
    start_col: u16,
) -> String {
    let mut text = String::new();
    let mut skip = usize::from(start_col);
    'rows: for (wraps, cells) in rows {
        for cell in cells.into_iter().skip(skip) {
            text.push_str(cell.as_ref());
            if text.len() >= MAX_TRACE_BYTES {
                text.truncate(text.floor_char_boundary(MAX_TRACE_BYTES));
                break 'rows;
            }
        }
        if !wraps {
            break;
        }
        skip = 0;
    }
    text.truncate(text.trim_end().len());
    text
}

/// Collects newest rows first so a large trace retains only its useful tail.
pub(crate) fn failure_output_tail<C: AsRef<str>, I: IntoIterator<Item = C>>(
    rows: impl IntoIterator<Item = (bool, I)>,
) -> String {
    let mut parts = Vec::new();
    let mut len = 0;
    for (joins_next, cells) in rows {
        let mut text = String::new();
        for cell in cells {
            text.push_str(cell.as_ref());
        }
        if !joins_next || parts.is_empty() {
            text.truncate(text.trim_end().len());
        }
        if parts.is_empty() && text.is_empty() {
            continue;
        }
        let needs_break = !joins_next && !parts.is_empty();
        len += text.len() + usize::from(needs_break);
        parts.push((text, needs_break));
        if len >= MAX_TRACE_BYTES {
            break;
        }
    }

    let mut output = String::with_capacity(len);
    for (text, needs_break) in parts.into_iter().rev() {
        output.push_str(&text);
        if needs_break {
            output.push('\n');
        }
    }
    truncate_utf8_tail(output, MAX_TRACE_BYTES)
}

#[derive(Debug, Default)]
pub struct TrackedOutcome {
    /// Keep transitions in wire order even if a single read spans an entire turn.
    pub program_changes: Vec<daedalus_proto::ProgramStatus>,
    /// Offset just after the last OSC 133 command execution marker in this read.
    pub command_output_start: Option<usize>,
    pub terminal_replies: Vec<u8>,
    pub status_changed: Vec<(PaneStatus, Option<PathBuf>)>,
    pub command_finished: Vec<(Option<String>, i32, bool)>,
}

pub struct CommandTracker {
    programs: crate::program_status::Programs,
    activity: Option<daedalus_proto::types::TerminalActivity>,
    pane_id: PaneId,
    engine: Box<dyn VtEngine>,
    status: PaneStatus,
    cwd: Option<PathBuf>,
    cwd_host: String,
    last_exit_code: Option<i32>,
    last_failure_trace: Option<FailureTrace>,
    prompt_revision: u64,
    prompt_input_start: Option<(u64, u16)>,
    runner_enabled: bool,
    runner: Option<crate::runner::RunnerObserver>,
    active_command: Option<String>,
    command_start_abs_row: Option<u64>,
}

impl CommandTracker {
    pub fn new(pane_id: PaneId, engine: Box<dyn VtEngine>) -> Self {
        Self {
            programs: Default::default(),
            activity: None,
            pane_id,
            engine,
            status: PaneStatus::Starting,
            cwd: None,
            cwd_host: String::new(),
            last_exit_code: None,
            last_failure_trace: None,
            prompt_revision: 0,
            prompt_input_start: None,
            runner_enabled: false,
            runner: None,
            active_command: None,
            command_start_abs_row: None,
        }
    }

    /// An OSC 133 A/B pair and an unchanged, empty input region.
    pub fn empty_prompt(&self) -> Option<u64> {
        let (row, col) = self.prompt_input_start?;
        (self.prompt_revision != 0
            && !self.engine.terminal_modes().alternate_screen
            && self.status == PaneStatus::Idle
            && self.engine.current_abs_row() == row
            && self.engine.cursor().col == col
            && self.engine.command_text_from(row, col).is_empty())
        .then_some(self.prompt_revision)
    }

    pub fn prompt_revision(&self) -> u64 {
        self.prompt_revision
    }

    pub fn enable_runner(&mut self) {
        self.runner_enabled = true;
    }

    pub fn start_direct_command(&mut self) {
        self.programs.reset_records();
        self.status = PaneStatus::Busy;
        if self.runner_enabled {
            self.runner = Some(crate::runner::RunnerObserver::new());
        }
    }

    pub fn runner_insight(&self) -> Option<daedalus_proto::RunnerInsight> {
        self.runner.as_ref().map(|r| r.snapshot())
    }

    pub fn activity(&self) -> Option<&daedalus_proto::types::TerminalActivity> {
        self.activity.as_ref()
    }

    /// Includes completed reports temporarily covered by a higher-priority status.
    pub fn completion_revisions(&self) -> impl Iterator<Item = u64> + '_ {
        self.programs.completion_revisions()
    }

    pub fn program_status(&self) -> Option<daedalus_proto::ProgramStatus> {
        self.programs.status
    }

    pub fn feed(&mut self, bytes: &[u8]) -> TrackedOutcome {
        let mut outcome = TrackedOutcome::default();
        let mut start = 0;

        // Split right after potential OSC terminators (BEL, ST '\', or 8-bit ST)
        // so cursor() and current_abs_row() reflect the exact stream position
        // where each semantic event was emitted.
        for (i, &byte) in bytes.iter().enumerate() {
            if matches!(byte, 0x07 | 0x5c | 0x9c) {
                if let Some(r) = &mut self.runner {
                    r.feed(&bytes[start..=i]);
                }
                let previous = self.programs.status;
                self.programs
                    .feed(&bytes[start..=i], &mut outcome.terminal_replies);
                if let Some(status) = self.programs.status
                    && Some(status) != previous
                {
                    outcome.program_changes.push(status);
                }
                let events = self.engine.feed(&bytes[start..=i]);
                if events
                    .iter()
                    .any(|e| matches!(e, SemanticEvent::CommandExecuted))
                {
                    outcome.command_output_start = Some(i + 1);
                }
                self.process_events(events, &mut outcome);
                start = i + 1;
            }
        }

        if start < bytes.len() {
            if let Some(r) = &mut self.runner {
                r.feed(&bytes[start..]);
            }
            self.programs
                .feed(&bytes[start..], &mut outcome.terminal_replies);
            let events = self.engine.feed(&bytes[start..]);
            self.process_events(events, &mut outcome);
        }

        outcome
    }

    fn process_events(&mut self, events: Vec<SemanticEvent>, outcome: &mut TrackedOutcome) {
        for event in events {
            match event {
                SemanticEvent::Title(title) => {
                    self.activity.get_or_insert_with(Default::default).title = title
                }
                SemanticEvent::Attention => {
                    let activity = self.activity.get_or_insert_with(Default::default);
                    activity.attention_seq = activity.attention_seq.saturating_add(1);
                }
                SemanticEvent::TerminalReply(bytes) => outcome.terminal_replies.extend(bytes),
                SemanticEvent::CwdChanged { host, path } => {
                    self.cwd_host = host;
                    self.cwd = Some(path);
                    outcome.status_changed.push((self.status, self.cwd.clone()));
                }
                SemanticEvent::PromptStart => {
                    self.prompt_revision = self.prompt_revision.saturating_add(1);
                    self.prompt_input_start = None;
                    self.programs.end_command();
                    if !matches!(self.status, PaneStatus::Exited { .. }) {
                        self.status = PaneStatus::Idle;
                        outcome.status_changed.push((self.status, self.cwd.clone()));
                    }
                }
                SemanticEvent::CommandInputStart => {
                    let cursor = self.engine.cursor();
                    self.prompt_input_start = Some((self.engine.current_abs_row(), cursor.col));
                }
                SemanticEvent::CommandExecuted => {
                    self.start_direct_command();
                    if let Some((row, col)) = self.prompt_input_start.take() {
                        let cmd = self.engine.command_text_from(row, col);
                        self.active_command = if cmd.is_empty() { None } else { Some(cmd) };
                    }
                    self.command_start_abs_row = Some(self.engine.current_abs_row());
                    outcome.status_changed.push((self.status, self.cwd.clone()));
                }
                SemanticEvent::CommandFinished { exit_code } => {
                    self.prompt_input_start = None;
                    if let Some(r) = &mut self.runner {
                        r.finish(Some(exit_code));
                    }
                    self.last_exit_code = Some(exit_code);
                    let end_row = self.engine.current_abs_row();
                    let command = self.active_command.take();
                    let start_row = self.command_start_abs_row.take().unwrap_or(end_row);
                    let has_failure_trace = if exit_code != 0 {
                        let output = self.engine.failure_output(start_row, end_row);
                        let captured_at_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        self.last_failure_trace = Some(FailureTrace {
                            pane_id: self.pane_id,
                            command: command.clone(),
                            exit_code,
                            cwd: self.cwd.clone(),
                            output,
                            captured_at_ms,
                            git_branch: None,
                            git_diff_stat: None,
                            runner_assignment: None,
                        });
                        true
                    } else {
                        // A passing run supersedes the previous failure.
                        self.last_failure_trace = None;
                        false
                    };
                    outcome
                        .command_finished
                        .push((command, exit_code, has_failure_trace));
                }
            }
        }
    }

    pub fn mark_exited(&mut self, code: Option<i32>) {
        if let Some(r) = &mut self.runner {
            r.finish(code);
        }
        self.programs.end_command();
        self.status = PaneStatus::Exited { code };
    }

    pub fn status(&self) -> PaneStatus {
        self.status
    }

    /// The OSC 7 authority belongs to the same report as `cwd`. An empty
    /// authority denotes a local file URI.
    pub fn cwd_host(&self) -> &str {
        &self.cwd_host
    }

    pub fn cwd(&self) -> Option<&PathBuf> {
        self.cwd.as_ref()
    }

    pub fn last_exit_code(&self) -> Option<i32> {
        self.last_exit_code
    }

    pub fn last_failure_trace(&self) -> Option<&FailureTrace> {
        self.last_failure_trace.as_ref()
    }

    pub fn engine(&self) -> &dyn VtEngine {
        self.engine.as_ref()
    }

    pub fn engine_mut(&mut self) -> &mut dyn VtEngine {
        self.engine.as_mut()
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn shell_agent_alias_requires_empty_primary_prompt_and_fresh_markers() {
        let mut tracker =
            CommandTracker::new(PaneId::new(), crate::create_vt_engine(Default::default()));
        tracker.feed(b"fake> \x1b]133;B\x07");
        assert_eq!(tracker.empty_prompt(), None);
        tracker.feed(b"\r\n\x1b]133;A\x07ready> \x1b]133;B\x07");
        assert_eq!(tracker.empty_prompt(), Some(1));
        tracker.feed(b"draft\x1b[5D");
        assert_eq!(tracker.empty_prompt(), None);
        tracker.feed(b"\r\n\x1b]133;A\x07");
        assert_eq!(tracker.empty_prompt(), None);
        tracker.feed(b"\x1b]133;B\x07");
        assert_eq!(tracker.empty_prompt(), Some(2));
        tracker.feed(b"\x1b]133;C\x07");
        assert_eq!(tracker.empty_prompt(), None);
    }

    #[test]
    fn split_terminal_activity_sequences_keep_titles_and_attention_independent() {
        let mut tracker =
            CommandTracker::new(PaneId::new(), crate::create_vt_engine(Default::default()));
        for byte in "\x1b]0;✳ Claude Code\x07\x1b]2;⠋ task;part\x1b\\".as_bytes() {
            tracker.feed(&[*byte]);
        }
        let current = tracker.activity().unwrap();
        assert_eq!(current.title, "⠋ task;part");
        assert_eq!(current.attention_seq, 0);
        tracker.feed(b"\x07\x1b]9;attention\x07\x1b]777;notify;title;body\x07");
        assert_eq!(tracker.activity().unwrap().attention_seq, 3);
        tracker.feed(b"\x1b]9;4;1;62\x07");
        assert_eq!(tracker.activity().unwrap().attention_seq, 3);
        let title = format!("\x1b]2;{}\x07", "ä".repeat(500));
        tracker.feed(title.as_bytes());
        assert_eq!(tracker.activity().unwrap().title.len(), 256);
        tracker.feed(b"\x1b]2;\x07");
        assert_eq!(tracker.activity().unwrap().title, "");
    }
}
