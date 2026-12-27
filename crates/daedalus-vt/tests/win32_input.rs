use daedalus_proto::PaneId;
use daedalus_vt::{BuiltinVt, CommandTracker, VtConfig, VtEngine};

fn check_mode_reports(engine: impl VtEngine + 'static) {
    let mut tracker = CommandTracker::new(PaneId::new(), Box::new(engine));
    tracker.feed(b"\x1b[?2004h");
    for change in ["", "\x1b[?9001h", "\x1b[?9001l"] {
        let mut replies = tracker.feed(change.as_bytes()).terminal_replies;
        for byte in b"\x1b[?9001$p" {
            replies.extend(tracker.feed(&[*byte]).terminal_replies);
        }
        // Neither backend encodes keys as Win32 input records. Each query
        // must get exactly one "unrecognized" reply, even after DECSET.
        assert_eq!(replies, b"\x1b[?9001;0$y", "after {change:?}");
        assert!(tracker.engine().terminal_modes().bracketed_paste);
    }
}

#[test]
fn builtin_reports_unsupported_win32_input() {
    check_mode_reports(BuiltinVt::new(VtConfig::default()));
}

#[cfg(feature = "ghostty-vt")]
#[test]
fn ghostty_reports_unsupported_win32_input() {
    check_mode_reports(daedalus_vt::ghostty::GhosttyVt::new(VtConfig::default()));
}

#[test]
fn builtin_requires_one_private_mode_number() {
    let mut vt = BuiltinVt::new(VtConfig::default());
    assert!(
        vt.feed(b"\x1b[9001$p\x1b[?9001;1$p\x1b[?9001:1$p")
            .is_empty()
    );
}
