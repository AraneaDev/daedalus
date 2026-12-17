use daedalus_proto::{MouseTracking, TerminalModes};
use vte::Params;

pub(crate) fn apply_dec_mode(
    modes: &mut TerminalModes,
    parameters: &Params,
    intermediates: &[u8],
    ignore: bool,
    action: char,
) {
    if !ignore && intermediates == b"!" && action == 'p' {
        modes.application_cursor = false;
        return;
    }
    if ignore || intermediates != b"?" || !matches!(action, 'h' | 'l') {
        return;
    }
    let enabled = action == 'h';
    for parameter in parameters {
        let [mode] = parameter else {
            continue;
        };
        let tracking = match mode {
            1 => {
                modes.application_cursor = enabled;
                continue;
            }
            9 => MouseTracking::Press,
            1000 => MouseTracking::Button,
            1002 => MouseTracking::Drag,
            1003 => MouseTracking::Any,
            1006 => {
                modes.sgr_mouse = enabled;
                continue;
            }
            2004 => {
                modes.bracketed_paste = enabled;
                continue;
            }
            _ => continue,
        };
        if enabled {
            modes.mouse = tracking;
        } else {
            modes.mouse = MouseTracking::Off;
        }
    }
}

pub(crate) fn is_full_reset(intermediates: &[u8], ignore: bool, byte: u8) -> bool {
    !ignore && intermediates.is_empty() && byte == b'c'
}

#[cfg(feature = "ghostty-vt")]
fn is_screen_switch(parameters: &Params, intermediates: &[u8], ignore: bool, action: char) -> bool {
    !ignore
        && intermediates == b"?"
        && matches!(action, 'h' | 'l')
        && parameters
            .iter()
            .any(|parameter| matches!(parameter, [47 | 1047 | 1049]))
}

/// A point where the Ghostty backend splits fed bytes.
#[cfg(feature = "ghostty-vt")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Split {
    /// The final byte of a full reset (`ESC c`), fed on its own.
    FullReset(usize),
    /// The bytes `start..end` of a screen switch or scrollback erase, fed on their own.
    HistoryBoundary { start: usize, end: usize },
}

// Ghostty exposes whether tracking is active but keeps the effective mouse
// encoding inside its encoder. Observe the requested tracking and format
// without reaching into its private VT structs.
#[cfg(feature = "ghostty-vt")]
pub(crate) struct ModeObserver {
    parser: vte::Parser,
    modes: TerminalModes,
}

#[cfg(feature = "ghostty-vt")]
impl ModeObserver {
    pub(crate) fn new() -> Self {
        Self {
            parser: vte::Parser::new(),
            modes: TerminalModes::default(),
        }
    }

    /// Feeds `bytes` and reports where the Ghostty backend must split them:
    /// every full reset, and around every DEC private mode 47, 1047 or 1049
    /// set or reset and CSI 3 J, to sample history before and after each change.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Split> {
        struct ModePerformer<'a> {
            modes: &'a mut TerminalModes,
            full_reset: bool,
            history_boundary: bool,
        }

        impl vte::Perform for ModePerformer<'_> {
            fn csi_dispatch(
                &mut self,
                parameters: &Params,
                intermediates: &[u8],
                ignore: bool,
                action: char,
            ) {
                apply_dec_mode(self.modes, parameters, intermediates, ignore, action);
                let erase_history = action == 'J'
                    && !ignore
                    && intermediates.is_empty()
                    && parameters.iter().next() == Some(&[3][..]);
                if erase_history || is_screen_switch(parameters, intermediates, ignore, action) {
                    self.history_boundary = true;
                }
            }

            fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
                if is_full_reset(intermediates, ignore, byte) {
                    *self.modes = TerminalModes::default();
                    self.full_reset = true;
                }
            }
        }

        let mut performer = ModePerformer {
            modes: &mut self.modes,
            full_reset: false,
            history_boundary: false,
        };
        let mut consumed = 0;
        let mut splits = Vec::new();
        // An ESC inside a control sequence cancels it, so the last ESC before a
        // switch begins that switch. None means it began in an earlier feed.
        let mut sequence_start = None;
        for segment in
            bytes.split_inclusive(|byte| matches!(byte, 0x1b | b'c' | b'h' | b'l' | b'J'))
        {
            crate::advance_parser(&mut self.parser, &mut performer, segment);
            consumed += segment.len();
            if segment.last() == Some(&0x1b) {
                sequence_start = Some(consumed - 1);
            }
            if std::mem::take(&mut performer.full_reset) {
                splits.push(Split::FullReset(consumed - 1));
            }
            if std::mem::take(&mut performer.history_boundary) {
                splits.push(Split::HistoryBoundary {
                    start: sequence_start.unwrap_or(0),
                    end: consumed,
                });
            }
        }
        splits
    }

    pub(crate) fn modes(&self) -> TerminalModes {
        self.modes
    }
}

#[cfg(all(test, feature = "ghostty-vt"))]
mod tests {
    use super::{ModeObserver, Split};

    #[test]
    fn observer_reports_screen_switches_and_full_resets() {
        let mut observer = ModeObserver::new();
        let bytes = b"ab\x1b[?1049hcd\x1b[?1049lef\x1bcg\x1b[?47;1h\x1b[?1047l\x1b[?25l\x1b[1049h";
        assert_eq!(
            observer.feed(bytes),
            [
                Split::HistoryBoundary { start: 2, end: 10 },
                Split::HistoryBoundary { start: 12, end: 20 },
                Split::FullReset(23),
                Split::HistoryBoundary { start: 25, end: 33 },
                Split::HistoryBoundary { start: 33, end: 41 },
            ]
        );
        assert!(observer.modes().application_cursor);
    }

    #[test]
    fn observer_reports_a_screen_switch_split_across_feeds() {
        let mut observer = ModeObserver::new();
        assert_eq!(observer.feed(b"x\x1b[?10"), []);
        assert_eq!(
            observer.feed(b"49hy"),
            [Split::HistoryBoundary { start: 0, end: 3 }]
        );
    }
}
