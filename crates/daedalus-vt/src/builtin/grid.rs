use daedalus_proto::types::LinkSpan;
use daedalus_proto::{
    Cell, CellFlags, Color, CursorState, GridDelta, GridRow, GridSnapshot, HistoryPageBounds,
    PaneId, SearchMatch, SearchSpan,
};
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

pub const MAX_TRACE_BYTES: usize = 64 * 1024;
pub const MAX_SEARCH_MATCHES: usize = 2_000;
// Combining input can arrive indefinitely without advancing the cursor.
const MAX_CELL_TEXT_BYTES: usize = 256;

#[derive(Debug, Clone)]
struct StoredRow {
    links: Vec<LinkSpan>,
    wrap_column: Option<u16>,
    abs_row: u64,
    cells: Vec<Cell>,
}

#[derive(Default)]
struct Scrollback {
    rows: VecDeque<(StoredRow, usize)>,
    bytes: usize,
}

impl Scrollback {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = &StoredRow> + Clone {
        self.rows.iter().map(|(row, _)| row)
    }

    fn push(&mut self, row: StoredRow, row_limit: usize, byte_limit: usize) {
        if row_limit == 0 {
            return;
        }
        let bytes = row.retained_bytes();
        if bytes > byte_limit {
            // Retained history must remain a contiguous suffix.
            self.clear();
            return;
        }
        while self.len() >= row_limit || self.bytes > byte_limit - bytes {
            let (_, removed_bytes) = self.rows.pop_front().expect("scrollback has an older row");
            self.bytes -= removed_bytes;
        }
        self.rows.push_back((row, bytes));
        self.bytes += bytes;
    }
}

struct SavedScreen {
    rows: Vec<StoredRow>,
    scrollback: Scrollback,
    next_abs_row: u64,
    scroll_region: Option<(u16, u16)>,
    cursor_col: u16,
    cursor_row: u16,
    wrap_pending: bool,
    saved_cursor: Option<SavedCursor>,
}

#[derive(Clone, Copy)]
struct SavedCursor {
    col: u16,
    row: u16,
    wrap_pending: bool,
    fg: Color,
    bg: Color,
    flags: CellFlags,
}

impl SavedCursor {
    fn resize(&mut self, cols: u16, removed_rows: u16) {
        let col = self.col + u16::from(self.wrap_pending);
        self.wrap_pending &= col == cols && self.row >= removed_rows;
        self.col = col.min(cols - 1);
        self.row = self.row.saturating_sub(removed_rows);
    }
}

impl StoredRow {
    fn retained_bytes(&self) -> usize {
        size_of::<(Self, usize)>()
            + self.cells.capacity() * size_of::<Cell>()
            + self
                .cells
                .iter()
                .map(|cell| cell.text.capacity())
                .sum::<usize>()
            + self.links.capacity() * size_of::<LinkSpan>()
            + self
                .links
                .iter()
                .map(|link| link.url.capacity())
                .sum::<usize>()
    }

    fn conform_width(&mut self, cols: u16) {
        if self.wrap_column.is_some_and(|column| column > cols) {
            self.wrap_column = None;
        }
        let width = usize::from(cols);
        self.cells.resize(width, Cell::default());
        if self.cells.capacity() > width * 2 {
            self.cells.shrink_to_fit();
        }
        let link_end = if let Some(last) = self.cells.last_mut()
            && last.width == 2
        {
            *last = Cell::default();
            cols - 1
        } else {
            cols
        };
        self.links.retain_mut(|span| {
            span.end = span.end.min(link_end);
            span.start < span.end
        });
    }

    /// Clear only the halves of wide glyphs that lie outside a replacement range.
    fn clear_overlapping_glyphs(&mut self, start: usize, end: usize, background: Color) {
        if start == end {
            return;
        }
        let left =
            start.saturating_sub(usize::from(start > 0 && self.cells[start].width == 0)) as u16;
        let right =
            (end + usize::from(end < self.cells.len() && self.cells[end].width == 0)) as u16;
        let mut tail = None;
        self.links.retain_mut(|span| {
            if span.start >= right || span.end <= left {
                return true;
            }
            if span.start < left {
                if span.end > right {
                    tail = Some(LinkSpan {
                        start: right,
                        ..span.clone()
                    });
                }
                span.end = left;
                true
            } else {
                span.start = right;
                span.end > right
            }
        });
        if let Some(tail) = tail
            && self.links.len() < LinkSpan::MAX_PER_ROW
        {
            self.links.push(tail);
        }
        if start > 0 && self.cells[start].width == 0 {
            self.cells[start - 1] = blank_cell(background);
        }
        if end < self.cells.len() && self.cells[end].width == 0 {
            self.cells[end] = blank_cell(background);
        }
    }
}

fn blank_cell(bg: Color) -> Cell {
    Cell {
        bg,
        ..Cell::default()
    }
}

pub struct Grid {
    pub(super) terminal_modes: daedalus_proto::TerminalModes,
    last_emitted_modes: daedalus_proto::TerminalModes,
    cols: u16,
    rows: u16,
    scrollback_limit: usize,
    scrollback: Scrollback,
    viewport: Vec<StoredRow>,
    dirty: Vec<bool>,
    last_emitted_cursor: Option<CursorState>,
    history_generation: u64,
    last_emitted_history_generation: u64,
    cursor_col: u16,
    cursor_row: u16,
    cursor_visible: bool,
    scroll_top: u16,
    scroll_bottom: u16,
    next_abs_row: u64,
    active_url: Option<String>,
    pen_fg: Color,
    pen_bg: Color,
    pen_flags: CellFlags,
    saved_main: Option<SavedScreen>,
    saved_cursor: Option<SavedCursor>,
}

impl Grid {
    pub fn new(cols: u16, rows: u16, scrollback_limit: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let mut viewport = Vec::with_capacity(rows as usize);
        for i in 0..rows {
            viewport.push(StoredRow {
                links: Vec::new(),
                wrap_column: None,
                abs_row: i as u64,
                cells: vec![Cell::default(); cols as usize],
            });
        }
        Self {
            terminal_modes: Default::default(),
            last_emitted_modes: Default::default(),
            cols,
            rows,
            scrollback_limit,
            scrollback: Scrollback::default(),
            viewport,
            dirty: vec![true; rows as usize],
            last_emitted_cursor: None,
            history_generation: 0,
            last_emitted_history_generation: 0,
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            next_abs_row: rows as u64,
            active_url: None,
            pen_fg: Color::Default,
            pen_bg: Color::Default,
            pen_flags: CellFlags::empty(),
            saved_main: None,
            saved_cursor: None,
        }
    }

    pub(super) fn reset(&mut self) {
        // Even a stale row anchor must never resolve to a line on the new screen.
        let first_abs_row = self.saved_main.as_ref().map_or(self.next_abs_row, |main| {
            self.next_abs_row.max(main.next_abs_row)
        });
        let mut reset = Self::new(self.cols, self.rows, self.scrollback_limit);
        for row in &mut reset.viewport {
            row.abs_row += first_abs_row;
        }
        reset.next_abs_row += first_abs_row;
        reset.history_generation = self.history_generation.wrapping_add(1);
        *self = reset;
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    pub fn cursor(&self) -> CursorState {
        CursorState {
            col: self.cursor_col.min(self.cols.saturating_sub(1)),
            row: self.cursor_row.min(self.rows.saturating_sub(1)),
            visible: self.cursor_visible,
        }
    }

    pub fn current_abs_row(&self) -> u64 {
        let idx = (self.cursor_row as usize).min(self.viewport.len().saturating_sub(1));
        self.viewport[idx].abs_row
    }

    pub fn set_pen_fg(&mut self, fg: Color) {
        self.pen_fg = fg;
    }

    pub fn set_pen_bg(&mut self, bg: Color) {
        self.pen_bg = bg;
    }

    pub fn pen_flags_mut(&mut self) -> &mut CellFlags {
        &mut self.pen_flags
    }

    pub fn reset_pen(&mut self) {
        self.pen_fg = Color::Default;
        self.pen_bg = Color::Default;
        self.pen_flags = CellFlags::empty();
    }

    pub fn set_hyperlink(&mut self, uri: &[u8]) {
        self.active_url = std::str::from_utf8(uri)
            .ok()
            .filter(|uri| {
                uri.len() <= LinkSpan::MAX_URI_BYTES
                    && (uri.starts_with("http://") || uri.starts_with("https://"))
                    && !uri.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            })
            .map(str::to_owned);
    }

    pub fn set_cursor_visible(&mut self, visible: bool) {
        self.cursor_visible = visible;
    }

    pub fn put_char(&mut self, ch: char) {
        let width = ch.width().unwrap_or(0);
        if width == 0 {
            if let Some(previous) = self.cursor_col.checked_sub(1) {
                let row = &mut self.viewport[self.cursor_row as usize];
                let mut col = previous as usize;
                if row.cells[col].width == 0 {
                    col = col.saturating_sub(1);
                }
                if row.cells[col].text.len() + ch.len_utf8() <= MAX_CELL_TEXT_BYTES {
                    if row
                        .wrap_column
                        .is_some_and(|column| col >= usize::from(column))
                    {
                        row.wrap_column = None;
                    }
                    row.cells[col].text.push(ch);
                    self.dirty[self.cursor_row as usize] = true;
                }
            }
            return;
        }

        // A one-column viewport cannot represent a double-width glyph and its continuation.
        let (ch, width) = if width > self.cols as usize {
            ('�', 1)
        } else {
            (ch, width)
        };
        if self.cursor_col as usize + width > self.cols as usize {
            self.viewport[self.cursor_row as usize].wrap_column = Some(self.cursor_col);
            self.dirty[self.cursor_row as usize] = true;
            self.cursor_col = 0;
            self.advance_line(true);
        }
        let r = self.cursor_row as usize;
        let col = self.cursor_col as usize;
        let row = &mut self.viewport[r];
        let end = col + width;
        // A write into old wrap padding makes those cells part of this physical row.
        if row
            .wrap_column
            .is_some_and(|column| end > usize::from(column) || end == row.cells.len())
        {
            row.wrap_column = None;
        }
        row.clear_overlapping_glyphs(col, end, Color::Default);
        if let Some(url) = self.active_url.as_ref() {
            if let Some(span) = row
                .links
                .iter_mut()
                .find(|span| span.end == col as u16 && span.url == *url)
            {
                span.end += width as u16;
            } else if row.links.len() < LinkSpan::MAX_PER_ROW {
                row.links.push(LinkSpan {
                    start: col as u16,
                    end: (col + width) as u16,
                    url: url.clone(),
                });
            }
        }
        row.cells[col] = Cell {
            text: ch.to_string(),
            fg: self.pen_fg,
            bg: self.pen_bg,
            flags: self.pen_flags,
            width: width as u8,
        };
        if width == 2 {
            row.cells[col + 1] = Cell {
                text: String::new(),
                fg: self.pen_fg,
                bg: self.pen_bg,
                flags: self.pen_flags,
                width: 0,
            };
        }
        self.dirty[r] = true;
        self.cursor_col += width as u16;
    }

    pub fn carriage_return(&mut self) {
        self.cursor_col = 0;
    }

    pub fn backspace(&mut self) {
        self.move_backward(1);
    }

    pub fn tab(&mut self) {
        let next = ((self.cursor_col / 8) + 1) * 8;
        self.cursor_col = next.min(self.cols.saturating_sub(1));
    }

    pub fn linefeed(&mut self) {
        self.cursor_col = self.cursor().col;
        self.advance_line(false);
    }

    fn advance_line(&mut self, continues_bottom: bool) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_region_up(1, continues_bottom);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    pub fn scroll_up(&mut self, count: u16) {
        self.scroll_region_up(count, false);
    }

    fn scroll_region_up(&mut self, count: u16, continues_bottom: bool) {
        let top = self.scroll_top as usize;
        let bottom = self.scroll_bottom as usize;
        if top > bottom || bottom >= self.viewport.len() {
            return;
        }
        // Moving only the scroll region changes its adjacency to the rest of
        // the screen. Keep a bottom wrap only when the pending input creates it.
        if count > 0 && top > 0 && self.viewport[top - 1].wrap_column.take().is_some() {
            self.dirty[top - 1] = true;
        }
        for row in 0..count {
            if !continues_bottom || row > 0 {
                self.viewport[bottom].wrap_column = None;
            }
            let removed = self.viewport.remove(top);
            if top == 0 && self.saved_main.is_none() {
                self.scrollback
                    .push(removed, self.scrollback_limit, crate::MAX_SCROLLBACK_BYTES);
            }
            let new_row = StoredRow {
                links: Vec::new(),
                wrap_column: None,
                abs_row: self.next_abs_row,
                cells: vec![Cell::default(); self.cols as usize],
            };
            self.next_abs_row += 1;
            self.viewport.insert(bottom, new_row);
        }
        for d in &mut self.dirty[top..=bottom] {
            *d = true;
        }
    }

    pub fn move_cursor(&mut self, col: u16, row: u16) {
        self.cursor_col = col.min(self.cols.saturating_sub(1));
        self.cursor_row = row.min(self.rows.saturating_sub(1));
    }

    pub fn move_up(&mut self, n: u16) {
        self.move_cursor(self.cursor().col, self.cursor_row.saturating_sub(n));
    }

    pub fn move_down(&mut self, n: u16) {
        self.move_cursor(self.cursor().col, self.cursor_row.saturating_add(n));
    }

    pub fn move_forward(&mut self, n: u16) {
        self.move_cursor(self.cursor().col.saturating_add(n), self.cursor_row);
    }

    pub fn move_backward(&mut self, n: u16) {
        self.cursor_col = self.cursor().col.saturating_sub(n);
    }

    pub(super) fn save_cursor(&mut self) {
        let cursor = self.cursor();
        self.saved_cursor = Some(SavedCursor {
            col: cursor.col,
            row: cursor.row,
            wrap_pending: self.cursor_col == self.cols,
            fg: self.pen_fg,
            bg: self.pen_bg,
            flags: self.pen_flags,
        });
    }

    pub(super) fn restore_cursor(&mut self) {
        if let Some(saved) = self.saved_cursor {
            self.move_cursor(saved.col, saved.row);
            if saved.wrap_pending && saved.col >= self.cols - 1 {
                self.cursor_col = self.cols;
            }
            self.pen_fg = saved.fg;
            self.pen_bg = saved.bg;
            self.pen_flags = saved.flags;
        } else {
            self.move_cursor(0, 0);
            self.reset_pen();
        }
    }

    pub fn set_scroll_region(&mut self, top: u16, bottom: u16) {
        let top = top.min(self.rows.saturating_sub(1));
        let bottom = bottom.min(self.rows.saturating_sub(1));
        if top < bottom {
            self.scroll_top = top;
            self.scroll_bottom = bottom;
        } else {
            self.scroll_top = 0;
            self.scroll_bottom = self.rows.saturating_sub(1);
        }
        self.move_cursor(0, 0);
    }

    pub fn erase_in_line(&mut self, mode: u16) {
        let r = self.cursor_row as usize;
        if r >= self.viewport.len() {
            return;
        }
        // A pending wrap may put the write position one past the visible cursor.
        let col = usize::from(self.cursor().col);
        let cols = self.cols as usize;
        let (start, end) = match mode {
            0 => (col, cols),
            1 => (0, (col + 1).min(cols)),
            2 => (0, cols),
            _ => return,
        };
        let row = &mut self.viewport[r];
        // Erasing only the unused tail leaves the logical line intact.
        if row.wrap_column.is_some_and(|column| {
            let column = usize::from(column);
            start < column && end >= column
        }) {
            row.wrap_column = None;
        }
        row.clear_overlapping_glyphs(start, end, self.pen_bg);
        row.cells[start..end].fill(blank_cell(self.pen_bg));
        self.dirty[r] = true;
    }

    pub fn erase_in_display(&mut self, mode: u16) {
        let r = self.cursor_row as usize;
        let blank = blank_cell(self.pen_bg);
        match mode {
            0 => {
                self.erase_in_line(0);
                for row_idx in (r + 1)..self.viewport.len() {
                    self.viewport[row_idx].links.clear();
                    self.viewport[row_idx].wrap_column = None;
                    self.viewport[row_idx].cells.fill(blank.clone());
                    self.dirty[row_idx] = true;
                }
            }
            1 => {
                self.erase_in_line(1);
                for row_idx in 0..r {
                    self.viewport[row_idx].links.clear();
                    self.viewport[row_idx].wrap_column = None;
                    self.viewport[row_idx].cells.fill(blank.clone());
                    self.dirty[row_idx] = true;
                }
            }
            3 => {
                if !self.scrollback.is_empty() {
                    self.scrollback.clear();
                    self.history_generation += 1;
                }
            }
            2 => {
                for row_idx in 0..self.viewport.len() {
                    self.viewport[row_idx].links.clear();
                    self.viewport[row_idx].wrap_column = None;
                    self.viewport[row_idx].cells.fill(blank.clone());
                    self.dirty[row_idx] = true;
                }
            }
            _ => {}
        }
    }

    pub fn enter_alt_screen(&mut self) {
        if self.saved_main.is_none() {
            let mut alt = Vec::with_capacity(self.rows as usize);
            for i in 0..self.rows {
                alt.push(StoredRow {
                    links: Vec::new(),
                    wrap_column: None,
                    abs_row: i as u64,
                    cells: vec![Cell::default(); self.cols as usize],
                });
            }
            let main = std::mem::replace(&mut self.viewport, alt);
            self.saved_main = Some(SavedScreen {
                rows: main,
                scrollback: std::mem::take(&mut self.scrollback),
                next_abs_row: std::mem::replace(&mut self.next_abs_row, u64::from(self.rows)),
                scroll_region: (self.scroll_top != 0 || self.scroll_bottom != self.rows - 1)
                    .then_some((self.scroll_top, self.scroll_bottom)),
                cursor_col: self.cursor_col,
                cursor_row: self.cursor_row,
                wrap_pending: self.cursor_col == self.cols,
                saved_cursor: self.saved_cursor.take(),
            });
            self.history_generation += 1;
            self.dirty.fill(true);
            self.set_scroll_region(0, self.rows - 1);
        }
    }

    pub fn leave_alt_screen(&mut self) {
        if let Some(mut main) = self.saved_main.take() {
            self.scrollback = main.scrollback;
            self.next_abs_row = main.next_abs_row;
            let removed_rows = (main.rows.len() as u16).saturating_sub(self.rows);
            if let Some(saved) = &mut main.saved_cursor {
                saved.resize(self.cols, removed_rows);
            }
            self.saved_cursor = main.saved_cursor;
            Self::conform_rows(
                &mut main.rows,
                self.cols,
                self.rows,
                &mut self.next_abs_row,
                &mut self.scrollback,
                self.scrollback_limit,
                true,
            );
            self.viewport = main.rows;
            let (top, bottom) = main.scroll_region.unwrap_or((0, self.rows - 1));
            self.set_scroll_region(top, bottom);
            self.cursor_row = main.cursor_row.saturating_sub(removed_rows);
            self.cursor_col = if main.wrap_pending
                && main.cursor_col == self.cols
                && main.cursor_row >= removed_rows
            {
                self.cols
            } else {
                main.cursor_col.min(self.cols - 1)
            };
            self.history_generation += 1;
            self.dirty.fill(true);
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let removed_rows = self.rows.saturating_sub(rows);
        let preserve_wrap =
            self.cursor_col == self.cols && cols == self.cols && self.cursor_row >= removed_rows;
        let push_to_scrollback = self.saved_main.is_none();
        Self::conform_rows(
            &mut self.viewport,
            cols,
            rows,
            &mut self.next_abs_row,
            &mut self.scrollback,
            self.scrollback_limit,
            push_to_scrollback,
        );
        self.cols = cols;
        self.rows = rows;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        if !preserve_wrap {
            self.cursor_col = self.cursor_col.min(cols - 1);
        }
        self.cursor_row = self.cursor_row.saturating_sub(removed_rows);
        if let Some(saved) = &mut self.saved_cursor {
            saved.resize(cols, removed_rows);
        }
        self.dirty = vec![true; rows as usize];
    }

    /// Resize a row buffer to `(cols, rows)`, optionally pushing evicted top rows to scrollback.
    fn conform_rows(
        buf: &mut Vec<StoredRow>,
        cols: u16,
        rows: u16,
        next_abs_row: &mut u64,
        scrollback: &mut Scrollback,
        scrollback_limit: usize,
        push_to_scrollback: bool,
    ) {
        let removed_rows = buf.len().saturating_sub(usize::from(rows));
        for mut removed in buf.drain(..removed_rows) {
            if push_to_scrollback && scrollback_limit > 0 {
                // Narrowing clips the row as before. Keep its original width when
                // widening so off-screen rows need no newly allocated padding.
                if removed.cells.len() > usize::from(cols) {
                    removed.conform_width(cols);
                }
                scrollback.push(removed, scrollback_limit, crate::MAX_SCROLLBACK_BYTES);
            }
        }
        for row in buf.iter_mut() {
            row.conform_width(cols);
        }
        while buf.len() < rows as usize {
            buf.push(StoredRow {
                links: Vec::new(),
                wrap_column: None,
                abs_row: *next_abs_row,
                cells: vec![Cell::default(); cols as usize],
            });
            *next_abs_row += 1;
        }
    }

    pub fn snapshot(&self, pane_id: PaneId, seq: u64) -> GridSnapshot {
        let rows_data = self
            .viewport
            .iter()
            .enumerate()
            .map(|(i, row)| GridRow {
                wraps: row.wrap_column.is_some(),
                wrap_column: row.wrap_column,
                links: row.links.clone(),
                row_index: i as u16,
                abs_row: row.abs_row,
                cells: row.cells.clone(),
            })
            .collect();
        GridSnapshot {
            terminal_modes: self.terminal_modes,
            activity: None,
            insight: None,
            pane_id,
            seq,
            cols: self.cols,
            rows: self.rows,
            cursor: self.cursor(),
            rows_data,
            scrollback_len: self.scrollback.len(),
            history_generation: self.history_generation,
        }
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// Returns up to `count` rows ordered top-to-bottom from the combined
    /// `[scrollback..., viewport...]` history ending `offset_from_bottom` rows
    /// above the bottom of the live viewport.
    pub(super) fn history_generation(&self) -> u64 {
        self.history_generation
    }

    pub(super) fn history_offset_at(&self, abs_row: u64, count: usize) -> Option<usize> {
        let index = self
            .scrollback
            .iter()
            .chain(&self.viewport)
            .position(|row| row.abs_row == abs_row)?;
        crate::centered_history_offset(index, self.scrollback.len() + self.viewport.len(), count)
    }

    pub(super) fn scrollback_page(
        &self,
        offset_from_bottom: usize,
        count: usize,
    ) -> (Vec<GridRow>, Option<HistoryPageBounds>) {
        let history = self.scrollback.len();
        let row_at = |index: usize| {
            if index < history {
                &self.scrollback.rows[index].0
            } else {
                &self.viewport[index - history]
            }
        };
        let (range, bounds) = crate::history_page_bounds(
            history + self.viewport.len(),
            self.viewport.len(),
            offset_from_bottom,
            count,
            |index| row_at(index).cells.len(),
        );
        let rows = range
            .enumerate()
            .map(|(index, source)| {
                let row = row_at(source);
                GridRow {
                    wraps: row.wrap_column.is_some(),
                    wrap_column: row.wrap_column,
                    links: row.links.clone(),
                    row_index: index as u16,
                    abs_row: row.abs_row,
                    cells: row.cells.clone(),
                }
            })
            .collect();
        (rows, bounds)
    }

    pub fn take_dirty_delta(&mut self, pane_id: PaneId, seq: u64) -> Option<GridDelta> {
        let mut dirty_rows = Vec::new();
        for (i, is_dirty) in self.dirty.iter_mut().enumerate() {
            if *is_dirty {
                *is_dirty = false;
                dirty_rows.push(GridRow {
                    wraps: self.viewport[i].wrap_column.is_some(),
                    wrap_column: self.viewport[i].wrap_column,
                    links: self.viewport[i].links.clone(),
                    row_index: i as u16,
                    abs_row: self.viewport[i].abs_row,
                    cells: self.viewport[i].cells.clone(),
                });
            }
        }
        let cursor = self.cursor();
        if dirty_rows.is_empty()
            && self.last_emitted_cursor == Some(cursor)
            && self.last_emitted_history_generation == self.history_generation
            && self.last_emitted_modes == self.terminal_modes
        {
            return None;
        }
        self.last_emitted_cursor = Some(cursor);
        self.last_emitted_modes = self.terminal_modes;
        self.last_emitted_history_generation = self.history_generation;
        Some(GridDelta {
            terminal_modes: self.terminal_modes,
            activity: None,
            insight: None,
            pane_id,
            seq,
            cols: self.cols,
            rows: self.rows,
            cursor,
            dirty_rows,
            history_generation: self.history_generation,
            scrollback_len: Some(self.scrollback.len()),
        })
    }

    pub fn slice_plain_text(&self, start_abs_row: u64, end_abs_row: u64) -> String {
        if end_abs_row < start_abs_row {
            return String::new();
        }
        let mut lines: Vec<String> = Vec::new();
        for row in self.scrollback.iter().chain(self.viewport.iter()) {
            if row.abs_row >= start_abs_row && row.abs_row <= end_abs_row {
                let raw: String = row.cells.iter().map(|c| c.text.as_str()).collect();
                lines.push(raw.trim_end().to_string());
            }
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        let joined = lines.join("\n");
        truncate_utf8_tail(joined, MAX_TRACE_BYTES)
    }

    pub(super) fn failure_output(&self, start_abs_row: u64, end_abs_row: u64) -> String {
        let retained = start_abs_row..=end_abs_row;
        let mut next_retained = false;
        let rows = self
            .viewport
            .iter()
            .rev()
            .chain(self.scrollback.iter().rev())
            .filter_map(|row| {
                let joins = next_retained && row.wrap_column.is_some();
                next_retained = retained.contains(&row.abs_row);
                next_retained.then(|| {
                    let end = row.wrap_column.map_or(row.cells.len(), usize::from);
                    (
                        joins,
                        row.cells[..end].iter().map(|cell| cell.text.as_str()),
                    )
                })
            });
        crate::semantic::failure_output_tail(rows)
    }

    pub fn row_text_range(&self, abs_row: u64, start_col: u16, end_col: Option<u16>) -> String {
        for row in self.scrollback.iter().chain(self.viewport.iter()) {
            if row.abs_row == abs_row {
                let start = (start_col as usize).min(row.cells.len());
                let end = end_col
                    .map(|c| (c as usize).min(row.cells.len()))
                    .unwrap_or(row.cells.len());
                if end <= start {
                    return String::new();
                }
                let raw: String = row.cells[start..end]
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect();
                return raw.trim_end().to_string();
            }
        }
        String::new()
    }

    pub(super) fn command_text_from(&self, start_abs_row: u64, start_col: u16) -> String {
        let rows = self.scrollback.iter().chain(&self.viewport);
        let Some(start) = rows.clone().position(|row| row.abs_row == start_abs_row) else {
            return String::new();
        };
        let cursor = self.scrollback.len() + usize::from(self.cursor_row);
        let command_rows = rows
            .skip(start)
            .take(cursor.saturating_sub(start) + 1)
            .map(|row| {
                let end = row.wrap_column.map_or(row.cells.len(), usize::from);
                (
                    row.wrap_column.is_some(),
                    row.cells[..end].iter().map(|cell| cell.text.as_str()),
                )
            });
        crate::semantic::soft_wrapped_command_text(command_rows, start_col)
    }

    /// Searches scrollback and viewport rows top-to-bottom, returning up to `MAX_SEARCH_MATCHES` matches.
    pub fn search(&self, query: &str, case_sensitive: bool) -> Vec<SearchMatch> {
        search_rows(
            query,
            case_sensitive,
            self.scrollback
                .iter()
                .chain(&self.viewport)
                .map(|row| (row.abs_row, row.wrap_column, &row.cells)),
        )
    }
}

fn search_lowercase(text: &str) -> impl Iterator<Item = char> + '_ {
    // Fold both Greek lowercase sigma forms to one scalar. Using per-character
    // lowering for both strings keeps case handling independent of cell boundaries.
    text.chars()
        .map(|ch| if ch == 'ς' { 'σ' } else { ch })
        .flat_map(char::to_lowercase)
}

pub(crate) fn search_rows<C: AsRef<[Cell]>>(
    query: &str,
    case_sensitive: bool,
    rows: impl IntoIterator<Item = (u64, Option<u16>, C)>,
) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }

    let needle_owned;
    let needle = if case_sensitive {
        query
    } else {
        needle_owned = search_lowercase(query).collect::<String>();
        &needle_owned
    };
    if needle.is_empty() {
        return Vec::new();
    }
    let needle = needle.as_bytes();
    let mut fallback = vec![0; needle.len()];
    for index in 1..needle.len() {
        fallback[index] = advance_search(needle, &fallback, fallback[index - 1], needle[index]);
    }

    let mut matches = Vec::new();
    let mut matched = 0;
    let mut line_end = 0;
    let mut folded_cell = String::new();
    let mut positions = VecDeque::new();

    for (abs_row, wrap_column, cells) in rows {
        let cells = cells.as_ref();
        let end = wrap_column.map_or(cells.len(), usize::from);
        for (col, cell) in cells.iter().take(end).enumerate() {
            let text = if case_sensitive {
                cell.text.as_bytes()
            } else {
                folded_cell.clear();
                folded_cell.extend(search_lowercase(&cell.text));
                folded_cell.as_bytes()
            };
            if text.is_empty() {
                continue;
            }
            let col = col as u16;
            positions.push_back(SearchCell {
                byte_end: line_end + text.len(),
                span: SearchSpan {
                    abs_row,
                    start_col: col,
                    end_col: col.saturating_add(u16::from(cell.width.max(1))),
                },
            });
            for &byte in text {
                line_end += 1;
                matched = advance_search(needle, &fallback, matched, byte);
                if matched == needle.len() {
                    matches.push(search_match(&positions, line_end - matched, line_end));
                    if matches.len() >= MAX_SEARCH_MATCHES {
                        return matches;
                    }
                    // Successive hits do not overlap, as with str::match_indices.
                    matched = 0;
                }
            }
            // Keep coordinates only for the suffix matching the query prefix.
            while positions
                .front()
                .is_some_and(|pos| pos.byte_end <= line_end - matched)
            {
                positions.pop_front();
            }
        }
        if wrap_column.is_none() {
            matched = 0;
            line_end = 0;
            positions.clear();
        }
    }

    matches
}

fn advance_search(needle: &[u8], fallback: &[usize], mut matched: usize, byte: u8) -> usize {
    while matched > 0 && byte != needle[matched] {
        matched = fallback[matched - 1];
    }
    matched + usize::from(byte == needle[matched])
}

struct SearchCell {
    byte_end: usize,
    span: SearchSpan,
}

fn search_match(positions: &VecDeque<SearchCell>, start: usize, end: usize) -> SearchMatch {
    let start = positions.partition_point(|pos| pos.byte_end <= start);
    let last = positions.partition_point(|pos| pos.byte_end < end);
    let mut first = positions[start].span;
    let mut continuations = Vec::new();
    for cell in positions.range(start + 1..last + 1) {
        let span = continuations.last_mut().unwrap_or(&mut first);
        if span.abs_row == cell.span.abs_row {
            span.end_col = cell.span.end_col;
        } else {
            continuations.push(cell.span);
        }
    }
    SearchMatch {
        abs_row: first.abs_row,
        start_col: first.start_col,
        end_col: first.end_col,
        continuations,
    }
}

pub fn truncate_utf8_tail(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollback_keeps_the_newest_contiguous_rows_within_its_byte_budget() {
        let mut history = Scrollback::default();
        let mut row = Grid::new(4, 1, 0).viewport.pop().unwrap();
        row.cells[0].text = "a".repeat(12);
        row.links.push(LinkSpan {
            start: 0,
            end: 1,
            url: "https://example.test/".to_owned(),
        });
        let bytes = row.retained_bytes();
        for id in 0..3 {
            row.abs_row = id;
            history.push(row.clone(), 10, bytes * 2);
        }
        assert_eq!(
            history.iter().map(|row| row.abs_row).collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(history.bytes <= bytes * 2);

        history.push(row, 10, bytes - 1);
        assert!(history.is_empty());
        assert_eq!(history.bytes, 0);
    }

    #[test]
    fn widening_only_expands_retained_viewport_rows() {
        for alternate in [false, true] {
            let mut grid = Grid::new(8, 6, 8);
            grid.viewport[0].cells[0].text = "a".to_owned();
            if alternate {
                grid.enter_alt_screen();
            }
            grid.resize(48, 2);
            if alternate {
                grid.leave_alt_screen();
            }
            assert_eq!(grid.viewport.len(), 2);
            assert!(grid.viewport.iter().all(|row| row.cells.len() == 48));
            assert_eq!(grid.scrollback.len(), 4);
            assert!(grid.scrollback.iter().all(|row| row.cells.len() == 8));
            assert_eq!(grid.scrollback.iter().next().unwrap().cells[0].text, "a");
            assert_eq!(grid.viewport[0].abs_row, 4);
        }
    }
}
