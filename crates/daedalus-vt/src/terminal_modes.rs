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

    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<usize> {
        struct ModePerformer<'a> {
            modes: &'a mut TerminalModes,
            full_reset: bool,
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
        };
        let mut consumed = 0;
        let mut resets = Vec::new();
        for segment in bytes.split_inclusive(|byte| *byte == b'c') {
            crate::advance_parser(&mut self.parser, &mut performer, segment);
            consumed += segment.len();
            if std::mem::take(&mut performer.full_reset) {
                resets.push(consumed - 1);
            }
        }
        resets
    }

    pub(crate) fn modes(&self) -> TerminalModes {
        self.modes
    }
}
