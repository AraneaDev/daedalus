//! OSC 7501 has a strict wire-size limit including its terminator. Both VT
//! engines can normalize or truncate OSCs, so observe the original bytes here.
use base64::prelude::*;
use daedalus_proto::{ProgramState, ProgramStatus};

const LIMIT: usize = 4096;
const RECORD_LIMIT: usize = 256;
const QUERY_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

#[derive(Default)]
enum Parse {
    #[default]
    Ground,
    Escape,
    Osc,
    Terminator,
    Skip,
    SkipEscape,
}

#[derive(Default)]
pub(super) struct Programs {
    parse: Parse,
    body: Vec<u8>,
    // Oldest first. Revealing a hidden record must preserve its revision.
    records: Vec<(String, ProgramStatus)>,
    revision: u64,
    pub status: Option<ProgramStatus>,
}

impl Programs {
    pub fn feed(&mut self, bytes: &[u8], replies: &mut Vec<u8>) {
        use Parse::*;
        if matches!(self.parse, Ground) && !bytes.contains(&27) {
            return;
        }
        for &byte in bytes {
            self.parse = match (&self.parse, byte) {
                (Ground | Escape, 27) => Escape,
                (Escape, b']') => {
                    self.body.clear();
                    Osc
                }
                (Escape, b'P' | b'X' | b'^' | b'_') => Skip,
                (Escape, b'c') => {
                    self.reset_records();
                    Ground
                }
                (Osc, 7) | (Terminator, b'\\') => {
                    let framing = if byte == 7 { 3 } else { 4 };
                    if self.body.len() + framing <= LIMIT {
                        self.dispatch(replies);
                    }
                    Ground
                }
                (Osc, 27) => Terminator,
                (Osc, _) if self.body.len() < LIMIT => {
                    self.body.push(byte);
                    Osc
                }
                (Skip | SkipEscape, 7) | (SkipEscape, b'\\') => Ground,
                (Skip | SkipEscape, 27) => SkipEscape,
                (Skip | SkipEscape | Osc, _) => Skip,
                (Terminator, 27) => Escape,
                _ => Ground,
            };
        }
    }

    fn dispatch(&mut self, replies: &mut Vec<u8>) {
        let Some(body) = self.body.strip_prefix(b"7501;") else {
            return;
        };
        if body == b"?" {
            replies.extend_from_slice(QUERY_REPLY);
            return;
        }
        let Some((id, state)) = report(body) else {
            return;
        };
        if let Some(state) = state {
            let previous = self
                .records
                .iter()
                .position(|(key, _)| key == id)
                .map(|index| self.records.remove(index));
            let record = match previous {
                Some(record) if record.1.state == state => record,
                _ => {
                    self.revision = self.revision.saturating_add(1);
                    (
                        id.to_owned(),
                        ProgramStatus {
                            state,
                            revision: self.revision,
                        },
                    )
                }
            };
            if self.records.len() == RECORD_LIMIT {
                self.records.remove(0);
            }
            self.records.push(record);
        } else if id.is_empty() {
            self.records.clear();
        } else {
            let prefix = format!("{id}/");
            self.records
                .retain(|(key, _)| key != id && !key.starts_with(&prefix));
        }
        self.refresh();
    }

    pub fn completion_revisions(&self) -> impl Iterator<Item = u64> + '_ {
        self.records.iter().filter_map(|(_, status)| {
            (status.state == ProgramState::Done).then_some(status.revision)
        })
    }

    pub fn reset_records(&mut self) {
        self.records.clear();
        self.status = None;
    }

    pub fn end_command(&mut self) {
        self.records
            .retain(|(_, status)| matches!(status.state, ProgramState::Done | ProgramState::Error));
        self.refresh();
    }

    fn refresh(&mut self) {
        // Surface a blocked worker even when its parent is still running.
        self.status = self
            .records
            .iter()
            .map(|(_, status)| *status)
            .max_by_key(|s| match s.state {
                ProgramState::Blocked => 4,
                ProgramState::Error => 3,
                ProgramState::Working => 2,
                ProgramState::Done => 1,
                ProgramState::Idle => 0,
            });
    }
}

fn valid_text(value: &[u8], limit: usize) -> bool {
    value.len() <= limit.div_ceil(3) * 4
        && BASE64_STANDARD
            .decode(value)
            .or_else(|_| BASE64_STANDARD_NO_PAD.decode(value))
            .is_ok_and(|bytes| {
                bytes.len() <= limit
                    && std::str::from_utf8(&bytes).is_ok_and(|s| !s.chars().any(char::is_control))
            })
}

fn segment_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.+-".contains(&b)
}

/// Validate the entire report before changing any record. A valid clear has no state.
fn report(body: &[u8]) -> Option<(&str, Option<ProgramState>)> {
    let mut state = None;
    let mut id = "";
    for pair in body.split(|&b| b == b':') {
        let Some(eq) = pair.iter().position(|&b| b == b'=') else {
            continue;
        };
        let key = pair[..eq].trim_ascii();
        let value = pair[eq + 1..].trim_ascii();
        if key.len() > 16 {
            return None;
        }
        if key == b"id" {
            if value.len() > 128
                || value.iter().filter(|&&b| b == b'/').count() >= 8
                || !value.split(|&b| b == b'/').all(|segment| {
                    (1..=32).contains(&segment.len()) && segment.iter().copied().all(segment_byte)
                })
            {
                return None;
            }
            id = std::str::from_utf8(value).ok()?;
        }
        match key {
            b"app" if value.len() > 32 => return None,
            b"title" if !valid_text(value, 192) => return None,
            b"msg" if !valid_text(value, 2048) => return None,
            b"state"
                if value
                    .iter()
                    .all(|&b| segment_byte(b) || b",/=".contains(&b)) =>
            {
                state = Some(value)
            }
            _ => {}
        }
    }
    Some((
        id,
        match state? {
            b"idle" => Some(ProgramState::Idle),
            b"working" => Some(ProgramState::Working),
            b"blocked" => Some(ProgramState::Blocked),
            b"done" => Some(ProgramState::Done),
            b"error" => Some(ProgramState::Error),
            b"clear" => None,
            _ => return None,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BuiltinVt, CommandTracker, VtEngine};
    use ProgramState::*;
    use daedalus_proto::PaneId;

    fn transcript(engine: Box<dyn VtEngine>) {
        let mut tracker = CommandTracker::new(PaneId::new(), engine);
        let mut replies = Vec::new();
        for byte in b"\x1b]7501;?\x1b\\\x1b]7501;state=blocked:id=a/b\x1b\\" {
            replies.extend(tracker.feed(&[*byte]).terminal_replies);
        }
        assert_eq!(replies, QUERY_REPLY);
        let blocked = tracker.program_status().unwrap();
        assert_eq!(
            blocked,
            ProgramStatus {
                state: Blocked,
                revision: 1
            }
        );
        tracker.feed(b"\x1b]7501;state=blocked:id=a/b:kind=auth\x07\x1b]7501;state=done:id=aa\x07");
        assert_eq!(tracker.program_status(), Some(blocked));
        tracker.feed(b"\x1b]7501;state=clear:id=a\x07");
        assert_eq!(tracker.program_status().unwrap().state, Done);
        tracker.feed(b"\x1b]7501;state=working\x07\x1b]133;A\x1b\\");
        assert_eq!(
            tracker.program_status(),
            Some(ProgramStatus {
                state: Done,
                revision: 2
            })
        );
        tracker.feed(b"\x1b]7501;state=working:id=aa\x07\x1b]7501;state=done:id=aa\x07");
        assert_eq!(tracker.program_status().unwrap().revision, 5);
        for byte in b"\x1b]7501;state=clear\x07" {
            tracker.feed(&[*byte]);
        }
        assert_eq!(tracker.program_status(), None);
        tracker
            .feed(b"\x1b]7501;state=idle:state=error:msg=SGk\x07\x1b]7501;state=blocked:id=b\x07");
        tracker.feed(b"\x1b]133;C\x07");
        assert_eq!(tracker.program_status(), None);
        tracker.feed(b"\x1b]7501;state=done:id=a\x07");
        let done = tracker.program_status().unwrap();
        assert_eq!(done.state, Done);
        assert!(done.revision > 5);
        tracker.feed(b"\x1b]7501;state=working:id=b\x07");
        let working = tracker.program_status().unwrap();
        assert_eq!(working.state, Working);
        tracker.feed(b"\x1b]7501;state=working:id=b\x07");
        assert_eq!(tracker.program_status(), Some(working));
        tracker.feed(b"\x1b]7501;state=clear:id=b\x07");
        assert_eq!(tracker.program_status(), Some(done));

        // Command boundaries must take effect in stream order, even across a split ST.
        tracker.feed(b"\x1b]7501;state=error\x07\x1b]133;C\x1b");
        tracker.feed(b"\\\x1b]7501;state=working\x07");
        assert_eq!(tracker.program_status().unwrap().state, Working);
        tracker.feed(b"\x1b]7501;state=error\x07\x1b]133;C\x07\x1b]7501;state=done:id=a\x07");
        let next_done = tracker.program_status().unwrap();
        assert_eq!(next_done.state, Done);
        assert!(next_done.revision > working.revision);
        tracker.feed(b"\x1b]7501;state=error\x07\x1b]7501;state=blocked:id=b\x07");
        tracker.mark_exited(Some(0));
        assert_eq!(tracker.program_status().unwrap().state, Error);
    }

    #[test]
    fn builtin_program_status() {
        transcript(Box::new(BuiltinVt::new(Default::default())));
    }

    #[cfg(feature = "ghostty-vt")]
    #[test]
    fn ghostty_program_status() {
        transcript(Box::new(crate::ghostty::GhosttyVt::new(Default::default())));
    }

    #[test]
    fn malformed_and_oversized_reports_are_atomic() {
        let mut programs = Programs::default();
        let mut replies = Vec::new();
        programs.feed(
            b"\x1b]7501;bad: state = idle :unknown=test\x07",
            &mut replies,
        );
        for body in [
            "id=leaf",
            "state=new",
            "state=done:id=x//z",
            "state=error:id=",
            "state=done:title=b29wcwo=",
            "state=clear:msg=A",
            "state=done:msg=/w==",
            "state=done:id=a/b/c/d/e/f/g/h/i",
            "?:state=unrecognized",
            &format!("state=done:msg={}", "A".repeat(2732)),
            &format!("state=clear:x={}", "x".repeat(9000)),
        ] {
            for part in format!("\x1b]7501;{body}\x1b\\").as_bytes().chunks(17) {
                programs.feed(part, &mut replies);
            }
            assert_eq!(
                programs.status,
                Some(ProgramStatus {
                    state: Idle,
                    revision: 1
                })
            );
            assert!(programs.body.len() <= LIMIT);
        }
        assert!(replies.is_empty());
        programs.feed(b"\x1bc", &mut replies);
        assert!(programs.status.is_none());
    }

    #[test]
    fn least_recently_updated_record_is_evicted() {
        let mut programs = Programs::default();
        for i in 0..=RECORD_LIMIT {
            programs.feed(
                format!("\x1b]7501;state=idle:id={i}\x07").as_bytes(),
                &mut Vec::new(),
            );
        }
        assert_eq!(programs.records.len(), RECORD_LIMIT);
        assert_eq!(programs.records[0].0, "1");
    }
}
