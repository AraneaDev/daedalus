//! Owned by the same actor that orders all writes to one PTY.
use super::QUIET;
use daedalus_proto::{AgentState, ProgramState, ProtoError, canonical_agent_preset};
use std::time::Instant;
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Guard {
    draft: bool,
    last_send: Option<Instant>,
    pending: Option<Uuid>,
    completed: std::collections::VecDeque<Uuid>,
}

impl Guard {
    /// Any ambiguous sequence (including an embedded Enter) leaves a draft.
    /// A later submit cannot acknowledge a previous guarded request.
    pub(crate) fn attended(&mut self, resolved: bool) {
        self.draft = !resolved;
        self.pending = None;
    }

    pub(crate) fn check(
        &self,
        state: Option<AgentState>,
        expected: AgentState,
        program: Option<ProgramState>,
        last_input: Option<Instant>,
        now: Instant,
    ) -> Result<(), ProtoError> {
        if state != Some(expected)
            || expected != AgentState::Idle
            || matches!(
                program,
                Some(ProgramState::Working | ProgramState::Blocked | ProgramState::Error)
            )
        {
            return Err(ProtoError::InvalidRequest(
                "Guarded input requires an idle agent.".into(),
            ));
        }
        self.clean(last_input, now)
    }

    pub(crate) fn has_draft(&self) -> bool {
        self.draft
    }

    pub(crate) fn clean(
        &self,
        last_input: Option<Instant>,
        now: Instant,
    ) -> Result<(), ProtoError> {
        if self.draft
            || [last_input, self.last_send]
                .into_iter()
                .flatten()
                .any(|t| now.saturating_duration_since(t) < QUIET)
        {
            return Err(ProtoError::InvalidRequest(
                "The agent has an unfinished draft or recent input.".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn submitted(&mut self, now: Instant) {
        self.attended(true);
        self.last_send = Some(now);
    }

    pub(crate) fn sent(&mut self, turn: Uuid, now: Instant) {
        self.last_send = Some(now);
        self.pending = Some(turn);
    }

    /// The PTY may echo the request and immediately go idle. Only an explicit
    /// acknowledgement for this pane and this request proves completion.
    pub(crate) fn turn(&mut self, turn: Uuid, acknowledge: bool) -> Result<bool, ProtoError> {
        if self.completed.contains(&turn) {
            return Ok(true);
        }
        if self.pending != Some(turn) {
            return Err(ProtoError::InvalidRequest(
                "Unknown, interrupted or expired turn.".into(),
            ));
        }
        if acknowledge {
            self.pending = None;
            if self.completed.len() >= 64 {
                self.completed.pop_front();
            }
            self.completed.push_back(turn);
        }
        Ok(acknowledge)
    }
}

pub(crate) fn prompt_bytes(
    text: &str,
    keys: &[String],
    bracketed: bool,
    preset: Option<&str>,
) -> Result<Vec<u8>, ProtoError> {
    if !matches!(
        preset.and_then(canonical_agent_preset),
        Some("claude" | "codex" | "agy")
    ) {
        return Err(ProtoError::InvalidRequest(
            "Guarded prompts require a known agent launch.".into(),
        ));
    }
    checked_prompt(text, keys, bracketed)
}

pub(crate) fn checked_prompt(
    text: &str,
    keys: &[String],
    bracketed: bool,
) -> Result<Vec<u8>, ProtoError> {
    if text.trim().is_empty()
        || text.len() > 65536
        || keys.len() > 32
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err(ProtoError::InvalidRequest(
            "Invalid guarded prompt or key sequence.".into(),
        ));
    }
    let mut bytes = if bracketed {
        daedalus_proto::wrap_bracketed_paste(text.as_bytes())
    } else {
        daedalus_proto::single_line_paste(text.as_bytes())
    };
    for (index, key) in keys.iter().enumerate() {
        bytes.extend_from_slice(match key.as_str() {
            "home" => b"\x1b[H",
            "end" => b"\x1b[F",
            "left" => b"\x1b[D",
            "right" => b"\x1b[C",
            "enter" if index + 1 == keys.len() => continue,
            _ => {
                return Err(ProtoError::InvalidRequest(
                    "Expected home, end, left, right or a final enter.".into(),
                ));
            }
        });
    }
    bytes.push(b'\r');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typing_between_selection_and_dispatch_survives_quiet_time() {
        let start = Instant::now();
        let mut guard = Guard::default();
        let check =
            |g: &Guard, now| g.check(Some(AgentState::Idle), AgentState::Idle, None, None, now);
        assert!(check(&guard, start).is_ok());
        guard.attended(false);
        assert!(check(&guard, start + QUIET).is_err());
        guard.attended(true);
        assert!(
            guard
                .check(
                    Some(AgentState::Thinking),
                    AgentState::Idle,
                    None,
                    None,
                    start + QUIET
                )
                .is_err()
        );
        assert!(
            guard
                .check(
                    Some(AgentState::Idle),
                    AgentState::Idle,
                    Some(ProgramState::Blocked),
                    None,
                    start + QUIET
                )
                .is_err()
        );
        assert!(
            guard
                .check(None, AgentState::Idle, None, None, start + QUIET)
                .is_err()
        );
    }
    #[test]
    fn template_ready_once_submission_restarts_the_guard_even_without_an_ack() {
        let start = Instant::now();
        let mut guard = Guard::default();
        guard.attended(false);
        guard.submitted(start);
        assert!(!guard.has_draft());
        assert!(guard.clean(None, start).is_err());
        assert!(guard.clean(None, start + QUIET).is_ok());
    }
    #[test]
    fn later_completion_does_not_finish_an_interrupted_turn() {
        let mut guard = Guard::default();
        let (first, later) = (Uuid::new_v4(), Uuid::new_v4());
        guard.sent(first, Instant::now());
        assert!(!guard.turn(first, false).unwrap());
        assert!(guard.turn(later, true).is_err());
        guard.attended(false);
        guard.attended(true);
        guard.sent(later, Instant::now());
        assert!(guard.turn(later, true).unwrap());
        assert!(guard.turn(first, false).is_err());
        assert!(guard.turn(later, false).unwrap());
    }
    #[test]
    fn named_keys_cannot_submit_twice_or_recall_history() {
        let bytes = |keys: &[&str]| {
            prompt_bytes(
                "a\nb",
                &keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
                false,
                Some("codex"),
            )
        };
        assert_eq!(
            bytes(&["left", "end", "enter"]).unwrap(),
            b"a b\x1b[D\x1b[F\r"
        );
        assert!(bytes(&["enter", "enter"]).is_err());
        assert!(bytes(&["up"]).is_err());
        assert!(prompt_bytes("a", &[], true, None).is_err());
    }
}
