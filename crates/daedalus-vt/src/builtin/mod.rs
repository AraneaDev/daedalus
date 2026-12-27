pub mod grid;

use crate::{SemanticEvent, VtConfig, VtEngine};
use daedalus_proto::{
    CellFlags, Color, CursorState, GridDelta, GridRow, GridSnapshot, HistoryPageBounds, PaneId,
    SearchMatch,
};
use grid::Grid;
use std::path::PathBuf;
use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

const MAX_OSC_BYTES: usize = 16 * 1024;
// vte 0.15 stops recording separators when it reaches this field count.
const OSC_FIELD_CAP: usize = 16;

pub struct BuiltinVt {
    graphics: crate::graphics::Graphics,
    parser: Parser<MAX_OSC_BYTES>,
    state: PerformerState,
}

struct PerformerState {
    grid: Grid,
    last_graphic: Option<char>,
}

struct Performer<'a> {
    grid: &'a mut Grid,
    graphics: &'a mut crate::graphics::Graphics,
    last_graphic: &'a mut Option<char>,
    pending_events: Vec<SemanticEvent>,
}

impl BuiltinVt {
    pub fn new(config: VtConfig) -> Self {
        Self {
            graphics: Default::default(),
            parser: Parser::default(),
            state: PerformerState {
                grid: Grid::new(config.cols, config.rows, config.scrollback_limit),
                last_graphic: None,
            },
        }
    }

    pub fn row_text_range(&self, abs_row: u64, start_col: u16, end_col: Option<u16>) -> String {
        self.state.grid.row_text_range(abs_row, start_col, end_col)
    }

    fn feed_plain(
        &mut self,
        graphics: &mut crate::graphics::Graphics,
        bytes: &[u8],
    ) -> Vec<SemanticEvent> {
        let mut performer = Performer {
            grid: &mut self.state.grid,
            graphics,
            last_graphic: &mut self.state.last_graphic,
            pending_events: Vec::new(),
        };
        crate::advance_parser(&mut self.parser, &mut performer, bytes);
        performer.graphics.evict_before(
            performer.grid.oldest_retained(),
            performer.grid.terminal_modes.alternate_screen,
        );
        performer.pending_events
    }
}

impl crate::graphics::GraphicsViewport for BuiltinVt {
    fn viewport_top(&self) -> u64 {
        self.state.grid.viewport_top()
    }
}

impl VtEngine for BuiltinVt {
    fn feed(&mut self, bytes: &[u8]) -> Vec<SemanticEvent> {
        let mut graphics = std::mem::take(&mut self.graphics);
        let events = graphics.feed(self, bytes, Self::feed_plain);
        self.graphics = graphics;
        events
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.state
            .grid
            .resize_with_graphics(cols, rows, Some(&self.graphics));
        self.graphics.evict_before(
            self.state.grid.oldest_retained(),
            self.state.grid.terminal_modes.alternate_screen,
        );
    }

    fn snapshot(&self, pane_id: PaneId, seq: u64) -> GridSnapshot {
        let mut snapshot = self.state.grid.snapshot(pane_id, seq);
        self.graphics.render(
            &mut snapshot.rows_data,
            self.terminal_modes().alternate_screen,
        );
        snapshot
    }

    fn terminal_modes(&self) -> daedalus_proto::TerminalModes {
        self.state.grid.terminal_modes
    }

    fn scrollback_len(&self) -> usize {
        self.state.grid.scrollback_len()
    }

    fn history_generation(&self) -> u64 {
        self.state.grid.history_generation()
    }

    fn scrollback_window(&self, offset_from_bottom: usize, count: usize) -> Vec<GridRow> {
        self.scrollback_page(offset_from_bottom, count).0
    }

    fn scrollback_page(
        &self,
        offset_from_bottom: usize,
        count: usize,
    ) -> (Vec<GridRow>, Option<HistoryPageBounds>) {
        let (mut rows, bounds) = self.state.grid.scrollback_page(offset_from_bottom, count);
        self.graphics
            .render(&mut rows, self.terminal_modes().alternate_screen);
        (rows, bounds)
    }

    fn history_offset_at(&self, abs_row: u64, count: usize) -> Option<usize> {
        self.state.grid.history_offset_at(abs_row, count)
    }

    fn search(&self, query: &str, case_sensitive: bool) -> Vec<SearchMatch> {
        self.state.grid.search(query, case_sensitive)
    }

    fn take_dirty_delta(&mut self, pane_id: PaneId, seq: u64) -> Option<GridDelta> {
        let changed = self.graphics.changed();
        let mut delta =
            self.state
                .grid
                .delta_with_graphics(pane_id, seq, changed, self.graphics.placed())?;
        self.graphics.render(
            &mut delta.dirty_rows,
            self.terminal_modes().alternate_screen,
        );
        Some(delta)
    }

    fn slice_plain_text(&self, start_abs_row: u64, end_abs_row: u64) -> String {
        self.state.grid.slice_plain_text(start_abs_row, end_abs_row)
    }

    fn failure_output(&self, start_abs_row: u64, end_abs_row: u64) -> String {
        self.state.grid.failure_output(start_abs_row, end_abs_row)
    }

    fn recent_failure_output(&self, count: usize) -> String {
        self.state.grid.recent_failure_output(count)
    }

    fn row_text_from(&self, abs_row: u64, start_col: u16) -> String {
        self.state.grid.row_text_range(abs_row, start_col, None)
    }

    fn command_text_from(&self, abs_row: u64, start_col: u16) -> String {
        self.state.grid.command_text_from(abs_row, start_col)
    }

    fn cursor(&self) -> CursorState {
        self.state.grid.cursor()
    }

    fn current_abs_row(&self) -> u64 {
        self.state.grid.current_abs_row()
    }

    fn backend_name(&self) -> &'static str {
        "builtin"
    }
}

impl Perform for Performer<'_> {
    fn print(&mut self, c: char) {
        if c.width().is_some_and(|width| width > 0) {
            *self.last_graphic = Some(c);
        }
        self.grid.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            7 => self.pending_events.push(SemanticEvent::Attention),
            b'\r' => self.grid.carriage_return(),
            b'\n' | 0x0b | 0x0c => self.grid.linefeed(),
            0x08 => self.grid.backspace(),
            b'\t' => self.grid.tab(),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        crate::terminal_modes::apply_dec_mode(
            &mut self.grid.terminal_modes,
            params,
            intermediates,
            ignore,
            action,
        );
        // Win32 input records are unsupported. Answer DECRQM without
        // advertising a mode the clients cannot encode.
        if !ignore && intermediates == b"?$" && action == 'p' && params.iter().eq([&[9001][..]]) {
            self.pending_events
                .push(SemanticEvent::TerminalReply(b"\x1b[?9001;0$y".to_vec()));
            return;
        }
        if ignore || !matches!(intermediates, b"" | b"?") {
            return;
        }
        if intermediates.is_empty() {
            if action == 'm' {
                self.apply_sgr(params);
                return;
            }
            let mut args = params.iter();
            let first = args.next();
            if args.next().is_none() {
                match (action, first) {
                    ('n', Some([6])) => {
                        let cursor = self.grid.cursor();
                        let reply = format!("\x1b[{};{}R", cursor.row + 1, cursor.col + 1);
                        self.pending_events
                            .push(SemanticEvent::TerminalReply(reply.into_bytes()));
                        return;
                    }
                    ('c', None | Some([0])) => {
                        self.pending_events
                            .push(SemanticEvent::TerminalReply(b"\x1b[?1;2c".to_vec()));
                        return;
                    }
                    _ => {}
                }
            }
        }
        let flat: Vec<u16> = params.iter().map(|p| p[0]).collect();
        let is_private = intermediates == b"?";

        match (is_private, action) {
            (false, 'H' | 'f') => {
                let row = flat.first().copied().unwrap_or(1).max(1) - 1;
                let col = flat.get(1).copied().unwrap_or(1).max(1) - 1;
                self.grid.move_cursor(col, row);
            }
            (false, 'A') => self.grid.move_up(flat.first().copied().unwrap_or(1).max(1)),
            (false, 'B') => self
                .grid
                .move_down(flat.first().copied().unwrap_or(1).max(1)),
            (false, 'C') => self
                .grid
                .move_forward(flat.first().copied().unwrap_or(1).max(1)),
            (false, 'D') => self
                .grid
                .move_backward(flat.first().copied().unwrap_or(1).max(1)),
            (false, 'b') => {
                if let Some(graphic) = *self.last_graphic {
                    let count = flat.first().copied().unwrap_or(1).max(1);
                    for _ in 0..count {
                        self.grid.put_char(graphic);
                    }
                }
            }
            (false, 'G') => {
                let col = flat.first().copied().unwrap_or(1).max(1) - 1;
                let row = self.grid.cursor().row;
                self.grid.move_cursor(col, row);
            }
            (false, 'K') => self.grid.erase_in_line(flat.first().copied().unwrap_or(0)),
            (false, 'J') => self
                .grid
                .erase_in_display(flat.first().copied().unwrap_or(0)),
            (false, 'r') => {
                let top = flat.first().copied().unwrap_or(1).max(1) - 1;
                let bottom = flat
                    .get(1)
                    .copied()
                    .filter(|&v| v > 0)
                    .unwrap_or(self.grid.rows())
                    .saturating_sub(1);
                self.grid.set_scroll_region(top, bottom);
            }
            (true, 'h') => {
                for &p in &flat {
                    match p {
                        25 => self.grid.set_cursor_visible(true),
                        1049 => self.grid.enter_alt_screen(),
                        _ => {}
                    }
                }
            }
            (true, 'l') => {
                for &p in &flat {
                    match p {
                        25 => self.grid.set_cursor_visible(false),
                        1049 if self.grid.terminal_modes.alternate_screen => {
                            self.grid
                                .leave_alt_screen_with_graphics(Some(self.graphics));
                            self.graphics.leave_alternate();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if crate::terminal_modes::is_full_reset(intermediates, ignore, byte) {
            self.grid.reset();
            *self.last_graphic = None;
        } else if !ignore && intermediates.is_empty() {
            match byte {
                b'7' => self.grid.save_cursor(),
                b'8' => self.grid.restore_cursor(),
                _ => {}
            }
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.is_empty() {
            return;
        }
        match params[0] {
            b"8" => {
                let parts = params.get(2..).unwrap_or_default();
                let len = parts.iter().map(|part| part.len()).sum::<usize>()
                    + parts.len().saturating_sub(1);
                if len > daedalus_proto::terminal_grid::LinkSpan::MAX_URI_BYTES
                    || !osc_fields_complete(params)
                {
                    self.grid.set_hyperlink(&[]);
                } else {
                    self.grid.set_hyperlink(&parts.join(&b';'));
                }
            }
            b"0" | b"2" => self
                .pending_events
                .push(SemanticEvent::Title(crate::terminal_title(&params[1..]))),
            b"9" if params.len() == 2 => self.pending_events.push(SemanticEvent::Attention),
            b"777" if params.get(1) == Some(&b"notify".as_slice()) => {
                self.pending_events.push(SemanticEvent::Attention)
            }
            b"7" if osc_fields_complete(params) => {
                let uri_bytes = params[1..].join(&b';');
                if let Ok(uri) = std::str::from_utf8(&uri_bytes)
                    && let Some((host, path)) = parse_osc7_file_uri(uri)
                {
                    self.pending_events.push(SemanticEvent::CwdChanged {
                        host: host.to_owned(),
                        path,
                    });
                }
            }
            b"133" => {
                if let Some(code) = params.get(1) {
                    match *code {
                        b"A" => self.pending_events.push(SemanticEvent::PromptStart),
                        b"B" => self.pending_events.push(SemanticEvent::CommandInputStart),
                        b"C" => self.pending_events.push(SemanticEvent::CommandExecuted),
                        b"D" => {
                            let exit_code = params
                                .get(2)
                                .and_then(|b| std::str::from_utf8(b).ok())
                                .and_then(|s| s.split(';').next())
                                .and_then(|s| s.parse::<i32>().ok())
                                .unwrap_or(0);
                            self.pending_events
                                .push(SemanticEvent::CommandFinished { exit_code });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn osc_fields_complete(params: &[&[u8]]) -> bool {
    params.len() < OSC_FIELD_CAP
        && params.iter().map(|field| field.len()).sum::<usize>() < MAX_OSC_BYTES
}

impl Performer<'_> {
    fn apply_sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.grid.reset_pen();
            return;
        }
        let params: Vec<_> = params.iter().collect();
        let mut i = 0;
        while i < params.len() {
            let group = params[i];
            let code = group[0];
            match code {
                0 => self.grid.reset_pen(),
                1 => self.grid.pen_flags_mut().insert(CellFlags::BOLD),
                2 => self.grid.pen_flags_mut().insert(CellFlags::DIM),
                3 => self.grid.pen_flags_mut().insert(CellFlags::ITALIC),
                4 => self.grid.pen_flags_mut().insert(CellFlags::UNDERLINE),
                7 => self.grid.pen_flags_mut().insert(CellFlags::INVERSE),
                9 => self.grid.pen_flags_mut().insert(CellFlags::STRIKETHROUGH),
                22 => self
                    .grid
                    .pen_flags_mut()
                    .remove(CellFlags::BOLD | CellFlags::DIM),
                23 => self.grid.pen_flags_mut().remove(CellFlags::ITALIC),
                24 => self.grid.pen_flags_mut().remove(CellFlags::UNDERLINE),
                27 => self.grid.pen_flags_mut().remove(CellFlags::INVERSE),
                29 => self.grid.pen_flags_mut().remove(CellFlags::STRIKETHROUGH),
                30..=37 => self.grid.set_pen_fg(Color::Indexed((code - 30) as u8)),
                39 => self.grid.set_pen_fg(Color::Default),
                40..=47 => self.grid.set_pen_bg(Color::Indexed((code - 40) as u8)),
                49 => self.grid.set_pen_bg(Color::Default),
                90..=97 => self.grid.set_pen_fg(Color::Indexed((code - 90 + 8) as u8)),
                100..=107 => self.grid.set_pen_bg(Color::Indexed((code - 100 + 8) as u8)),
                59 => self.grid.set_pen_underline(Color::Default),
                38 | 48 | 58 => {
                    let color = if group.len() > 1 {
                        sgr_color(&group[1..])
                    } else {
                        match &params[i + 1..] {
                            [components @ [2 | 5, _, ..], ..] => {
                                i += 1;
                                sgr_color(components)
                            }
                            [[5], [index], ..] => {
                                i += 2;
                                sgr_color(&[5, *index])
                            }
                            [[2], [red], [green], [blue], ..] => {
                                i += 4;
                                sgr_color(&[2, *red, *green, *blue])
                            }
                            _ => None,
                        }
                    };
                    if let Some(color) = color {
                        if code == 38 {
                            self.grid.set_pen_fg(color);
                        } else if code == 58 {
                            self.grid.set_pen_underline(color);
                        } else {
                            self.grid.set_pen_bg(color);
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

fn sgr_color(components: &[u16]) -> Option<Color> {
    match *components {
        [5, index] => Some(Color::Indexed(u8::try_from(index).ok()?)),
        [2, red, green, blue] | [2, _, red, green, blue] => Some(Color::Rgb(
            u8::try_from(red).ok()?,
            u8::try_from(green).ok()?,
            u8::try_from(blue).ok()?,
        )),
        _ => None,
    }
}

pub fn parse_osc7_file_uri(uri: &str) -> Option<(&str, PathBuf)> {
    let rest = uri.strip_prefix("file://")?;
    let slash_idx = rest.find('/')?;
    let raw_path = &rest[slash_idx..];
    let decoded = percent_decode(raw_path);
    let bytes = decoded.as_bytes();
    let normalized = if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/')
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    Some((&rest[..slash_idx], PathBuf::from(normalized)))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod query_tests {
    use super::*;
    use crate::CommandTracker;

    #[test]
    fn replies_use_query_position_across_every_read_boundary() {
        let stream = b"a\x1b[6nbc\x1b[6nZ\x1b[c\x1b[0c";
        for split in 0..=stream.len() {
            let mut tracker =
                CommandTracker::new(PaneId::new(), Box::new(BuiltinVt::new(VtConfig::default())));
            let mut replies = tracker.feed(&stream[..split]).terminal_replies;
            replies.extend(tracker.feed(&stream[split..]).terminal_replies);
            assert_eq!(
                replies, b"\x1b[1;2R\x1b[1;4R\x1b[?1;2c\x1b[?1;2c",
                "split {split}"
            );
        }
    }

    #[test]
    fn plain_output_and_unsupported_queries_do_not_generate_replies() {
        let mut tracker =
            CommandTracker::new(PaneId::new(), Box::new(BuiltinVt::new(VtConfig::default())));
        assert!(
            tracker
                .feed(b"text\x1b[?6n\x1b[>c\x1b[6;7n\x1b[6:0n")
                .terminal_replies
                .is_empty()
        );
    }
}

#[cfg(test)]
mod change_tests {
    use super::*;

    #[test]
    fn cursor_only_changes_emit_once_without_dirty_rows() {
        let mut vt = BuiltinVt::new(VtConfig::default());
        let id = PaneId::new();
        vt.feed(b"abc");
        vt.take_dirty_delta(id, 1).unwrap();
        vt.feed(b"\x1b[2D");
        let moved = vt.take_dirty_delta(id, 2).unwrap();
        assert!(moved.dirty_rows.is_empty());
        assert_eq!(moved.cursor.col, 1);
        assert!(moved.cursor.visible);
        vt.feed(b"\x1b[?25l");
        let hidden = vt.take_dirty_delta(id, 3).unwrap();
        assert!(hidden.dirty_rows.is_empty());
        assert!(!hidden.cursor.visible);
        vt.feed(b"\x1b[?25l");
        assert!(vt.take_dirty_delta(id, 4).is_none());
    }

    #[test]
    fn erase_saved_lines_preserves_live_rows_and_erase_display_preserves_history() {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 10,
            rows: 2,
            scrollback_limit: 10,
        });
        let id = PaneId::new();
        vt.feed(b"old\r\nlive\r\nlast");
        vt.take_dirty_delta(id, 1).unwrap();
        let before = vt.snapshot(id, 1);
        assert_eq!(before.scrollback_len, 1);
        vt.feed(b"\x1b[3J");
        let after = vt.snapshot(id, 2);
        assert_eq!(after.scrollback_len, 0);
        assert_eq!(after.rows_data, before.rows_data);
        assert_eq!(after.cursor, before.cursor);
        assert!(vt.search("old", true).is_empty());
        assert_eq!(vt.search("live", true).len(), 1);
        assert!(vt.take_dirty_delta(id, 2).is_some());
        assert!(vt.take_dirty_delta(id, 3).is_none());

        vt.feed(b"\r\nnew\x1b[2J");
        assert_eq!(vt.scrollback_len(), 1);
        assert_eq!(vt.search("live", true).len(), 1);
        assert!(vt.search("last", true).is_empty());
        assert!(vt.search("new", true).is_empty());
    }
}
