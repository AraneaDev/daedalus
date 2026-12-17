pub mod builtin;
#[cfg(feature = "ghostty-vt")]
pub mod ghostty;
mod graphics;
#[cfg(test)]
mod graphics_tests;
mod program_status;
mod runner;
mod search;
pub mod semantic;
mod terminal_modes;
mod text_util;

use daedalus_proto::{
    CursorState, GridDelta, GridRow, GridSnapshot, HistoryPageBounds, PaneId, SearchMatch,
    TerminalModes, terminal_grid::MAX_TERMINAL_GRID_CELLS,
};
use std::ops::Range;
use std::path::PathBuf;

pub use builtin::BuiltinVt;
pub use search::MAX_SEARCH_MATCHES;
pub use semantic::{CommandTracker, TrackedOutcome};
pub use text_util::MAX_TRACE_BYTES;

const MAX_SCROLLBACK_BYTES: usize = 128 * 1024 * 1024;

fn advance_parser<P: vte::Perform, const OSC_BYTES: usize>(
    parser: &mut vte::Parser<OSC_BYTES>,
    performer: &mut P,
    bytes: &[u8],
) {
    if bytes.is_ascii() && !bytes.is_empty() {
        parser.advance(performer, bytes);
    } else {
        // vte 0.15 can skip the text after a UTF-8 scalar split across reads
        // when the next call also ends inside a following scalar.
        for byte in bytes {
            parser.advance(performer, std::slice::from_ref(byte));
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct VtConfig {
    pub cols: u16,
    pub rows: u16,
    pub scrollback_limit: usize,
}

impl Default for VtConfig {
    fn default() -> Self {
        Self {
            cols: 120,
            rows: 40,
            scrollback_limit: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticEvent {
    Title(String),
    Attention,
    TerminalReply(Vec<u8>),
    CwdChanged { host: String, path: PathBuf },
    PromptStart,
    CommandInputStart,
    CommandExecuted,
    CommandFinished { exit_code: i32 },
}

fn terminal_title(fields: &[&[u8]]) -> String {
    let mut bytes = Vec::with_capacity(256);
    for (i, field) in fields.iter().enumerate() {
        if bytes.len() == 256 {
            break;
        }
        if i != 0 {
            bytes.push(b';');
        }
        bytes.extend_from_slice(&field[..field.len().min(256 - bytes.len())]);
    }
    let mut result = String::new();
    for ch in String::from_utf8_lossy(&bytes)
        .chars()
        .filter(|ch| !ch.is_control())
    {
        if result.len() + ch.len_utf8() > 256 {
            break;
        }
        result.push(ch);
    }
    result
}

pub trait VtEngine: Send {
    fn feed(&mut self, bytes: &[u8]) -> Vec<SemanticEvent>;
    fn resize(&mut self, cols: u16, rows: u16);
    fn snapshot(&self, pane_id: PaneId, seq: u64) -> GridSnapshot;
    fn terminal_modes(&self) -> TerminalModes;
    fn scrollback_len(&self) -> usize;
    fn history_generation(&self) -> u64;
    /// Returns up to `count` rows ending at the requested offset, clamped so
    /// a page smaller than the viewport can still reach the oldest history.
    fn scrollback_window(&self, offset_from_bottom: usize, count: usize) -> Vec<GridRow>;
    fn scrollback_page(
        &self,
        offset_from_bottom: usize,
        count: usize,
    ) -> (Vec<GridRow>, Option<HistoryPageBounds>) {
        (self.scrollback_window(offset_from_bottom, count), None)
    }
    /// Finds the physical page containing a retained absolute row.
    fn history_offset_at(&self, abs_row: u64, count: usize) -> Option<usize>;
    fn search(&self, query: &str, case_sensitive: bool) -> Vec<SearchMatch>;
    fn take_dirty_delta(&mut self, pane_id: PaneId, seq: u64) -> Option<GridDelta>;
    fn slice_plain_text(&self, start_abs_row: u64, end_abs_row: u64) -> String;
    /// Captures recent output for a failure trace, preserving logical line breaks.
    fn failure_output(&self, start_abs_row: u64, end_abs_row: u64) -> String {
        self.slice_plain_text(start_abs_row, end_abs_row)
    }
    /// Captures up to `count` physical rows ending at the cursor. Engines with
    /// noncontiguous row IDs must resolve the rows in display order.
    fn recent_failure_output(&self, count: usize) -> String {
        if count == 0 {
            return String::new();
        }
        let end = self.current_abs_row();
        self.failure_output(end.saturating_sub((count - 1) as u64), end)
    }

    fn row_text_from(&self, abs_row: u64, start_col: u16) -> String;
    /// Reads a captured shell input row and adjacent soft-wrapped continuations.
    fn command_text_from(&self, abs_row: u64, start_col: u16) -> String {
        self.row_text_from(abs_row, start_col)
    }
    fn cursor(&self) -> CursorState;
    fn current_abs_row(&self) -> u64;
    fn backend_name(&self) -> &'static str;
}

fn fit_history_rows(
    rows: impl Iterator<Item = usize>,
    row_width: &impl Fn(usize) -> usize,
    limit: usize,
) -> usize {
    let mut budget = MAX_TERMINAL_GRID_CELLS;
    rows.take(limit)
        .take_while(|&row| {
            if let Some(remaining) = budget.checked_sub(row_width(row)) {
                budget = remaining;
                true
            } else {
                false
            }
        })
        .count()
}

fn history_page_bounds(
    total: usize,
    viewport_rows: usize,
    offset: usize,
    count: usize,
    row_width: impl Fn(usize) -> usize,
) -> (Range<usize>, Option<HistoryPageBounds>) {
    if count == 0 || total == 0 {
        return (0..0, None);
    }
    let oldest_count = fit_history_rows(0..total, &row_width, count.min(viewport_rows));
    let oldest_offset = total - oldest_count;
    let offset_from_bottom = offset.min(oldest_offset);
    let end = total - offset_from_bottom;
    let actual_count = fit_history_rows((0..end).rev(), &row_width, count);
    let start = end - actual_count;
    let newer_count = fit_history_rows(end..total, &row_width, count);
    let newer_offset = offset_from_bottom - newer_count;
    // Offset zero shows the live viewport, which can be shorter than a history
    // request made before a resize. Stop before it if rows would be skipped.
    let newer_offset = if newer_offset == 0 && offset_from_bottom > viewport_rows {
        viewport_rows
    } else {
        newer_offset
    };
    let page = HistoryPageBounds {
        offset_from_bottom,
        oldest_offset,
        older_offset: (total - start).min(oldest_offset),
        newer_offset,
    };
    (start..end, Some(page))
}

fn centered_history_offset(index: usize, total: usize, count: usize) -> Option<usize> {
    (count > 0 && index < total).then(|| {
        total
            .saturating_sub(index.saturating_add(count.div_ceil(2)))
            .min(total.saturating_sub(count))
    })
}

pub fn create_vt_engine(config: VtConfig) -> Box<dyn VtEngine> {
    #[cfg(feature = "ghostty-vt")]
    {
        Box::new(ghostty::GhosttyVt::new(config))
    }
    #[cfg(not(feature = "ghostty-vt"))]
    {
        Box::new(BuiltinVt::new(config))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{CellFlags, Color};

    #[test]
    fn capped_history_pages_reach_the_oldest_row_without_gaps() {
        let total = 300;
        let visible = 120;
        let widths = |row| if row < 180 { 4096 } else { 320 };
        let mut offset = 0;
        let mut pages = Vec::new();
        loop {
            let (page, bounds) = history_page_bounds(total, visible, offset, visible, widths);
            let bounds = bounds.unwrap();
            assert!(!page.is_empty());
            if let Some(newer) = pages.last() {
                assert!(
                    page.end >= *newer,
                    "a page omitted history before row {newer}"
                );
            }
            pages.push(page.start);
            if bounds.older_offset == offset {
                assert_eq!(page.start, 0);
                assert_eq!(offset, bounds.oldest_offset);
                break;
            }
            offset = bounds.older_offset;
        }
        loop {
            let (page, bounds) = history_page_bounds(total, visible, offset, visible, widths);
            let bounds = bounds.unwrap();
            if offset == 0 {
                assert_eq!(page.end, total);
                break;
            }
            let (newer, _) =
                history_page_bounds(total, visible, bounds.newer_offset, visible, widths);
            assert!(newer.start <= page.end && newer.end > page.end);
            offset = bounds.newer_offset;
        }
    }

    #[test]
    fn a_newer_page_stops_before_a_shrunken_live_viewport() {
        let (_, before_live) = history_page_bounds(16, 4, 6, 8, |_| 80);
        let before_live = before_live.unwrap();
        assert_eq!(before_live.newer_offset, 4);
        let (page, after_resize) = history_page_bounds(16, 4, before_live.newer_offset, 8, |_| 80);
        assert_eq!(page.end, 12);
        assert_eq!(after_resize.unwrap().newer_offset, 0);
    }

    #[test]
    fn hyperlink_limits_and_resize_do_not_leave_stale_targets() {
        use daedalus_proto::terminal_grid::LinkSpan;
        let pane = PaneId::new();
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 80,
            rows: 3,
            scrollback_limit: 3,
        });
        for n in 0..30 {
            vt.feed(format!("\x1b]8;;https://host/{n}\x07x").as_bytes());
        }
        let row = &vt.snapshot(pane, 0).rows_data[0];
        assert_eq!(row.links.len(), LinkSpan::MAX_PER_ROW);
        vt.feed(
            format!(
                "\r\n\x1b]8;;https://host/{}\x07x",
                "a".repeat(LinkSpan::MAX_URI_BYTES)
            )
            .as_bytes(),
        );
        assert!(vt.snapshot(pane, 1).rows_data[1].links.is_empty());
        vt.resize(4, 3);
        assert!(
            vt.snapshot(pane, 2).rows_data[0]
                .links
                .iter()
                .all(|s| s.end <= 4)
        );
        vt.feed(b"\x1b[1;1H\x1b[2K");
        assert!(vt.snapshot(pane, 3).rows_data[0].links.is_empty());
    }

    #[test]
    fn hyperlink_wrap_scrollback_and_overwrite() {
        let config = VtConfig {
            cols: 8,
            rows: 2,
            scrollback_limit: 8,
        };
        fn exercise(mut vt: Box<dyn VtEngine>) {
            let pane = PaneId::new();
            vt.feed(b"\x1b]8;id=42;https://host/a;b\x1b\\123456789\x1b]8;;\x07!");
            let before = vt.snapshot(pane, 0);
            assert!(before.rows_data[0].wraps);
            assert_eq!(before.rows_data[0].links[0].url, "https://host/a;b");
            assert_eq!(before.rows_data[1].links[0].end, 1);
            vt.feed(b"\x1b[1;4Hx");
            let edited = vt.take_dirty_delta(pane, 1).unwrap();
            let links = &edited.dirty_rows[0].links;
            assert!(links.iter().any(|span| (span.start, span.end) == (0, 3)));
            assert!(links.iter().any(|span| (span.start, span.end) == (4, 8)));
            vt.feed(b"\x1b[2;1H\r\n");
            let saved = vt.scrollback_window(1, 2);
            assert_eq!(saved[0].links, *links);
            vt.feed(b"\x1b[2J");
            assert!(
                vt.snapshot(pane, 2)
                    .rows_data
                    .iter()
                    .all(|r| r.links.is_empty())
            );
        }
        exercise(Box::new(BuiltinVt::new(config)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(config)));
    }

    #[test]
    fn erase_line_modes_include_the_cursor_and_preserve_unaffected_cells() {
        for (sequence, expected) in [
            (b"\x1b[0K".as_slice(), "AB"),
            (b"\x1b[1K", "   DE"),
            (b"\x1b[2K", ""),
            (b"\x1b[9K", "ABCDE"),
        ] {
            let mut vt = BuiltinVt::new(VtConfig::default());
            vt.feed(b"ABCDE\x1b[1;3H");
            vt.feed(sequence);
            assert_eq!(vt.row_text_from(0, 0).trim_end(), expected);
        }
    }

    #[test]
    fn erase_uses_the_physical_cursor_while_wrap_is_pending() {
        for erase in [b"\x1b[K", b"\x1b[J"] {
            let mut vt = BuiltinVt::new(VtConfig {
                cols: 4,
                rows: 2,
                ..Default::default()
            });
            vt.feed(b"ABCD");
            vt.feed(erase);
            assert_eq!(vt.row_text_from(0, 0).trim_end(), "ABC");
            assert_eq!(vt.cursor().col, 3);
            vt.feed(b"E");
            assert_eq!(vt.row_text_from(1, 0).trim_end(), "E");

            vt.feed(b"\x1b[1;2H");
            vt.feed(erase);
            assert_eq!(vt.row_text_from(0, 0).trim_end(), "A");
        }
    }

    #[test]
    fn renders_sgr_colors_and_flags_and_clears_dirty_delta() {
        let pane_id = PaneId::new();
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 5,
            scrollback_limit: 100,
        });
        vt.feed(b"\x1b[1;38;2;255;10;20mHi\x1b[0m");
        let snap = vt.snapshot(pane_id, 1);
        assert_eq!(snap.rows_data[0].cells[0].text, "H");
        assert_eq!(snap.rows_data[0].cells[0].fg, Color::Rgb(255, 10, 20));
        assert!(snap.rows_data[0].cells[0].flags.contains(CellFlags::BOLD));

        let delta = vt
            .take_dirty_delta(pane_id, 1)
            .expect("expected dirty delta");
        assert!(!delta.dirty_rows.is_empty());
        assert!(vt.take_dirty_delta(pane_id, 2).is_none());
    }

    #[test]
    fn private_keyboard_modifiers_do_not_change_text_attributes() {
        fn exercise(mut vt: impl VtEngine) {
            vt.feed(b"A\x1b[>4;2mB\x1b[0mC\x1b[4;2mD");
            let snapshot = vt.snapshot(PaneId::new(), 0);
            let cells = &snapshot.rows_data[0].cells;
            assert_eq!(cells[0].flags, CellFlags::empty());
            assert_eq!(cells[1].flags, CellFlags::empty());
            assert_eq!(cells[2].flags, CellFlags::empty());
            assert!(
                cells[3]
                    .flags
                    .contains(CellFlags::UNDERLINE | CellFlags::DIM)
            );
        }
        let config = VtConfig {
            cols: 10,
            rows: 3,
            scrollback_limit: 10,
        };
        exercise(BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        exercise(ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn renders_grouped_foreground_and_background_sgr_colors() {
        fn exercise(mut vt: impl VtEngine) {
            vt.feed(b"\x1b[38:2::10:20:30mA\x1b[0;48:5:123;1mB\x1b[0;38;2;10;20;30;48;5;123mC");
            let snapshot = vt.snapshot(PaneId::new(), 0);
            let cells = &snapshot.rows_data[0].cells;
            assert_eq!(cells[0].fg, Color::Rgb(10, 20, 30));
            assert_eq!(cells[0].bg, Color::Default);
            assert_eq!(cells[1].fg, Color::Default);
            assert_eq!(cells[1].bg, Color::Indexed(123));
            assert!(cells[1].flags.contains(CellFlags::BOLD));
            assert_eq!(cells[2].fg, cells[0].fg);
            assert_eq!(cells[2].bg, cells[1].bg);
        }
        let config = VtConfig {
            cols: 10,
            rows: 3,
            scrollback_limit: 10,
        };
        exercise(BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        exercise(ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn renders_mixed_sgr_color_separators_and_ignores_invalid_components() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 10,
            rows: 3,
            scrollback_limit: 10,
        });
        vt.feed(b"\x1b[38;2::10:20:30;48;5:123mA\x1b[38:2::256:0:0;48:5:300;1mB");
        let snapshot = vt.snapshot(PaneId::new(), 0);
        let cells = &snapshot.rows_data[0].cells;
        assert_eq!(cells[0].fg, Color::Rgb(10, 20, 30));
        assert_eq!(cells[0].bg, Color::Indexed(123));
        assert_eq!(cells[0].flags, CellFlags::empty());
        assert_eq!(cells[1].fg, cells[0].fg);
        assert_eq!(cells[1].bg, cells[0].bg);
        assert_eq!(cells[1].flags, CellFlags::BOLD);
    }

    #[test]
    fn handles_scrollback_and_carriage_return_overwrites() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 3,
            scrollback_limit: 10,
        });
        vt.feed(b"line0\r\nline1\r\nloading...\rDONE!     \r\nline3\r\nline4");
        let sliced = vt.slice_plain_text(0, vt.current_abs_row());
        assert_eq!(sliced, "line0\nline1\nDONE!\nline3\nline4");
    }

    #[test]
    fn cursor_save_restores_location_rendition_and_pending_wrap() {
        let config = VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 4,
        };
        let check = |vt: &mut dyn VtEngine| {
            let pane = PaneId::new();
            vt.feed(b"\x1b[31;44;1mA\x1b7\x1b[2;1H\x1b[0mB\x1b8C");
            let snap = vt.snapshot(pane, 1);
            let (first, restored) = (&snap.rows_data[0].cells[0], &snap.rows_data[0].cells[1]);
            assert_eq!(restored.text, "C");
            assert_eq!(
                (restored.fg, restored.bg, restored.flags),
                (first.fg, first.bg, first.flags)
            );
            assert!(restored.flags.contains(CellFlags::BOLD));
            assert_eq!(snap.rows_data[1].cells[0].text, "B");

            vt.feed(b"\x1bcABCDE\x1b7\x1b[2;2H\x1b8Z");
            let snap = vt.snapshot(pane, 2);
            assert_eq!(snap.rows_data[0].cells[4].text, "E");
            assert_eq!(snap.rows_data[1].cells[0].text, "Z");

            vt.feed(b"\x1bc\x1b[2;3H\x1b[31m\x1b8N");
            let snap = vt.snapshot(pane, 3);
            assert_eq!(snap.rows_data[0].cells[0].text, "N");
            assert_eq!(snap.rows_data[0].cells[0].fg, Color::Default);
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn builtin_cursor_save_is_independent_in_the_alternate_screen() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 8,
            rows: 3,
            scrollback_limit: 4,
        });
        vt.feed(b"A\x1b7\x1b[2;3H\x1b[?1049hALT\x1b7\x1b[3;4H\x1b8B");
        // The alternate screen numbers its rows after the primary rows 0..=2.
        assert_eq!(vt.row_text_from(3, 0).trim_end(), "ALTB");
        vt.feed(b"\x1b[?1049l\x1b8C");
        assert_eq!(vt.row_text_from(0, 0).trim_end(), "AC");
    }

    #[test]
    fn cursor_motion_cancels_pending_wrap_at_the_visible_column() {
        let config = VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 4,
        };
        let check = |vt: &mut dyn VtEngine| {
            let pane = PaneId::new();
            let cases: &[(&[u8], [&str; 3])] = &[
                (b"ABCDE\x08Z", ["ABCZE", "", ""]),
                (b"ABCDE\x1b[DZ", ["ABCZE", "", ""]),
                (b"ABCDE\x1b[BZ", ["ABCDE", "    Z", ""]),
                (b"\x1b[2;1HABCDE\x1b[AZ", ["    Z", "ABCDE", ""]),
                (b"ABCDE\nZ", ["ABCDE", "    Z", ""]),
            ];
            for (input, expected) in cases {
                vt.feed(b"\x1bc");
                vt.feed(input);
                let actual: Vec<_> = vt
                    .snapshot(pane, 1)
                    .rows_data
                    .into_iter()
                    .map(|row| {
                        row.cells
                            .into_iter()
                            .map(|cell| cell.text)
                            .collect::<String>()
                            .trim_end()
                            .to_owned()
                    })
                    .collect();
                assert_eq!(actual, *expected, "input: {input:?}");
            }
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn application_cursor_mode_emits_mode_only_updates_and_resets() {
        let check = |vt: &mut dyn VtEngine| {
            let pane = PaneId::new();
            vt.take_dirty_delta(pane, 0);
            vt.feed(b"\x1b[?");
            assert!(!vt.terminal_modes().application_cursor);
            vt.feed(b"1h\x1b=");
            let enabled = vt.take_dirty_delta(pane, 1).unwrap();
            assert!(enabled.dirty_rows.is_empty());
            assert!(enabled.terminal_modes.application_cursor);
            assert!(vt.snapshot(pane, 1).terminal_modes.application_cursor);
            vt.feed(b"\x1b[?1l\x1b>");
            assert!(
                !vt.take_dirty_delta(pane, 2)
                    .unwrap()
                    .terminal_modes
                    .application_cursor
            );
            vt.feed(b"\x1b[?1h");
            assert!(
                vt.take_dirty_delta(pane, 3)
                    .unwrap()
                    .terminal_modes
                    .application_cursor
            );
            vt.feed(b"\x1b[!p");
            assert!(
                !vt.take_dirty_delta(pane, 4)
                    .unwrap()
                    .terminal_modes
                    .application_cursor
            );
            vt.feed(b"\x1b[?1h\x1bc");
            assert!(
                !vt.take_dirty_delta(pane, 5)
                    .unwrap()
                    .terminal_modes
                    .application_cursor
            );
        };
        check(&mut BuiltinVt::new(VtConfig::default()));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(VtConfig::default()));
    }

    #[test]
    fn anchored_history_uses_physical_order_after_partial_scrolling() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 8,
            rows: 4,
            scrollback_limit: 200,
        });
        for row in 0..103 {
            vt.feed(format!("row{row}\r\n").as_bytes());
        }
        vt.feed(b"target\x1b[2;3r\x1b[3;1H\n\n\n\n\n\n\n\n\n\n\x1b[r\x1b[4;1H\n\n\n\n");
        let abs_row = vt.search("target", true)[0].abs_row;
        assert_eq!(abs_row, 103);
        let offset = vt.history_offset_at(abs_row, 4).unwrap();
        assert_eq!(offset, 3);
        let rows = vt.scrollback_window(offset, 4);
        assert_eq!(
            rows.into_iter().map(|row| row.abs_row).collect::<Vec<_>>(),
            [112, 113, 103, 114],
        );
        assert_eq!(vt.history_offset_at(101, 4), None);
        assert_eq!(vt.history_offset_at(abs_row, 0), None);
    }

    #[test]
    fn anchored_history_rejects_evicted_rows_and_can_resolve_the_live_page() {
        let config = VtConfig {
            cols: 8,
            rows: 3,
            scrollback_limit: 2,
        };
        let check = |vt: &mut dyn VtEngine| {
            vt.feed(b"out\r\none\r\ntwo\r\nthree\r\nfour\r\nlive");
            assert_eq!(vt.history_offset_at(0, 3), None);
            assert_eq!(vt.history_offset_at(1, 3), Some(2));
            assert_eq!(vt.history_offset_at(vt.current_abs_row(), 3), Some(0));
            assert_eq!(vt.history_offset_at(u64::MAX, 3), None);
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn parses_osc7_percent_encoded_and_osc133_events() {
        let mut vt = BuiltinVt::new(VtConfig::default());
        let events = vt.feed(
            b"\x1b]7;file://host/home/tim/my%20repo\x07\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b]133;C\x07\r\nout\r\n\x1b]133;D;42\x07",
        );
        assert_eq!(
            events,
            vec![
                SemanticEvent::CwdChanged {
                    host: "host".into(),
                    path: PathBuf::from("/home/tim/my repo")
                },
                SemanticEvent::PromptStart,
                SemanticEvent::CommandInputStart,
                SemanticEvent::CommandExecuted,
                SemanticEvent::CommandFinished { exit_code: 42 },
            ]
        );
    }

    #[test]
    fn parses_osc7_windows_drive_and_unix_uris() {
        assert_eq!(
            builtin::parse_osc7_file_uri("file://WINHOST/C:/Users/tim/project"),
            Some(("WINHOST", PathBuf::from("C:/Users/tim/project")))
        );
        assert_eq!(
            builtin::parse_osc7_file_uri("file://WINHOST/C:"),
            Some(("WINHOST", PathBuf::from("C:")))
        );
        assert_eq!(
            builtin::parse_osc7_file_uri("file://WINHOST/C%3A/Users/tim/my%20project"),
            Some(("WINHOST", PathBuf::from("C:/Users/tim/my project")))
        );
        assert_eq!(
            builtin::parse_osc7_file_uri("file://host/home/tim"),
            Some(("host", PathBuf::from("/home/tim")))
        );
    }

    #[test]
    fn osc7_keeps_the_windows_unc_share_in_the_path() {
        let uri = "file://prompt-host//server/share%20name/literal%2520%3B%C3%A9";
        let path = PathBuf::from("//server/share name/literal%20;é");
        assert_eq!(
            builtin::parse_osc7_file_uri(uri),
            Some(("prompt-host", path.clone()))
        );
        let sequence = format!("\x1b]7;{uri}\x07");
        let check = |vt: &mut dyn VtEngine| {
            assert_eq!(
                vt.feed(sequence.as_bytes()),
                vec![SemanticEvent::CwdChanged {
                    host: "prompt-host".into(),
                    path: path.clone()
                }],
            );
        };
        check(&mut BuiltinVt::new(VtConfig::default()));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(VtConfig::default()));
    }

    #[test]
    fn full_reset_restores_the_visible_grid_cursor_and_input_modes() {
        let config = VtConfig {
            cols: 12,
            rows: 3,
            scrollback_limit: 2,
        };
        let check = |vt: &mut dyn VtEngine| {
            let pane = PaneId::new();
            vt.feed(b"one\r\ntwo\r\nthree\r\nfour");
            vt.feed(b"\x1b[2;3r\x1b[2;3H\x1b[?25l\x1b[?1002;1006;2004h");
            vt.feed(b"\x1b[31;44;1m\x1b]8;;https://host/old\x07OLD");
            assert_eq!(vt.scrollback_len(), 1);
            assert!(vt.terminal_modes().bracketed_paste);
            assert!(!vt.cursor().visible);
            vt.take_dirty_delta(pane, 1);

            vt.feed(b"\x1b");
            vt.feed(b"c\x1b[3bN");
            let grid = vt.snapshot(pane, 2);
            assert_eq!((grid.cols, grid.rows), (12, 3));
            assert_eq!(vt.scrollback_len(), 0);
            assert_eq!(grid.terminal_modes, Default::default());
            assert_eq!((grid.cursor.row, grid.cursor.col), (0, 1));
            assert!(grid.cursor.visible);
            assert_eq!(grid.rows_data[0].cells[0].text, "N");
            assert_eq!(grid.rows_data[0].cells[0].fg, Color::Default);
            assert_eq!(grid.rows_data[0].cells[0].bg, Color::Default);
            assert!(grid.rows_data[0].cells[0].flags.is_empty());
            assert!(grid.rows_data[0].links.is_empty());
            assert!(vt.search("OLD", true).is_empty());
            assert!(vt.search("one", true).is_empty());

            // The next scroll uses the full grid and the configured history limit.
            vt.feed(b"\r\nA\r\nB\r\nC\r\nD\r\nE");
            assert_eq!(vt.scrollback_len(), 2);
            assert!(vt.search("N", true).is_empty());
            assert_eq!(vt.search("B", true).len(), 1);
        };
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
        check(&mut BuiltinVt::new(config));
    }

    fn retained_ids(vt: &dyn VtEngine) -> Vec<u64> {
        vt.scrollback_window(0, 64)
            .into_iter()
            .map(|row| row.abs_row)
            .collect()
    }

    #[test]
    fn every_row_id_survives_a_javascript_number() {
        // The browser parses row IDs as f64; anything above 2^53 - 1 rounds.
        const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
        fn assert_exact(vt: &dyn VtEngine) {
            let pane = PaneId::new();
            let rows = vt.snapshot(pane, 0).rows_data;
            let history = vt.scrollback_window(0, 64);
            let matches = vt.search("line", true);
            let ids = rows
                .iter()
                .chain(&history)
                .map(|row| row.abs_row)
                .chain(matches.iter().map(|found| found.abs_row))
                .chain([vt.current_abs_row()]);
            for id in ids {
                assert!(id <= MAX_SAFE_INTEGER, "row id {id} is not exact in JS");
            }
        }
        fn check(vt: &mut dyn VtEngine) {
            vt.feed(b"line one\r\nline two\r\nline three\r\nline four\r\n");
            assert_exact(vt);
            for _ in 0..3 {
                vt.feed(b"\x1b[?1049h");
                vt.feed(b"alt line a\r\nalt line b\r\nalt line c\r\nalt line d");
                assert_exact(vt);
                vt.feed(b"\x1b[?1049l");
                vt.feed(b"line after\r\n");
                assert_exact(vt);
            }
        }
        let config = VtConfig {
            cols: 16,
            rows: 3,
            scrollback_limit: 20,
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn alternate_screen_round_trip_keeps_primary_anchors() {
        fn check(vt: &mut dyn VtEngine) {
            let pane = PaneId::new();
            vt.feed(b"anchor-line\r\nsecond\r\nthird\r\nfourth\r\n");
            let anchor = vt.search("anchor-line", true)[0].abs_row;
            let generation = vt.history_generation();
            let primary = retained_ids(vt);
            assert!(vt.history_offset_at(anchor, 2).is_some());

            vt.feed(b"\x1b[?1049h");
            assert!(vt.snapshot(pane, 1).terminal_modes.alternate_screen);
            vt.feed(b"alt-one\r\nalt-two\r\nalt-three\r\nalt-four");
            let alternate = retained_ids(vt);
            assert_eq!(vt.history_generation(), generation);
            assert!(alternate.iter().all(|row| !primary.contains(row)));

            vt.feed(b"\x1b[?1049l");
            let restored = vt.take_dirty_delta(pane, 2).unwrap();
            assert!(!restored.terminal_modes.alternate_screen);
            assert_eq!(restored.history_generation, generation);
            assert_eq!(vt.search("anchor-line", true)[0].abs_row, anchor);
            assert_eq!(vt.row_text_from(anchor, 0), "anchor-line");
            assert!(vt.history_offset_at(anchor, 2).is_some());

            vt.feed(b"after-one\r\nafter-two\r\nafter-three\r\nafter-four");
            let after = retained_ids(vt);
            assert!(after.contains(&anchor));
            assert!(alternate.iter().all(|row| !after.contains(row)));
            for &row in &alternate {
                assert_eq!(vt.history_offset_at(row, 2), None);
            }
        }
        let config = VtConfig {
            cols: 16,
            rows: 3,
            scrollback_limit: 20,
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn screen_switch_and_scrolling_output_in_one_feed_keep_primary_anchors() {
        fn check(vt: &mut dyn VtEngine) {
            // The cursor ends on the bottom row, so every later line scrolls.
            vt.feed(b"anchor-line\r\nsecond\r\nthird\r\nfourth\r\n");
            let anchor = vt.search("anchor-line", true)[0].abs_row;
            let generation = vt.history_generation();

            // Scrolling output followed by entering the alternate screen.
            vt.feed(b"before-a\r\nbefore-b\r\n\x1b[?1049halt-one\r\nalt-two");
            assert_eq!(vt.history_generation(), generation);

            // Leaving the alternate screen and printing a selection, as fzf does.
            vt.feed(b"\x1b[?1049la\r\nb\r\nc\r\n");
            assert_eq!(vt.history_generation(), generation);
            assert_eq!(vt.search("anchor-line", true)[0].abs_row, anchor);
            assert_eq!(vt.row_text_from(anchor, 0), "anchor-line");
            assert!(vt.history_offset_at(anchor, 2).is_some());

            // The same round trip with the switch in DEC private mode 47.
            vt.feed(b"\x1b[?47hx\x1b[?47ld\r\ne\r\n");
            assert_eq!(vt.history_generation(), generation);
            assert_eq!(vt.row_text_from(anchor, 0), "anchor-line");
        }
        let config = VtConfig {
            cols: 16,
            rows: 3,
            scrollback_limit: 20,
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn erasing_saved_lines_still_invalidates_anchors_after_an_alternate_screen() {
        fn check(vt: &mut dyn VtEngine) {
            vt.feed(b"anchor-line\r\nsecond\r\nthird\r\nfourth\r\n");
            vt.feed(b"\x1b[?1049h");
            vt.feed(b"alt");
            vt.feed(b"\x1b[?1049l");
            let anchor = vt.search("anchor-line", true)[0].abs_row;
            let generation = vt.history_generation();

            vt.feed(b"\x1b[3J");
            assert_ne!(vt.history_generation(), generation);
            assert_eq!(vt.history_offset_at(anchor, 2), None);

            let erased = vt.history_generation();
            vt.feed(b"\x1bc");
            assert_ne!(vt.history_generation(), erased);
        }
        let config = VtConfig {
            cols: 16,
            rows: 3,
            scrollback_limit: 20,
        };
        check(&mut BuiltinVt::new(config));
        #[cfg(feature = "ghostty-vt")]
        check(&mut ghostty::GhosttyVt::new(config));
    }

    #[test]
    fn builtin_full_reset_retires_prior_history_and_saved_screen() {
        let pane = PaneId::new();
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 12,
            rows: 3,
            scrollback_limit: 2,
        });
        vt.feed(b"one\r\ntwo\r\nthree\r\nfour");
        let primary = vt.snapshot(pane, 0);
        let retired_row = primary.rows_data.last().unwrap().abs_row;
        vt.feed(b"\x1b[?1049hALT");
        let before_reset = vt.take_dirty_delta(pane, 1).unwrap();
        vt.feed(b"\x1bc\x1b[?1049lFRESH");

        let after_reset = vt.take_dirty_delta(pane, 2).unwrap();
        assert_eq!(after_reset.dirty_rows.len(), 3);
        assert_eq!(
            after_reset.history_generation,
            before_reset.history_generation + 1,
        );
        assert_eq!(after_reset.scrollback_len, Some(0));
        assert!(vt.current_abs_row() > retired_row);
        assert!(vt.row_text_from(retired_row, 0).is_empty());
        assert_eq!(
            vt.row_text_from(vt.current_abs_row(), 0).trim_end(),
            "FRESH"
        );
        assert!(vt.take_dirty_delta(pane, 3).is_none());
    }

    #[test]
    fn truncates_plain_text_slice_to_64kib_tail() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 100,
            rows: 10,
            scrollback_limit: 2_000,
        });
        for i in 0..900 {
            let line = format!("row-{i:04}-{}", "x".repeat(80));
            vt.feed(format!("{line}\r\n").as_bytes());
        }
        let sliced = vt.slice_plain_text(0, vt.current_abs_row());
        assert!(sliced.len() <= MAX_TRACE_BYTES);
        assert!(sliced.contains("row-0899-"));
    }

    #[test]
    fn alternate_screen_restores_cursor_and_pending_wrap() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        });
        vt.feed(b"abc\x1b[?1049h\x1b[3;2H\x1b[?1049l");
        assert_eq!((vt.cursor().col, vt.cursor().row), (3, 0));
        vt.feed(b"DE\x1b[?1049h\x1b[?1049lX");
        assert_eq!(vt.slice_plain_text(0, 1), "abcDE\nX");
        vt.feed(b"\x1b[3;5H\x1b[?1049h");
        vt.resize(2, 2);
        vt.feed(b"\x1b[?1049l");
        assert_eq!((vt.cursor().col, vt.cursor().row), (1, 1));
    }

    #[test]
    fn wide_cells_and_combining_marks_follow_terminal_columns() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        });
        vt.feed("A界e\u{301}".as_bytes());
        assert_eq!(vt.cursor().col, 4);
        let row = &vt.snapshot(PaneId::new(), 0).rows_data[0];
        assert_eq!(row.cells[1].width, 2);
        assert_eq!(row.cells[2].width, 0);
        assert!(row.cells[2].text.is_empty());
        assert_eq!(row.cells[3].text, "e\u{301}");
        let hit = &vt.search("界", true)[0];
        assert_eq!((hit.start_col, hit.end_col), (1, 3));
        vt.feed("界".as_bytes());
        assert_eq!((vt.cursor().col, vt.cursor().row), (2, 1));
        vt.feed(b"\x1b[1;3HX");
        assert_eq!(vt.slice_plain_text(0, 0), "A Xe\u{301}");
        vt.feed(b"\x1b[2;1H\x1b[1K");
        assert!(vt.slice_plain_text(1, 1).is_empty());
        vt.feed("界".as_bytes());
        vt.resize(1, 3);
        let snapshot = vt.snapshot(PaneId::new(), 0);
        assert_eq!(
            snapshot.rows_data[1].cells[0],
            daedalus_proto::Cell::default()
        );
    }

    #[test]
    fn single_column_panes_keep_wide_and_combining_output_in_bounds() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 1,
            rows: 2,
            scrollback_limit: 0,
        });
        vt.feed("界".as_bytes());
        vt.feed("\u{301}".repeat(4096).as_bytes());
        let snapshot = vt.snapshot(PaneId::new(), 0);
        let cell = &snapshot.rows_data[0].cells[0];
        assert_eq!(cell.width, 1);
        assert!(cell.text.starts_with("�\u{301}"));
        assert!(cell.text.len() <= 256);
        vt.feed(b"z");
        assert_eq!(
            vt.snapshot(PaneId::new(), 1).rows_data[1].cells[0].text,
            "z"
        );
    }

    #[test]
    fn resizes_safely_during_alt_screen_and_conforms_restored_main() {
        let pane_id = PaneId::new();
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 5,
            scrollback_limit: 50,
        });
        vt.feed(b"main0\r\nmain1\r\nmain2");

        // Enter alt screen and resize larger
        vt.feed(b"\x1b[?1049halt");
        vt.resize(30, 8);
        vt.feed(b"\x1b[?1049l");

        let delta = vt
            .take_dirty_delta(pane_id, 1)
            .expect("expected dirty delta after leaving alt screen");
        assert_eq!(delta.cols, 30);
        assert_eq!(delta.rows, 8);
        assert_eq!(delta.dirty_rows.len(), 8);
        assert!(delta.dirty_rows.iter().all(|r| r.cells.len() == 30));

        let snap = vt.snapshot(pane_id, 2);
        assert_eq!(snap.cols, 30);
        assert_eq!(snap.rows, 8);
        assert_eq!(snap.rows_data.len(), 8);
        assert!(snap.rows_data.iter().all(|r| r.cells.len() == 30));
        assert_eq!(vt.row_text_from(snap.rows_data[0].abs_row, 0), "main0");

        // Enter alt screen again and resize smaller
        vt.feed(b"\x1b[?1049h");
        vt.resize(10, 3);
        vt.feed(b"\x1b[?1049l");

        let delta = vt
            .take_dirty_delta(pane_id, 3)
            .expect("expected dirty delta after shrinking in alt screen");
        assert_eq!(delta.cols, 10);
        assert_eq!(delta.rows, 3);
        assert_eq!(delta.dirty_rows.len(), 3);
        assert!(delta.dirty_rows.iter().all(|r| r.cells.len() == 10));

        let snap = vt.snapshot(pane_id, 4);
        assert_eq!(snap.cols, 10);
        assert_eq!(snap.rows, 3);
        assert_eq!(snap.rows_data.len(), 3);
        assert!(snap.rows_data.iter().all(|r| r.cells.len() == 10));
    }

    #[test]
    fn alternate_screen_keeps_primary_history_and_row_allocation_private() {
        let pane = PaneId::new();
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 24,
            rows: 3,
            scrollback_limit: 10,
        });
        vt.feed(b"primary-marker\r\nsecond\r\nthird\r\nfourth");
        let primary = vt.snapshot(pane, 1);
        assert_eq!(vt.search("primary-marker", true)[0].abs_row, 0);
        assert_eq!(primary.scrollback_len, 1);

        vt.feed(b"\x1b[?1049halternate-marker");
        let alternate = vt.take_dirty_delta(pane, 2).unwrap();
        assert_eq!(alternate.history_generation, primary.history_generation);
        assert!(alternate.terminal_modes.alternate_screen);
        assert_eq!(alternate.scrollback_len, Some(0));
        assert!(vt.search("primary-marker", true).is_empty());
        assert_eq!(vt.search("alternate-marker", true)[0].abs_row, 4);
        let ids: Vec<_> = vt
            .scrollback_window(0, 10)
            .into_iter()
            .map(|row| row.abs_row)
            .collect();
        assert_eq!(ids, [4, 5, 6]);
        vt.feed(b"\r\nother\r\nmore\r\nlast\x1b[3J\x1b[?1049l");

        let restored = vt.take_dirty_delta(pane, 3).unwrap();
        assert_eq!(restored.history_generation, alternate.history_generation);
        assert!(!restored.terminal_modes.alternate_screen);
        assert_eq!(restored.scrollback_len, Some(1));
        assert_eq!(vt.search("primary-marker", true)[0].abs_row, 0);
        assert!(vt.search("alternate-marker", true).is_empty());
        vt.feed(b"\r\nnew-primary");
        assert_eq!(vt.search("new-primary", true)[0].abs_row, 8);
    }

    #[test]
    fn alternate_screen_does_not_change_primary_scroll_margins() {
        let mut terminal = BuiltinVt::new(VtConfig {
            cols: 4,
            rows: 4,
            scrollback_limit: 10,
        });
        terminal.feed(b"p0\r\np1\r\np2\r\np3");
        terminal.feed(b"\x1b[?1049h\x1b[2;3r\x1b[?1049l\x1b[4;1Ha\r\nb\r\nc");
        assert_eq!(terminal.scrollback_len(), 2);
        assert_eq!(terminal.search("c", true).len(), 1);

        let mut terminal = BuiltinVt::new(VtConfig {
            cols: 8,
            rows: 4,
            scrollback_limit: 10,
        });
        terminal.feed(b"first\r\ninner1\r\ninner2\r\nlast");
        terminal.feed(b"\x1b[2;3r\x1b[?1049h");
        terminal.resize(8, 5);
        terminal.feed(b"\x1b[5;1Halt\r\nbottom");
        assert_eq!(terminal.search("bottom", true).len(), 1);
        terminal.feed(b"\x1b[?1049l\x1b[3;1H\r\nnew");
        assert_eq!(terminal.scrollback_len(), 0);
        let snapshot = terminal.snapshot(PaneId::new(), 1);
        assert_eq!(snapshot.rows_data[0].abs_row, 0);
        assert_eq!(snapshot.rows_data[1].abs_row, 2);
        assert_eq!(snapshot.rows_data[3].abs_row, 3);
        assert_eq!(terminal.search("new", true).len(), 1);
    }

    #[test]
    fn builtin_repeats_the_preceding_graphic_with_its_cell_width() {
        let mut terminal = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 3,
            scrollback_limit: 10,
        });
        terminal.feed(b"\x1b[9bX\x1b[11b!");
        assert_eq!(terminal.row_text_from(0, 0), "XXXXXXXXXXXX!");
        assert_eq!(terminal.cursor().col, 13);

        terminal.feed("\x1b[2;17H\x1b[31m界\x1b[2b".as_bytes());
        let grid = terminal.snapshot(PaneId::new(), 1);
        assert_eq!(grid.rows_data[1].cells[16].text, "界");
        assert_eq!(grid.rows_data[1].cells[18].text, "界");
        assert_eq!(grid.rows_data[2].cells[0].text, "界");
        assert_eq!(grid.rows_data[2].cells[0].width, 2);
        assert_eq!(grid.rows_data[2].cells[0].fg, Color::Indexed(1));
    }

    #[test]
    fn builtin_erase_fills_with_current_background() {
        let mut terminal = BuiltinVt::new(VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        });
        terminal.feed(b"x\x1b[41m\x1b[K");
        let grid = terminal.snapshot(PaneId::new(), 1);
        assert_eq!(grid.rows_data[0].cells[0].bg, Color::Default);
        assert_eq!(grid.rows_data[0].cells[1].bg, Color::Indexed(1));
        terminal.feed(b"\x1b[42m\x1b[J");
        let grid = terminal.snapshot(PaneId::new(), 2);
        assert!(
            grid.rows_data[1]
                .cells
                .iter()
                .all(|cell| cell.bg == Color::Indexed(2))
        );
        terminal.feed(b"\x1b[0m\x1b[2J");
        let grid = terminal.snapshot(PaneId::new(), 3);
        assert!(
            grid.rows_data
                .iter()
                .flat_map(|row| &row.cells)
                .all(|cell| cell.bg == Color::Default)
        );
    }

    #[test]
    fn builtin_failure_output_follows_physical_rows_after_partial_scroll() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 12,
            rows: 3,
            scrollback_limit: 0,
        });
        let evicted = vt.current_abs_row();
        vt.feed(b"old\r\nstart");
        let start = vt.current_abs_row();
        vt.feed(b"\r\nfooter\x1b[1;2r\x1b[2;1H\r\nerror");
        let error = vt.current_abs_row();
        assert_eq!(vt.failure_output(start, error), "start\nerror");
        assert_eq!(vt.failure_output(evicted, error), "start\nerror");
        vt.feed(b"\x1b[3;1H");
        let footer = vt.current_abs_row();
        assert!(footer < error);
        assert_eq!(vt.failure_output(error, footer), "error\nfooter");
        assert_eq!(vt.recent_failure_output(2), "error\nfooter");
        assert_eq!(vt.recent_failure_output(0), "");
    }

    #[test]
    fn failure_output_preserves_logical_lines_and_typed_wrap_spaces() {
        fn exercise(engine: Box<dyn VtEngine>) {
            let mut tracker = CommandTracker::new(PaneId::new(), engine);
            tracker.feed(
                "\x1b]133;B\x07false\r\n\x1b]133;C\x07path/file\r\n\r\nabcd E\r\nABCD界e\r\n\x1b]133;D;1\x07"
                    .as_bytes(),
            );
            let trace = tracker.last_failure_trace().unwrap();
            assert_eq!(trace.command.as_deref(), Some("false"));
            assert_eq!(trace.output, "path/file\n\nabcd E\nABCD界e");
        }

        let config = VtConfig {
            cols: 5,
            rows: 10,
            scrollback_limit: 20,
        };
        exercise(Box::new(BuiltinVt::new(config)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(config)));
    }

    #[test]
    fn failure_output_keeps_a_bounded_utf8_tail_of_a_long_logical_line() {
        fn exercise(mut engine: Box<dyn VtEngine>) {
            let text = "é".repeat(40_000) + "界end";
            engine.feed(text.as_bytes());
            let output = engine.failure_output(0, engine.current_abs_row());
            assert!((MAX_TRACE_BYTES - 3..=MAX_TRACE_BYTES).contains(&output.len()));
            assert!(output.ends_with("界end"));
            assert!(
                output
                    .strip_suffix("界end")
                    .unwrap()
                    .chars()
                    .all(|c| c == 'é')
            );
        }

        let config = VtConfig {
            cols: 256,
            rows: 10,
            scrollback_limit: 400,
        };
        exercise(Box::new(BuiltinVt::new(config)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(config)));
    }

    #[test]
    fn command_tracker_captures_failure_trace_on_nonzero_exit_only() {
        let pane_id = PaneId::new();
        let mut tracker = CommandTracker::new(pane_id, create_vt_engine(VtConfig::default()));

        let ok = tracker.feed(
            b"\x1b]7;file://localhost/tmp/work\x07\x1b]133;A\x07$ \x1b]133;B\x07echo ok\x1b]133;C\x07\r\nok\r\n\x1b]133;D;0\x07",
        );
        assert_eq!(
            ok.command_finished,
            vec![(Some("echo ok".to_string()), 0, false)]
        );
        assert!(tracker.last_failure_trace().is_none());

        let fail = tracker.feed(
            b"\x1b]133;A\x07$ \x1b]133;B\x07cargo test\x1b]133;C\x07\r\n\x1b[31massertion failed\x1b[0m\r\n\x1b]133;D;101\x07",
        );
        assert_eq!(
            fail.command_finished,
            vec![(Some("cargo test".to_string()), 101, true)]
        );
        let trace = tracker
            .last_failure_trace()
            .expect("expected failure trace");
        assert_eq!(trace.exit_code, 101);
        assert_eq!(trace.command.as_deref(), Some("cargo test"));
        assert_eq!(trace.cwd, Some(PathBuf::from("/tmp/work")));
        assert!(trace.output.contains("assertion failed"));
        assert!(!trace.output.contains("\x1b[31m"));
    }

    #[test]
    fn command_tracker_clears_failure_trace_after_a_successful_command() {
        let mut tracker = CommandTracker::new(PaneId::new(), create_vt_engine(VtConfig::default()));

        tracker
            .feed(b"\x1b]133;A\x07$ \x1b]133;B\x07false\x1b]133;C\x07\r\nboom\r\n\x1b]133;D;1\x07");
        assert_eq!(tracker.last_failure_trace().map(|t| t.exit_code), Some(1));

        let ok =
            tracker.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07true\x1b]133;C\x07\r\n\x1b]133;D;0\x07");
        assert_eq!(
            ok.command_finished,
            vec![(Some("true".to_string()), 0, false)]
        );
        assert!(tracker.last_failure_trace().is_none());

        tracker.feed(
            b"\x1b]133;A\x07$ \x1b]133;B\x07false\x1b]133;C\x07\r\nagain\r\n\x1b]133;D;2\x07",
        );
        let trace = tracker
            .last_failure_trace()
            .expect("expected failure trace");
        assert_eq!(trace.exit_code, 2);
        assert!(trace.output.contains("again"));
    }

    #[test]
    fn command_tracker_records_soft_wrapped_input_with_the_boundary_space() {
        fn exercise(engine: Box<dyn VtEngine>) {
            let mut tracker = CommandTracker::new(PaneId::new(), engine);
            let outcome = tracker.feed(
                b"\x1b]133;A\x07$ \x1b]133;B\x07abcde fghijk\x1b]133;C\x07\r\nignored\x1b]133;D;1\x07",
            );
            assert_eq!(
                outcome.command_finished,
                [(Some("abcde fghijk".to_string()), 1, true)]
            );
            assert_eq!(
                tracker.last_failure_trace().unwrap().command.as_deref(),
                Some("abcde fghijk")
            );
            let outcome = tracker.feed(
                "\r\n\x1b]133;A\x07$ \x1b]133;B\x07abcde界f\x1b]133;C\x07\x1b]133;D;1\x07"
                    .as_bytes(),
            );
            assert_eq!(
                outcome.command_finished,
                [(Some("abcde界f".to_string()), 1, true)]
            );
            let outcome = tracker.feed(
                b"\r\n\x1b]133;A\x07$ \x1b]133;B\x07first\r\nsecond\x1b]133;C\x07\x1b]133;D;1\x07",
            );
            assert_eq!(
                outcome.command_finished,
                [(Some("first".to_string()), 1, true)]
            );
        }

        let config = VtConfig {
            cols: 8,
            rows: 3,
            scrollback_limit: 10,
        };
        exercise(Box::new(BuiltinVt::new(config)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(config)));
    }

    #[test]
    fn command_tracker_preserves_multiple_events_in_single_feed() {
        use daedalus_proto::PaneStatus;

        let pane_id = PaneId::new();
        let mut tracker = CommandTracker::new(pane_id, create_vt_engine(VtConfig::default()));

        let chunk = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07true\x1b]133;C\x07\r\n\x1b]133;D;0\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07false\x1b]133;C\x07\r\nboom\r\n\x1b]133;D;1\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07",
        );
        let outcome = tracker.feed(chunk.as_bytes());

        assert_eq!(
            outcome.status_changed,
            vec![
                (PaneStatus::Idle, None),
                (PaneStatus::Busy, None),
                (PaneStatus::Idle, None),
                (PaneStatus::Busy, None),
                (PaneStatus::Idle, None),
            ]
        );
        assert_eq!(
            outcome.command_finished,
            vec![
                (Some("true".to_string()), 0, false),
                (Some("false".to_string()), 1, true),
            ]
        );
        assert_eq!(tracker.status(), PaneStatus::Idle);
        let trace = tracker
            .last_failure_trace()
            .expect("expected failure trace");
        assert_eq!(trace.command.as_deref(), Some("false"));
        assert_eq!(trace.exit_code, 1);
        assert!(trace.output.contains("boom"));
    }

    #[test]
    fn scrollback_window_returns_clamped_historical_rows() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 3,
            scrollback_limit: 50,
        });
        vt.feed(b"line0\r\nline1\r\nline2\r\nline3\r\nline4\r\nline5\r\nline6\r\nline7");

        assert_eq!(vt.scrollback_len(), 5);
        assert_eq!(vt.snapshot(PaneId::new(), 1).scrollback_len, 5);

        let row_texts = |rows: Vec<GridRow>| -> Vec<String> {
            rows.into_iter()
                .map(|r| {
                    r.cells
                        .into_iter()
                        .map(|c| c.text)
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect()
        };

        assert_eq!(
            row_texts(vt.scrollback_window(0, 3)),
            vec!["line5", "line6", "line7"]
        );
        assert_eq!(
            row_texts(vt.scrollback_window(2, 3)),
            vec!["line3", "line4", "line5"]
        );
        assert_eq!(
            row_texts(vt.scrollback_window(999, 3)),
            vec!["line0", "line1", "line2"]
        );
    }

    #[test]
    fn bounded_scrollback_window_reaches_oldest_rows_of_tall_viewport() {
        let config = VtConfig {
            cols: 12,
            rows: 300,
            scrollback_limit: 100,
        };

        fn exercise(mut vt: Box<dyn VtEngine>) {
            let output = (0..400)
                .map(|row| format!("line-{row:03}"))
                .collect::<Vec<_>>()
                .join("\r\n");
            vt.feed(output.as_bytes());
            assert_eq!(vt.scrollback_len(), 100);
            let oldest = vt.search("line-000", true)[0].abs_row;
            let window = vt.scrollback_window(200, 200);
            assert_eq!(window.len(), 200);
            assert_eq!(window[0].abs_row, oldest);
            assert_eq!(vt.scrollback_window(999, 200), window);
        }

        exercise(Box::new(BuiltinVt::new(config)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(config)));
    }

    #[test]
    fn search_matches_a_single_term_across_a_soft_wrap() {
        fn exercise(mut terminal: Box<dyn VtEngine>) {
            use daedalus_proto::SearchSpan;

            terminal.feed(b"abcdefgh");
            let snapshot = terminal.snapshot(PaneId::new(), 0);
            let [first, second, ..] = snapshot.rows_data.as_slice() else {
                unreachable!("terminal fixture displays three rows");
            };
            assert_eq!(first.wrap_column, Some(5));
            assert_eq!(
                terminal.search("defg", true),
                [SearchMatch {
                    abs_row: first.abs_row,
                    start_col: 3,
                    end_col: 5,
                    continuations: vec![SearchSpan {
                        abs_row: second.abs_row,
                        start_col: 0,
                        end_col: 2,
                    }],
                }]
            );

            terminal.feed(b"\x1b[2J\x1b[Habcde\r\nfgh");
            assert!(terminal.search("defg", true).is_empty());
            terminal.feed("\x1b[2J\x1b[HABCD界e".as_bytes());
            let snapshot = terminal.snapshot(PaneId::new(), 1);
            assert_eq!(snapshot.rows_data[0].wrap_column, Some(4));
            let matches = terminal.search("d界E", false);
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].end_col, 4);
            assert_eq!(matches[0].continuations[0].end_col, 3);

            terminal.feed(b"\x1b[2J\x1b[HABCD E");
            assert_eq!(terminal.search("D E", true).len(), 1);
            assert!(terminal.search("DE", true).is_empty());

            terminal.feed(b"\x1b[2J\x1b[Haaaaaaaaaaa");
            assert_eq!(terminal.search("aaa", true).len(), 3);
            let across_three = terminal.search("aaaaaaaaaaa", true);
            assert_eq!(across_three.len(), 1);
            assert_eq!(across_three[0].continuations.len(), 2);
        }
        let size = VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        };
        exercise(Box::new(BuiltinVt::new(size)));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(size)));
    }

    #[test]
    fn builtin_resize_preserves_wrap_until_padding_is_written() {
        let config = VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        };
        let mut terminal = BuiltinVt::new(config);
        terminal.feed(b"ABCDEFGHI");
        assert_eq!(terminal.search("EFG", true).len(), 1);

        terminal.resize(8, 3);
        assert_eq!(
            terminal.snapshot(PaneId::new(), 0).rows_data[0].wrap_column,
            Some(5)
        );
        assert_eq!(terminal.search("EFG", true).len(), 1);

        terminal.feed(b"\x1b[1;6H\x1b[K");
        terminal.resize(7, 3);
        assert_eq!(terminal.search("EFG", true).len(), 1);

        terminal.feed(b"\x1b[1;6HX");
        assert_eq!(
            terminal.snapshot(PaneId::new(), 1).rows_data[0].wrap_column,
            None
        );
        assert_eq!(terminal.search("EX", true).len(), 1);
        assert!(terminal.search("EFG", true).is_empty());

        let mut terminal = BuiltinVt::new(config);
        terminal.feed(b"ABCDEFGHI");
        terminal.resize(8, 3);
        terminal.feed("\x1b[1;6H\u{0301}".as_bytes());
        assert_eq!(
            terminal.snapshot(PaneId::new(), 2).rows_data[0].wrap_column,
            Some(5)
        );
        terminal.feed("\x1b[1;7H\u{0301}".as_bytes());
        assert_eq!(
            terminal.snapshot(PaneId::new(), 3).rows_data[0].wrap_column,
            None
        );
        assert!(
            terminal
                .search("\u{0301}", true)
                .iter()
                .any(|result| result.start_col == 5)
        );
    }

    #[test]
    fn builtin_resize_drops_wrap_when_the_original_boundary_is_erased_or_truncated() {
        let config = VtConfig {
            cols: 5,
            rows: 3,
            scrollback_limit: 10,
        };
        let mut terminal = BuiltinVt::new(config);
        terminal.feed(b"ABCDEFGHI");
        terminal.resize(8, 3);
        terminal.feed(b"\x1b[1;2H\x1b[1K");
        assert_eq!(terminal.search("EFG", true).len(), 1);
        terminal.feed(b"\x1b[1;5H\x1b[1K");
        assert_eq!(
            terminal.snapshot(PaneId::new(), 0).rows_data[0].wrap_column,
            None
        );

        let mut terminal = BuiltinVt::new(config);
        terminal.feed(b"ABCDEFGHI");
        terminal.resize(5, 3);
        assert_eq!(terminal.search("EFG", true).len(), 1);
        terminal.resize(4, 3);
        assert_eq!(
            terminal.snapshot(PaneId::new(), 1).rows_data[0].wrap_column,
            None
        );
        assert!(terminal.search("DFG", true).is_empty());
    }

    #[test]
    fn partial_scroll_preserves_only_wraps_with_their_continuation() {
        let size = VtConfig {
            cols: 5,
            rows: 4,
            scrollback_limit: 10,
        };
        let mut terminal = BuiltinVt::new(size);
        terminal.feed(b"abcdeFGHIJ\r\nxyz\r\nend");
        assert_eq!(terminal.search("deFG", true).len(), 1);
        terminal.take_dirty_delta(PaneId::new(), 1).unwrap();
        terminal.feed(b"\x1b[2;4r\x1b[4;1H\n");
        assert!(terminal.search("dexy", true).is_empty());
        let delta = terminal.take_dirty_delta(PaneId::new(), 2).unwrap();
        assert!(
            delta
                .dirty_rows
                .iter()
                .any(|row| row.row_index == 0 && row.wrap_column.is_none())
        );

        let mut terminal = BuiltinVt::new(size);
        terminal.feed(b"\x1b[2;3r\x1b[3;1Habcdefgh");
        let matches = terminal.search("defg", true);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].continuations.len(), 1);
    }

    #[test]
    fn search_keeps_only_the_matching_prefix_across_many_wraps() {
        let mut terminal = BuiltinVt::new(VtConfig {
            cols: 31,
            rows: 4,
            scrollback_limit: 300,
        });
        let output = "a".repeat(8_000) + "b";
        terminal.feed(output.as_bytes());
        let query = "a".repeat(4_000) + "b";
        let matches = terminal.search(&query, true);
        assert_eq!(matches.len(), 1);
        let hit = &matches[0];
        assert_eq!((hit.abs_row, hit.start_col, hit.end_col), (129, 1, 31));
        assert_eq!(hit.continuations.len(), 129);
        let last = hit.continuations.last().unwrap();
        assert_eq!((last.abs_row, last.end_col), (258, 3));
    }

    #[test]
    fn search_scans_scrollback_and_viewport_with_case_and_unicode() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 40,
            rows: 3,
            scrollback_limit: 50,
        });
        vt.feed(b"Alpha hit0\r\nnoise\r\n-> HIT1 and hit2\r\nmore\r\nviewport Hit3");

        assert!(vt.search("", false).is_empty());
        assert!(vt.search("", true).is_empty());

        let ci = vt.search("hit", false);
        assert_eq!(
            ci,
            vec![
                SearchMatch {
                    abs_row: 0,
                    start_col: 6,
                    end_col: 9,
                    continuations: Vec::new(),
                },
                SearchMatch {
                    abs_row: 2,
                    start_col: 3,
                    end_col: 6,
                    continuations: Vec::new(),
                },
                SearchMatch {
                    abs_row: 2,
                    start_col: 12,
                    end_col: 15,
                    continuations: Vec::new(),
                },
                SearchMatch {
                    abs_row: 4,
                    start_col: 9,
                    end_col: 12,
                    continuations: Vec::new(),
                },
            ]
        );

        let cs = vt.search("HIT", true);
        assert_eq!(
            cs,
            vec![SearchMatch {
                abs_row: 2,
                start_col: 3,
                end_col: 6,
                continuations: Vec::new(),
            }]
        );

        // Multi-byte UTF-8 prefix shifts byte offset relative to cell column index.
        let mut utf8_vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 2,
            scrollback_limit: 10,
        });
        utf8_vt.feed("→ Café foo".as_bytes());
        assert_eq!(
            utf8_vt.search("foo", true),
            vec![SearchMatch {
                abs_row: 0,
                start_col: 7,
                end_col: 10,
                continuations: Vec::new(),
            }]
        );
        assert_eq!(
            utf8_vt.search("café", false),
            vec![SearchMatch {
                abs_row: 0,
                start_col: 2,
                end_col: 6,
                continuations: Vec::new(),
            }]
        );
    }

    #[test]
    fn search_folds_greek_sigma_and_preserves_terminal_columns() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 20,
            rows: 2,
            scrollback_limit: 10,
        });
        vt.feed("界 ΟΣ".as_bytes());
        for query in ["ΟΣ", "ος", "οσ"] {
            assert_eq!(
                vt.search(query, false),
                vec![SearchMatch {
                    abs_row: 0,
                    start_col: 3,
                    end_col: 5,
                    continuations: Vec::new(),
                }],
                "{query}"
            );
        }
        assert!(vt.search("ος", true).is_empty());
    }

    #[test]
    fn search_caps_results_at_max_search_matches() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 80,
            rows: 10,
            scrollback_limit: 3_000,
        });
        for i in 0..2_500 {
            vt.feed(format!("match-{i:04}\r\n").as_bytes());
        }
        let matches = vt.search("match-", true);
        assert_eq!(matches.len(), MAX_SEARCH_MATCHES);
        assert_eq!(matches[0].start_col, 0);
        assert_eq!(matches[0].end_col, 6);
    }
}

#[cfg(test)]
mod input_mode_tests {
    use super::*;
    use daedalus_proto::{MouseTracking, TerminalModes};

    #[test]
    fn mode_changes_emit_empty_deltas_and_survive_chunk_boundaries() {
        fn exercise(mut vt: Box<dyn VtEngine>) {
            let pane = PaneId::new();
            vt.take_dirty_delta(pane, 0);
            vt.feed(b"\x1b[?100");
            assert!(vt.take_dirty_delta(pane, 1).is_none());
            vt.feed(b"0;1006;2004h");
            let delta = vt.take_dirty_delta(pane, 1).unwrap();
            assert!(delta.dirty_rows.is_empty());
            assert_eq!(
                delta.terminal_modes,
                TerminalModes {
                    mouse: MouseTracking::Button,
                    sgr_mouse: true,
                    bracketed_paste: true,
                    ..TerminalModes::default()
                }
            );
            assert_eq!(vt.snapshot(pane, 1).terminal_modes, delta.terminal_modes);
            assert!(vt.take_dirty_delta(pane, 2).is_none());
            vt.feed(b"\x1b[?1000l\x1b[?1002h");
            assert_eq!(
                vt.take_dirty_delta(pane, 2).unwrap().terminal_modes.mouse,
                MouseTracking::Drag
            );
            vt.feed(b"\x1b[?1002;1006;2004l");
            assert_eq!(
                vt.take_dirty_delta(pane, 3).unwrap().terminal_modes,
                TerminalModes::default()
            );
        }
        exercise(Box::new(BuiltinVt::new(VtConfig::default())));
        #[cfg(feature = "ghostty-vt")]
        exercise(Box::new(ghostty::GhosttyVt::new(VtConfig::default())));
    }
}
