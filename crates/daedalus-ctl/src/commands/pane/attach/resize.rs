use std::time::{Duration, Instant};

pub(super) const TIMEOUT: Duration = Duration::from_millis(100);
const REPORT: &[u8] = b"\x1b[48;";
const MODE: &[u8] = b"\x1b[?2048;";
type Size = (u16, u16);

#[derive(Default)]
pub(super) struct Viewport {
    os: Option<Size>,
    pub(super) current: Option<Size>,
}

impl Viewport {
    pub(super) fn update(&mut self, os: Size, report: Option<Size>) -> Option<Size> {
        // A nested terminal can continue to report the old OS size for many polls.
        let changed = os.0 != 0 && os.1 != 0 && self.os.replace(os) != Some(os);
        let size = report.or_else(|| changed.then_some(os))?;
        (self.current.replace(size) != Some(size)).then_some(size)
    }
}

#[derive(Default)]
pub(super) struct ResizeProbe {
    pending: Vec<u8>,
    overflow: bool,
    completed_fields: u8,
    has_digit: bool,
    pub(super) deadline: Option<Instant>,
    pub(super) mode: Option<u8>,
}

impl ResizeProbe {
    fn reserved(&self) -> bool {
        self.pending.starts_with(REPORT) || self.pending.starts_with(MODE)
    }

    pub(super) fn expire(&mut self) -> Vec<u8> {
        // ESC and CSI prefixes are also valid keyboard input. Only discard
        // a partial response once we know it belongs to a local report.
        if self.reserved() {
            self.pending.clear();
        }
        self.deadline = None;
        self.overflow = false;
        self.completed_fields = 0;
        self.has_digit = false;
        std::mem::take(&mut self.pending)
    }

    pub(super) fn feed(&mut self, input: &[u8]) -> (Option<Size>, Vec<u8>) {
        let mut size = None;
        let mut keys = Vec::new();
        for &byte in input {
            if self.reserved() {
                let report = self.pending.starts_with(REPORT);
                if byte.is_ascii_digit() || (report && byte == b';') || (!report && byte == b'$') {
                    // Track framing even beyond the buffer limit. Only a
                    // complete response owns the terminating key.
                    if report {
                        if byte == b';' {
                            self.completed_fields = if self.has_digit {
                                self.completed_fields.saturating_add(1)
                            } else {
                                u8::MAX // empty field
                            };
                        }
                        self.has_digit = byte.is_ascii_digit();
                    }
                    if self.pending.len() < 64 {
                        self.pending.push(byte);
                    } else {
                        self.overflow = true;
                    }
                    continue;
                }
                if report && byte == b't' && self.completed_fields == 3 && self.has_digit {
                    if !self.overflow {
                        size = dimensions(&self.pending[REPORT.len()..]).or(size);
                    }
                    self.expire();
                    continue;
                }
                if !report
                    && byte == b'y'
                    && let [state @ b'0'..=b'4', b'$'] = self.pending[MODE.len()..]
                {
                    self.mode.get_or_insert(state - b'0');
                    self.expire();
                    continue;
                }
                keys.extend(self.expire());
            }
            if !self.pending.is_empty() {
                self.pending.push(byte);
                if MODE.starts_with(&self.pending) || REPORT.starts_with(&self.pending) {
                    continue;
                }
                self.pending.pop();
                keys.extend(self.expire());
            }
            if byte == 0x1b {
                self.pending.push(byte);
                self.deadline = Some(Instant::now() + TIMEOUT);
            } else {
                keys.push(byte);
            }
        }
        (size, keys)
    }
}

fn dimensions(data: &[u8]) -> Option<Size> {
    let mut fields = std::str::from_utf8(data).ok()?.split(';');
    let rows = fields.next()?.parse::<u16>().ok()?;
    let cols = fields.next()?.parse::<u16>().ok()?;
    fields.next()?.parse::<u32>().ok()?;
    fields.next()?.parse::<u32>().ok()?;
    (rows > 0 && cols > 0 && fields.next().is_none()).then_some((cols, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_attach_probe_mode() {
        for mode in 0..=4 {
            let response = format!("\x1b[?2048;{mode}$y");
            for split in 0..=response.len() {
                let mut probe = ResizeProbe::default();
                let (prefix, suffix) = response.as_bytes().split_at(split);
                assert_eq!(probe.feed(prefix), (None, vec![]));
                assert_eq!(probe.feed(suffix), (None, vec![]));
                assert_eq!(probe.mode, Some(mode));
                assert!(probe.deadline.is_none());
            }
        }
    }

    #[test]
    fn nested_attach_probe_interrupted_typing() {
        let mut probe = ResizeProbe::default();
        for (prefix, typing) in [
            (b"\x1b[48;4".as_slice(), b"typing".as_slice()),
            (b"\x1b[?2048;2", b"yes"),
            (b"\x1b[48;1;2", b"t"),
            (b"\x1b[48;1;2;3;", b"typing"),
            (b"\x1b[48;1;;3;4", b"typing"),
        ] {
            assert_eq!(probe.feed(prefix), (None, vec![]));
            assert_eq!(probe.feed(typing), (None, typing.to_vec()));
            assert!(probe.deadline.is_none());
            assert!(probe.mode.is_none());
        }
    }

    #[test]
    fn nested_attach_probe_split() {
        let report = b"\x1b[48;40;120;800;960t";
        for split in 0..=report.len() {
            let mut probe = ResizeProbe::default();
            let (a, mut keys) = probe.feed(&report[..split]);
            let (b, rest) = probe.feed(&report[split..]);
            keys.extend(rest);
            assert!(keys.is_empty());
            assert_eq!(a.xor(b), Some((120, 40)));
        }
        let mut probe = ResizeProbe::default();
        for input in [b"\x1b[48;0;1;0;0t".as_slice(), b"\x1b[48;4;99999;0;0t"] {
            assert_eq!(probe.feed(input), (None, vec![]));
        }
        assert_eq!(probe.feed(b"a\x1b[48;40;b\x1b[?2048;2c").1, b"abc");
        assert_eq!(probe.feed(b"\x1b[4~\x1b[A\x1b").1, b"\x1b[4~\x1b[A");
        assert_eq!(probe.expire(), b"\x1b");
        assert_eq!(probe.feed(b"\x1b[48;").1, b"");
        assert!(probe.feed(&[b'9'; 8192]).1.is_empty());
        assert_eq!(probe.feed(b";2;3;4ta"), (None, b"a".to_vec()));
    }

    #[test]
    fn nested_attach_probe_dual_source() {
        let mut viewport = Viewport::default();
        let mut resizes = Vec::new();
        for (os, report) in [
            ((90, 12), Some((120, 40))),
            ((90, 12), None),
            ((120, 40), None),
            ((120, 40), Some((120, 40))),
            ((0, 0), None),
        ] {
            resizes.extend(viewport.update(os, report));
        }
        assert_eq!(resizes, [(120, 40)]);
        assert_eq!(viewport.current, Some((120, 40)));
        assert_eq!(viewport.update((80, 24), None), Some((80, 24)));
    }
}
