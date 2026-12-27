mod provider;
mod rules;
mod signed;

use daedalus_proto::AgentState;
use provider::Provider;
pub use rules::{fetch_rules, reload_rules};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Explain detection without echoing launch arguments or executing the provider.
pub fn explain_provider(argv: &[String]) -> String {
    let prompts = rules::ACTIVE.snapshot().resolve(argv).map_or_else(
        || "Generic prompts (no matching rule)".into(),
        |rule| rule.explanation(),
    );
    let role = daedalus_proto::PaneRole::Agent;
    let recovery = if crate::recovery::Session::recognize(role, Some(argv)).is_some() {
        "explicit session ID"
    } else if session_provider(role, Some(argv)).is_some() {
        "requires a SessionStart report"
    } else {
        "fresh shell only"
    };
    let hooks = match argv.first() {
        Some(program)
            if daedalus_proto::provider_support(program).is_some_and(|s| s.managed_hooks) =>
        {
            "SessionStart (POSIX and Windows)"
        }
        Some(program)
            if program.contains(['/', '\\'])
                && program
                    .rsplit(['/', '\\'])
                    .next()
                    .and_then(daedalus_proto::provider_support)
                    .is_some_and(|s| s.managed_hooks) =>
        {
            "requires executable verification against the launch environment"
        }
        _ => "none",
    };
    format!(
        "{prompts}. Managed hooks: {hooks}. Agent recovery requires confirmation. Source: {recovery}."
    )
}

#[test]
fn provider_hook_roundtrip_detects_direct_commands_without_granting_session_access() {
    for name in daedalus_proto::diagnostic_executables() {
        for command in [
            format!("/usr/local/bin/{name}"),
            format!(r"C:\tools\{name}.exe"),
        ] {
            let argv = [command];
            let provider = Provider::bundled(&argv).unwrap();
            assert!(
                provider
                    .evidence()
                    .starts_with(&format!("provider={name} "))
            );
            assert!(provider.explanation().contains("shared prompt"));
            assert!(session_provider(daedalus_proto::PaneRole::Agent, Some(&argv)).is_none());
        }
    }
}

#[test]
fn provider_hook_roundtrip_restricts_credentials_to_direct_launches() {
    use daedalus_proto::PaneRole;
    for program in ["agent", "codex-wrapper", "codex.cmd", "sh"] {
        let argv = [program.to_string(), "codex".into()];
        assert_eq!(
            session_provider(PaneRole::Agent, Some(&argv)),
            None,
            "{program}"
        );
    }
    for wrapper in ["codex.cmd", "./codex.cmd", r"C:\other\claude.cmd"] {
        assert!(explain_provider(&[wrapper.into()]).contains("Managed hooks: none"));
    }
    for program in ["/other/codex", "./claude", r"C:\other\claude.exe"] {
        let argv = [program.to_string()];
        assert!(Provider::bundled(&argv).is_some());
        assert!(explain_provider(&argv).contains("executable verification"));
    }
    for program in ["codex", "claude"] {
        let argv = [program.to_string()];
        assert_eq!(
            session_provider(PaneRole::Agent, Some(&argv)),
            Some(program)
        );
        assert_eq!(session_provider(PaneRole::Runner, Some(&argv)), None);
    }
}

/// Identify a candidate reporter. The launch must also verify the executable and scope.
/// Never infer the provider or session from rendered text or prompt rules.
pub(crate) fn session_provider(
    role: daedalus_proto::PaneRole,
    argv: Option<&[String]>,
) -> Option<&'static str> {
    if role != daedalus_proto::PaneRole::Agent {
        return None;
    }
    let (program, args) = argv?.split_first()?;
    match crate::recovery::session_program(program, args)? {
        "codex" => Some("codex"),
        "claude" => Some("claude"),
        _ => None,
    }
}

#[test]
fn resume_provider_identity_rejects_scope_overrides_for_ids_and_reports() {
    use crate::recovery::Session;
    use daedalus_proto::PaneRole;

    let role = PaneRole::Agent;
    let id = uuid::Uuid::new_v4().to_string();
    for (program, selector, options) in [
        (
            "codex.exe",
            "resume",
            &[
                "--profile=other",
                "-pother",
                "-C/tmp",
                "--cd",
                "-c",
                "--config",
                "--remote",
                "--account",
            ][..],
        ),
        (
            "/bin/claude",
            "--resume",
            &[
                "--settings=other",
                "--setting-sources",
                "--worktree",
                "-wbranch",
                "--cwd",
                "--remote",
                "--cloud",
                "--teleport",
                "--account",
            ][..],
        ),
    ] {
        for option in options {
            let mut argv = vec![program.to_owned(), option.to_string(), "other".into()];
            assert!(session_provider(role, Some(&argv)).is_none(), "{option}");
            argv.splice(1..1, [selector.to_owned(), id.clone()]);
            assert!(Session::recognize(role, Some(&argv)).is_none(), "{option}");
            assert!(session_provider(role, Some(&argv)).is_none(), "{option}");
            assert!(explain_provider(&argv).contains("fresh shell only"));
        }
    }
    for (program, option) in [
        ("codex", "--model"),
        ("claude", "-p"),
        ("claude", "-c"),
        ("claude", "--remote-control"),
    ] {
        let argv = [
            program.to_owned(),
            option.into(),
            "--".into(),
            "--profile".into(),
        ];
        assert_eq!(session_provider(role, Some(&argv)), Some(program));
    }
}

const MAX_TAIL_BYTES: usize = 2048;
const APPROVAL_WINDOW_BYTES: usize = 384;
const APPROVAL_WINDOW_LINES: usize = 4;
const QUIET_IDLE_DURATION: Duration = Duration::from_millis(1500);
/// Longest unterminated escape sequence carried over between reads. A longer
/// string escape (OSC/DCS/SOS/PM/APC) keeps only its opener, so its body is
/// still skipped up to BEL or `ESC \`; any other longer sequence is dropped.
const MAX_PENDING_ESCAPE_BYTES: usize = 4096;

const INPUT_PROMPT_PATTERNS: &[&str] = &[
    "(y/n)",
    "[y/n]",
    "[y/n/a]",
    "allow?",
    "approve",
    "do you want to proceed",
    "run this command",
    "confirm?",
    "press enter to continue",
    "allow once",
    "permission?",
    "permission required",
    "grant permission",
    "submit answers",
    "answer the questions to continue",
    "waiting for your answer",
    "waiting for your input",
];

const SPINNER_GLYPHS: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const THINKING_MARKERS: &[&str] = &["thinking", "working", "analyzing", "generating"];

/// Strips ANSI CSI (`ESC [ ... <final>`), OSC/DCS/PM/APC (`ESC ] ... BEL/ST`),
/// and other 7-bit ESC sequences from raw PTY output while preserving UTF-8 text.
#[cfg(test)]
pub fn strip_ansi_csi_osc(bytes: &[u8]) -> String {
    let (out, _) = strip_escapes(bytes);
    String::from_utf8_lossy(&out).into_owned()
}

/// Strips ANSI CSI (`ESC [ ... <final>`), OSC/DCS/PM/APC (`ESC ] ... BEL/ST`) and
/// other 7-bit ESC sequences from raw PTY output, and also returns where an
/// unterminated trailing escape sequence starts (`bytes.len()` when there is none),
/// so a caller reading in chunks can carry it over to the next read.
fn strip_escapes(bytes: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            let escape_start = i;
            i += 1;
            if i >= bytes.len() {
                return (out, escape_start);
            }
            match bytes[i] {
                // CSI: ESC [ ... <0x40..=0x7E>
                b'[' => {
                    i += 1;
                    let mut terminated = false;
                    while i < bytes.len() {
                        let b = bytes[i];
                        i += 1;
                        if (0x40..=0x7e).contains(&b) {
                            terminated = true;
                            break;
                        }
                    }
                    if !terminated {
                        return (out, escape_start);
                    }
                }
                // OSC and string-terminated controls: ESC ] / P / X / ^ / _ ... (BEL or ESC \)
                b']' | b'P' | b'X' | b'^' | b'_' => {
                    i += 1;
                    let mut terminated = false;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            terminated = true;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            terminated = true;
                            break;
                        }
                        i += 1;
                    }
                    if !terminated {
                        return (out, escape_start);
                    }
                }
                // Charset designation / 3-byte ESC sequences
                b'(' | b')' | b'*' | b'+' | b'#' => {
                    if i + 2 > bytes.len() {
                        return (out, escape_start);
                    }
                    i += 2;
                }
                // Other 2-byte ESC sequences
                _ => {
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    (out, bytes.len())
}

fn contains_spinner_or_thinking(text: &str) -> bool {
    if text.chars().any(|c| SPINNER_GLYPHS.contains(&c)) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    THINKING_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn recent_tail_window(tail: &str) -> &str {
    let mut start = tail.len().saturating_sub(APPROVAL_WINDOW_BYTES);
    while start < tail.len() && !tail.is_char_boundary(start) {
        start += 1;
    }
    let slice = &tail[start..];
    let mut newline_count = 0;
    for (idx, ch) in slice.char_indices().rev() {
        if ch == '\n' {
            newline_count += 1;
            if newline_count >= APPROVAL_WINDOW_LINES {
                return &slice[idx + 1..];
            }
        }
    }
    slice
}

/// Replay a saved screen through the live PTY detector without executing the command.
pub fn explain_screen(argv: &[String], bytes: &[u8]) -> String {
    let now = Instant::now();
    let mut detector = AgentStateDetector::with_now(now);
    detector.configure(argv);
    detector.observe_output(bytes, now);
    detector.explanation()
}

#[derive(Clone)]
struct Binding {
    store: Arc<rules::Store>,
    snapshot: Arc<rules::Rules>,
    argv: Arc<[String]>,
}

impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Binding")
    }
}

fn push_bounded(tail: &mut String, chunk: &str) {
    if chunk.len() >= MAX_TAIL_BYTES {
        tail.clear();
        tail.push_str(&chunk[chunk.ceil_char_boundary(chunk.len() - MAX_TAIL_BYTES)..]);
    } else {
        let cut = (tail.len() + chunk.len()).saturating_sub(MAX_TAIL_BYTES);
        tail.drain(..tail.ceil_char_boundary(cut));
        tail.push_str(chunk);
    }
}

/// Pure, debounced state machine detecting [`AgentState`] for a `PaneRole::Agent` PTY stream.
#[derive(Debug, Clone)]
pub struct AgentStateDetector {
    provider: Option<Provider>,
    binding: Option<Binding>,
    // Retain a bounded, escape-free window to replay changed ignore rules.
    unfiltered: String,
    state: AgentState,
    tail: String,
    /// Unterminated escape sequence from the end of the previous read.
    pending_escape: Vec<u8>,
    pending_utf8: Vec<u8>,
    reclassify: bool,
    last_output: Instant,
    override_state: Option<(AgentState, Instant)>,
}

impl Default for AgentStateDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentStateDetector {
    /// Creates a new detector starting in [`AgentState::Idle`].
    pub fn new() -> Self {
        Self::with_now(Instant::now())
    }

    /// Creates a new detector with an explicit initial timestamp (useful for deterministic tests).
    pub fn with_now(now: Instant) -> Self {
        Self {
            provider: None,
            binding: None,
            unfiltered: String::new(),
            state: AgentState::Idle,
            tail: String::new(),
            pending_escape: Vec::new(),
            pending_utf8: Vec::new(),
            reclassify: false,
            last_output: now,
            override_state: None,
        }
    }

    pub(crate) fn configure(&mut self, argv: &[String]) {
        self.bind(argv, rules::ACTIVE.clone());
    }

    fn bind(&mut self, argv: &[String], store: Arc<rules::Store>) {
        let snapshot = store.snapshot();
        self.provider = snapshot.resolve(argv);
        self.binding = Some(Binding {
            store,
            snapshot,
            argv: argv.into(),
        });
    }

    fn refresh(&mut self, now: Instant) {
        let Some(binding) = &mut self.binding else {
            return;
        };
        let snapshot = binding.store.snapshot();
        if !Arc::ptr_eq(&snapshot, &binding.snapshot) {
            let mut provider = snapshot.resolve(&binding.argv);
            binding.snapshot = snapshot;
            if self.provider.as_ref().map(|p| p.source) != provider.as_ref().map(|p| p.source) {
                let preserved = match (&mut provider, &self.provider) {
                    (Some(next), Some(old)) => next.inherit_filter(old),
                    _ => false,
                };
                if !preserved {
                    self.tail.clear();
                    self.tail = match &mut provider {
                        Some(rule) => rule.filter(&mut self.tail, self.unfiltered.clone()),
                        None => self.unfiltered.clone(),
                    };
                }
                self.provider = provider;
                self.reclassify = true;
            }
        }
        // Reloaded filters apply immediately. An explicit override postpones
        // the resulting state transition until its TTL expires.
        if !self.reclassify || self.override_state.is_some_and(|(_, expiry)| now < expiry) {
            return;
        }
        self.reclassify = false;
        // Output can first arrive after the reload but before override expiry.
        if self.unfiltered.is_empty() {
            return;
        }
        if self.contains_input_prompt(recent_tail_window(&self.tail)) {
            self.state = AgentState::WaitingForApproval;
        } else if self.state == AgentState::WaitingForApproval {
            self.state = if now.saturating_duration_since(self.last_output) >= QUIET_IDLE_DURATION {
                AgentState::Idle
            } else {
                AgentState::Thinking
            };
        }
    }

    /// Byte offsets refer to the filtered prompt window. Never return command
    /// arguments, configured patterns, or terminal content.
    pub fn explanation(&self) -> String {
        let mut view = self.clone();
        let now = Instant::now();
        view.refresh(now);
        let window = recent_tail_window(&view.tail);
        let region = view.prompt_region(window).map_or_else(
            || "none".into(),
            |(start, end)| format!("tail[{start}..{end}]"),
        );
        let (source, fallback) = match &view.provider {
            Some(rule) => (rule.evidence(), rule.fallback()),
            None => (
                format!(
                    "provider=generic source=bundled version={}",
                    env!("CARGO_PKG_VERSION")
                ),
                "no matching provider",
            ),
        };
        let reason = if view.override_state.is_some_and(|(_, expiry)| now < expiry) {
            "explicit override"
        } else if region == "none" {
            "no matching prompt"
        } else {
            "prompt matched"
        };
        format!(
            "{source} region={region} state={:?} reason={reason} fallback={fallback}",
            view.state
        )
    }

    pub(crate) fn overridden(&self) -> bool {
        self.override_state.is_some()
    }

    fn contains_input_prompt(&self, text: &str) -> bool {
        self.prompt_region(text).is_some()
    }

    fn prompt_region(&self, text: &str) -> Option<(usize, usize)> {
        let lower = text.to_ascii_lowercase();
        let locate = |pattern: &str| {
            lower
                .find(pattern)
                .map(|start| (start, start + pattern.len()))
        };
        match &self.provider {
            Some(rule) => rule.patterns().find_map(locate),
            None => INPUT_PROMPT_PATTERNS.iter().copied().find_map(locate),
        }
    }

    /// Returns the current detected or overridden [`AgentState`].
    pub fn state(&self) -> AgentState {
        self.state
    }

    fn transition(&mut self, next: AgentState) -> Option<AgentState> {
        if self.state != next {
            self.state = next;
            Some(next)
        } else {
            None
        }
    }

    /// Strips escapes from one read, joining it to an escape sequence left
    /// unterminated by the previous read and holding back one left by this read.
    fn strip_chunk(&mut self, bytes: &[u8]) -> String {
        let mut input = std::mem::take(&mut self.pending_utf8);
        input.append(&mut self.pending_escape);
        input.extend_from_slice(bytes);
        let (out, incomplete_at) = strip_escapes(&input);
        let incomplete = &input[incomplete_at..];
        if incomplete.len() <= MAX_PENDING_ESCAPE_BYTES {
            self.pending_escape = incomplete.to_vec();
        } else if let [0x1b, opener @ (b']' | b'P' | b'X' | b'^' | b'_'), .., last] = incomplete {
            // Forget the body but not that a string is open: the rest of it
            // must not be read as text. A trailing ESC may start its `ESC \`.
            self.pending_escape = vec![0x1b, *opener];
            if *last == 0x1b {
                self.pending_escape.push(0x1b);
            }
        }
        // A PTY read can end inside a scalar. Defer only a potentially valid
        // suffix (at most three bytes), replacing malformed sequences as usual.
        let end = (out.len().saturating_sub(3)..out.len())
            .find(|&i| {
                out[i] >= 0xc2
                    && std::str::from_utf8(&out[i..])
                        .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
            })
            .unwrap_or(out.len());
        self.pending_utf8.extend_from_slice(&out[end..]);
        String::from_utf8_lossy(&out[..end]).into_owned()
    }

    /// Expose only the provider-filtered prompt window, never pending escape data.
    pub(crate) fn detection_window(&self) -> String {
        recent_tail_window(&self.tail)
            .chars()
            .filter(|&ch| ch == '\n' || !ch.is_control())
            .collect()
    }

    /// Observes raw PTY output bytes at `now`, returning `Some(new_state)` only on transitions.
    pub fn observe_output(&mut self, bytes: &[u8], now: Instant) -> Option<AgentState> {
        let before = self.state;
        self.refresh(now);
        self.process_output(bytes, now);
        (before != self.state).then_some(self.state)
    }

    fn process_output(&mut self, bytes: &[u8], now: Instant) {
        let clean = self.strip_chunk(bytes);
        if clean.is_empty() {
            return;
        }

        self.last_output = now;

        let clean_has_substantive = clean.chars().any(|c| !c.is_whitespace());
        let chunk_len = clean.len();
        if self.binding.is_some() {
            push_bounded(&mut self.unfiltered, &clean);
        }
        let clean = match self.provider.as_mut() {
            Some(provider) => provider.filter(&mut self.tail, clean),
            None => clean,
        };
        let clean_has_prompt = self.contains_input_prompt(&clean);
        let clean_has_active_marker = contains_spinner_or_thinking(&clean);

        // Once the agent resumes spinning/thinking after a prompt, clear the old
        // tail window so the previous prompt does not keep re-triggering WaitingForApproval.
        if self.state == AgentState::WaitingForApproval
            && clean_has_active_marker
            && !clean_has_prompt
        {
            self.tail.clear();
            let previous = self.unfiltered.len().saturating_sub(chunk_len);
            self.unfiltered.drain(..previous);
        }
        push_bounded(&mut self.tail, &clean);

        if let Some((_, expires_at)) = self.override_state {
            if now < expires_at {
                return;
            }
            self.override_state = None;
        }

        let window = recent_tail_window(&self.tail);
        let next_state = if self.contains_input_prompt(window) {
            AgentState::WaitingForApproval
        } else if clean_has_active_marker || clean_has_substantive {
            AgentState::Thinking
        } else {
            return;
        };

        self.state = next_state;
    }

    /// Advances quiet-time and override expiration checks at `now`.
    pub fn observe_tick(&mut self, now: Instant) -> Option<AgentState> {
        let before = self.state;
        self.refresh(now);
        if let Some((_, expires_at)) = self.override_state {
            if now < expires_at {
                return None;
            }
            self.override_state = None;
        }

        if self.state == AgentState::Thinking
            && now.saturating_duration_since(self.last_output) >= QUIET_IDLE_DURATION
        {
            self.state = AgentState::Idle;
        }
        (before != self.state).then_some(self.state)
    }

    /// Updates state on agent process exit (`0` -> `Idle`, non-zero -> `Error`).
    pub fn observe_exit(&mut self, exit_code: Option<i32>) -> Option<AgentState> {
        self.override_state = None;
        self.unfiltered.clear();
        self.tail.clear();
        self.pending_utf8.clear();
        self.pending_escape.clear();
        self.reclassify = false;
        let next = match exit_code {
            Some(0) | None => AgentState::Idle,
            Some(_) => AgentState::Error,
        };
        self.transition(next)
    }

    /// Applies an explicit state override for `ttl`, returning `Some(state)` if it caused a transition.
    pub fn set_override(
        &mut self,
        state: AgentState,
        now: Instant,
        ttl: Duration,
    ) -> Option<AgentState> {
        let expires_at = now.checked_add(ttl).unwrap_or(now);
        self.override_state = Some((state, expires_at));
        if state != AgentState::WaitingForApproval {
            self.tail.clear();
            self.unfiltered.clear();
        }
        self.transition(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detector_rule_version_split_utf8_matches_saved_bytes() {
        let bytes = "éAllow?".as_bytes();
        let now = Instant::now();
        let mut live = AgentStateDetector::new();
        live.observe_output(&bytes[..1], now);
        live.observe_output(&bytes[1..], now);
        assert_eq!(live.explanation(), explain_screen(&[], bytes));
        assert!(live.explanation().contains("region=tail[2..8]"));

        let bytes = "🦀確認é?".as_bytes();
        let mut saved = AgentStateDetector::new();
        saved.provider = Provider::select(
            "[[provider]]\ncommand=['demo']\nprompts=['確認é?']",
            &["demo".into()],
        )
        .unwrap();
        let mut live = saved.clone();
        saved.observe_output(bytes, now);
        for byte in bytes.chunks(1) {
            live.observe_output(byte, now);
        }
        assert_eq!(live.state(), AgentState::WaitingForApproval);
        assert_eq!(live.explanation(), saved.explanation());
    }

    #[test]
    fn strips_ansi_csi_osc_and_preserves_utf8_spinners() {
        let raw = b"\x1b]0;agent title\x07\x1b[38;5;214m\xe2\xa0\x8b Thinking...\x1b[0m\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\";
        assert_eq!(strip_ansi_csi_osc(raw), "⠋ Thinking...link");
    }

    #[test]
    fn transitions_thinking_to_idle_after_quiet_tick() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);
        assert_eq!(det.state(), AgentState::Idle);

        // Whitespace / empty ANSI alone keeps Idle
        assert_eq!(det.observe_output(b"\x1b[2K\r\n", t0), None);
        assert_eq!(det.state(), AgentState::Idle);

        // Spinner or streaming output transitions Idle -> Thinking
        assert_eq!(
            det.observe_output("⠋ Analyzing codebase...".as_bytes(), t0),
            Some(AgentState::Thinking)
        );
        // Repeated output while already Thinking emits no duplicate transition
        assert_eq!(
            det.observe_output(b"more tokens streaming", t0 + Duration::from_millis(500)),
            None
        );

        // Quiet for < 1.5s stays Thinking
        assert_eq!(det.observe_tick(t0 + Duration::from_millis(1999)), None);
        assert_eq!(det.state(), AgentState::Thinking);

        // Quiet >= 1.5s transitions Thinking -> Idle
        assert_eq!(
            det.observe_tick(t0 + Duration::from_millis(2000)),
            Some(AgentState::Idle)
        );
        assert_eq!(det.state(), AgentState::Idle);
    }

    #[test]
    fn detects_approval_prompts_across_chunks_and_does_not_idle_on_tick() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);

        // Split prompt across two chunks
        assert_eq!(
            det.observe_output(b"Do you want ", t0),
            Some(AgentState::Thinking)
        );
        assert_eq!(
            det.observe_output(b"to proceed? [Y/n]", t0 + Duration::from_millis(50)),
            Some(AgentState::WaitingForApproval)
        );

        // WaitingForApproval does NOT time out to Idle on quiet tick
        assert_eq!(det.observe_tick(t0 + Duration::from_secs(10)), None);
        assert_eq!(det.state(), AgentState::WaitingForApproval);

        // Resuming spinner transitions back to Thinking
        assert_eq!(
            det.observe_output("⠙ Working...".as_bytes(), t0 + Duration::from_secs(11)),
            Some(AgentState::Thinking)
        );
    }

    #[test]
    fn detects_all_configured_approval_phrases_case_insensitively() {
        let t0 = Instant::now();
        for phrase in [
            "Continue (y/n)",
            "Apply patch [y/n]",
            "Run tool [y/n/a]",
            "Allow? yes/no",
            "Please APPROVE this edit",
            "Do you want to proceed?",
            "Run this command?",
            "Confirm? [enter]",
            "Press Enter to continue",
            "Allow once for this session",
            "Answer the questions to continue.",
        ] {
            let mut det = AgentStateDetector::with_now(t0);
            assert_eq!(
                det.observe_output(phrase.as_bytes(), t0),
                Some(AgentState::WaitingForApproval),
                "expected WaitingForApproval for phrase: {phrase}"
            );
        }
    }

    #[test]
    fn exit_transitions_to_error_on_nonzero_and_idle_on_zero() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);
        det.observe_output(b"working...", t0);

        assert_eq!(det.observe_exit(Some(1)), Some(AgentState::Error));
        assert_eq!(det.observe_exit(Some(1)), None);
        assert_eq!(det.observe_exit(Some(0)), Some(AgentState::Idle));
        assert_eq!(det.observe_exit(Some(0)), None);
    }

    #[test]
    fn interactive_question_waits_for_a_reply_and_clears_when_work_resumes() {
        let now = Instant::now();
        let mut detector = AgentStateDetector::with_now(now);
        assert_eq!(
            detector.observe_output(b"Which setting fits best?", now),
            Some(AgentState::Thinking)
        );
        assert_eq!(detector.observe_output(b"\nSubmit ans", now), None);
        assert_eq!(
            detector.observe_output(b"wers", now),
            Some(AgentState::WaitingForApproval)
        );
        assert_eq!(detector.observe_tick(now + Duration::from_secs(10)), None);
        assert_eq!(
            detector.observe_output("⠙ Working".as_bytes(), now + Duration::from_secs(11)),
            Some(AgentState::Thinking)
        );
    }

    #[test]
    fn explicit_override_takes_precedence_until_expiry() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);

        assert_eq!(
            det.set_override(AgentState::WaitingForApproval, t0, Duration::from_secs(30)),
            Some(AgentState::WaitingForApproval)
        );
        // Same override again emits no transition
        assert_eq!(
            det.set_override(AgentState::WaitingForApproval, t0, Duration::from_secs(30)),
            None
        );

        // Heuristic output while override is active must not overwrite the override
        assert_eq!(
            det.observe_output(b"analyzing files...", t0 + Duration::from_secs(1)),
            None
        );
        assert_eq!(det.state(), AgentState::WaitingForApproval);

        // Tick before expiry keeps override
        assert_eq!(det.observe_tick(t0 + Duration::from_secs(29)), None);
        assert_eq!(det.state(), AgentState::WaitingForApproval);

        // After TTL expires, heuristics resume on next output
        assert_eq!(
            det.observe_output(b"analyzing files...", t0 + Duration::from_secs(31)),
            Some(AgentState::Thinking)
        );
        assert_eq!(det.state(), AgentState::Thinking);
    }

    #[test]
    fn tail_buffer_stays_bounded_and_utf8_safe() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);
        let chunk = "⠋".repeat(1500); // 4500 bytes (> MAX_TAIL_BYTES)
        det.observe_output(chunk.as_bytes(), t0);
        assert!(det.tail.len() <= MAX_TAIL_BYTES);
        assert!(std::str::from_utf8(det.tail.as_bytes()).is_ok());
    }

    #[test]
    fn escape_sequences_split_across_reads_do_not_leak_into_text() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);

        // A CSI split after its parameters.
        assert_eq!(det.observe_output(b"\x1b[38;5", t0), None);
        assert_eq!(det.observe_output(b";214m\r\n", t0), None);
        // A CSI split right after ESC.
        assert_eq!(det.observe_output(b"\x1b", t0), None);
        assert_eq!(det.observe_output(b"[2K\r\n", t0), None);
        // An OSC title split mid-text, then its terminator split from ESC.
        assert_eq!(det.observe_output(b"\x1b]0;agent ti", t0), None);
        assert_eq!(det.observe_output(b"tle text\x1b", t0), None);
        assert_eq!(det.observe_output(b"\\\r\n", t0), None);

        assert_eq!(det.state(), AgentState::Idle);
        assert!(!det.tail.contains("title"), "tail: {:?}", det.tail);
        assert!(!det.tail.contains("214m"), "tail: {:?}", det.tail);
        assert!(!det.tail.contains("2K"), "tail: {:?}", det.tail);

        // Text after the completed sequences is still seen.
        assert_eq!(
            det.observe_output(b"real output", t0),
            Some(AgentState::Thinking)
        );
    }

    #[test]
    fn oversized_string_escapes_are_skipped_until_their_terminator() {
        let t0 = Instant::now();
        let mut det = AgentStateDetector::with_now(t0);
        // A 10 KB OSC 52 clipboard write, read in 4 KiB chunks.
        let mut osc = b"\x1b]52;c;".to_vec();
        osc.extend(std::iter::repeat_n(b'A', 10 * 1024));
        osc.extend_from_slice(b"\x1b\\");
        for chunk in osc.chunks(4096) {
            assert_eq!(det.observe_output(chunk, t0), None);
        }
        assert!(det.tail.is_empty(), "tail: {:?}", det.tail);
        assert_eq!(det.state(), AgentState::Idle);

        // A terminator split from its ESC also ends the skipped string.
        let mut split = b"\x1b]52;c;".to_vec();
        split.extend(std::iter::repeat_n(b'B', 8 * 1024));
        split.push(0x1b);
        assert_eq!(det.observe_output(&split, t0), None);
        assert_eq!(det.observe_output(b"\\", t0), None);
        assert!(det.tail.is_empty(), "tail: {:?}", det.tail);

        assert_eq!(
            det.observe_output(b"Allow this command? (y/n)", t0),
            Some(AgentState::WaitingForApproval)
        );
    }

    #[test]
    fn provider_fixtures_measure_false_prompts_and_misses() {
        let config = r#"
            [[provider]]
            command = ["env", "MODE=review", "claude"]
            prompts = ["Allow once", "Continue this tool?"]
            ignore = ["example:", "printf"]

            [[provider]]
            command = ["codex"]
            prompts = ["Would you like to run the following command?", "Do you want to proceed?"]
        "#;
        let wrapped = &["/usr/bin/env", "MODE=review", "claude", "--resume"][..];
        let codex = &["/opt/bin/codex"][..];
        let fixtures = [
            (wrapped, "Allow once", true),
            (wrapped, "Continue this tool?", true),
            (wrapped, "Example: Allow once", false),
            (wrapped, "printf 'Allow once'", false),
            (wrapped, "Changes were approved", false),
            (codex, "Would you like to run the following command?", true),
            (codex, "Do you want to proceed?", true),
            (codex, "Run this command in a new terminal.", false),
            (
                &["env", "MODE=other", "claude"][..],
                "Permission required",
                true,
            ),
        ];
        for (settings, expected) in [(None, (4, 2)), (Some(config), (0, 0))] {
            let mut errors = (0, 0);
            for (argv, text, waiting) in fixtures {
                let mut detector = AgentStateDetector::new();
                if let Some(settings) = settings {
                    let argv: Vec<_> = argv.iter().map(|arg| arg.to_string()).collect();
                    detector.provider = Provider::select(settings, &argv).unwrap();
                }
                for chunk in text.as_bytes().chunks(4) {
                    detector.observe_output(chunk, Instant::now());
                }
                let detected = detector.state() == AgentState::WaitingForApproval;
                errors.0 += usize::from(detected && !waiting);
                errors.1 += usize::from(!detected && waiting);
            }
            assert_eq!(errors, expected);
        }
    }

    #[test]
    fn invalid_provider_settings_do_not_replace_generic_detection() {
        for text in [
            "bad toml",
            "[[provider]]\ncommand=['env']\nprompts=[]",
            "[[provider]]\ncommand=['env']\nprompts=[' ']",
            "[[provider]]\ncommand=['env']\nprompts=['yes']\nother=1",
        ] {
            assert!(Provider::select(text, &["env".into()]).is_err());
        }
    }

    #[test]
    fn provider_ignore_outlives_the_tail_and_resets_at_newline() {
        let config = r#"
            [[provider]]
            command = ["tool"]
            prompts = ["Allow once"]
            ignore = ["Example:"]
        "#;
        for size in [4, 4096] {
            let mut detector = AgentStateDetector::new();
            detector.provider = Provider::select(config, &["tool".into()]).unwrap();
            let text = format!("Example:{}Allow once", " ".repeat(3000));
            for chunk in text.as_bytes().chunks(size) {
                detector.observe_output(chunk, Instant::now());
                assert_ne!(detector.state(), AgentState::WaitingForApproval);
            }
            detector.observe_output(b"\nAllow once", Instant::now());
            assert_eq!(detector.state(), AgentState::WaitingForApproval);
        }
        for phrase in ["Example:", "Allow once"] {
            let bad = config.replace(phrase, &"x".repeat(APPROVAL_WINDOW_BYTES + 1));
            assert!(Provider::select(&bad, &["tool".into()]).is_err());
        }
    }
}
