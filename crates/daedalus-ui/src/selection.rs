use std::{cmp::Ordering, ops::Range};

use daedalus_proto::{Cell, GridRow};

/// Logical cell position in a terminal pane's coordinate space.
///
/// `abs_row` is the monotonic absolute row index (including scrollback history),
/// and `col` is the 0-based column index within that row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellPos {
    pub col: u16,
    pub abs_row: u64,
}

impl CellPos {
    pub const fn new(col: u16, abs_row: u64) -> Self {
        Self { col, abs_row }
    }
}

impl Ord for CellPos {
    fn cmp(&self, other: &Self) -> Ordering {
        self.abs_row
            .cmp(&other.abs_row)
            .then_with(|| self.col.cmp(&other.col))
    }
}

impl PartialOrd for CellPos {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Inclusive cell-range selection anchored at `anchor` and extended to `head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: CellPos,
    pub head: CellPos,
}

impl Selection {
    pub const fn new(anchor: CellPos, head: CellPos) -> Self {
        Self { anchor, head }
    }

    /// Returns `(start, end)` ordered in reading order (`(abs_row, col)`).
    pub fn normalized(&self) -> (CellPos, CellPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Returns `true` if `(col, abs_row)` lies within this inclusive selection.
    pub fn contains(&self, col: u16, abs_row: u64) -> bool {
        let (start, end) = self.normalized();
        if abs_row < start.abs_row || abs_row > end.abs_row {
            return false;
        }
        if start.abs_row == end.abs_row {
            col >= start.col && col <= end.col
        } else if abs_row == start.abs_row {
            col >= start.col
        } else if abs_row == end.abs_row {
            col <= end.col
        } else {
            true
        }
    }
}

/// Select and move by rendered grapheme cells, skipping wide continuations
/// and padding beyond a soft wrap. Positions follow the displayed row order.
pub fn copy_position(rows: &[GridRow], row: usize, col: u16) -> Option<CellPos> {
    let line = rows.get(row)?;
    let end = content_end(line).saturating_sub(1);
    let mut col = usize::from(col).min(end);
    while col > 0 && line.cells[col].width == 0 {
        col -= 1;
    }
    Some(CellPos::new(col as u16, line.abs_row))
}

pub fn move_copy_edge(rows: &[GridRow], head: CellPos, key: winit::keyboard::NamedKey) -> CellPos {
    use winit::keyboard::NamedKey;
    let Some(index) = rows.iter().position(|row| row.abs_row == head.abs_row) else {
        return head;
    };
    let (row, col) = match key {
        NamedKey::Home => (index, 0),
        NamedKey::End => (index, u16::MAX),
        NamedKey::ArrowUp => (index.saturating_sub(1), head.col),
        NamedKey::ArrowDown => (index + 1, head.col),
        NamedKey::ArrowLeft if head.col > 0 => (index, head.col - 1),
        NamedKey::ArrowLeft if index > 0 => (index - 1, u16::MAX),
        NamedKey::ArrowRight => {
            let row = &rows[index];
            let next = usize::from(head.col)
                + row
                    .cells
                    .get(usize::from(head.col))
                    .map_or(1, |cell| usize::from(cell.width.max(1)));
            if next < content_end(row) {
                (index, next as u16)
            } else {
                (index + 1, 0)
            }
        }
        _ => return head,
    };
    copy_position(rows, row, col).unwrap_or(head)
}

/// Normalizes a `Selection` into `(start, end)` ordered by `(abs_row, col)`.
#[cfg(test)]
pub fn normalize_selection(selection: &Selection) -> (CellPos, CellPos) {
    selection.normalized()
}

/// Resolves endpoint identities against the presented rows and yields physical
/// row order. Numeric IDs are only a clipping fallback when an endpoint is
/// outside the displayed page.
pub fn displayed_selection<'a>(
    rows: &'a [GridRow],
    selection: &Selection,
) -> impl Iterator<Item = (usize, &'a GridRow, Range<usize>)> + use<'a> {
    let by_identity = |pos: CellPos| {
        rows.iter()
            .position(|row| row.abs_row == pos.abs_row)
            .map(|row| (row, pos.col))
    };
    let endpoints = by_identity(selection.anchor).zip(by_identity(selection.head));
    let (start, end) = selection.normalized();
    rows.iter().enumerate().filter_map(move |(index, row)| {
        let (first, last, pos) = if let Some((a, b)) = endpoints {
            let (first, last) = (a.min(b), a.max(b));
            (
                (first.0 as u64, first.1),
                (last.0 as u64, last.1),
                index as u64,
            )
        } else {
            (
                (start.abs_row, start.col),
                (end.abs_row, end.col),
                row.abs_row,
            )
        };
        if pos < first.0 || pos > last.0 {
            return None;
        }
        let row_end = content_end(row);
        let end = if pos == last.0 {
            row_end.min(usize::from(last.1) + 1)
        } else {
            row_end
        };
        let mut start = if pos == first.0 {
            usize::from(first.1)
        } else {
            0
        };
        if start < end && row.cells.get(start).is_some_and(|cell| cell.width == 0) {
            start = start.saturating_sub(1);
        }
        Some((index, row, start.min(end)..end))
    })
}

pub(crate) fn content_end(row: &GridRow) -> usize {
    row.wrap_column.map_or(row.cells.len(), |column| {
        usize::from(column).min(row.cells.len())
    })
}

fn continues_on(row: &GridRow, next: &GridRow) -> bool {
    row.wraps && row.row_index.wrapping_add(1) == next.row_index
}

/// Extracts plain text covered by the displayed selection, preserving logical wraps.
pub fn extract_selected_text(rows: &[GridRow], selection: &Selection) -> String {
    extract_text(displayed_selection(rows, selection).map(|(_, row, columns)| (row, columns)))
}

/// Reads each displayed row up to the local viewport width.
pub fn extract_viewport_text(rows: &[GridRow], cols: u16) -> String {
    extract_text(
        rows.iter()
            .map(|row| (row, 0..content_end(row).min(usize::from(cols)))),
    )
}

fn extract_text<'a>(rows: impl Iterator<Item = (&'a GridRow, Range<usize>)>) -> String {
    let mut selected = rows.peekable();
    let mut text = String::new();
    let mut line_start = 0;
    while let Some((row, columns)) = selected.next() {
        let complete_row = columns.end == content_end(row);
        for cell in row.cells[columns].iter().filter(|cell| cell.width != 0) {
            if cell.text.is_empty() {
                text.push(' ');
            } else {
                text.push_str(&cell.text);
            }
        }
        let next = selected.peek();
        if complete_row && next.is_some_and(|(next, _)| continues_on(row, next)) {
            // Older peers omit the wrap boundary, so preserve any possible typed spaces.
            continue;
        }
        text.truncate(line_start + text[line_start..].trim_end().len());
        if next.is_some() {
            text.push('\n');
            line_start = text.len();
        }
    }
    text
}

fn is_whitespace_cell(cell: &Cell) -> bool {
    cell.text.is_empty() || cell.text.chars().all(char::is_whitespace)
}

/// Selects the contiguous non-whitespace word containing `col` on `row`.
/// Returns `None` if `col` is out of bounds or points to whitespace.
pub fn select_word_at(row: &GridRow, col: u16) -> Option<Selection> {
    let len = content_end(row);
    let mut idx = col as usize;
    if idx >= len {
        return None;
    }

    // If the user clicked the trailing continuation cell of a wide character,
    // step back to its leading cell.
    if row.cells[idx].width == 0 && idx > 0 {
        idx -= 1;
    }

    if is_whitespace_cell(&row.cells[idx]) {
        return None;
    }

    let mut start = idx;
    while start > 0 {
        let prev = &row.cells[start - 1];
        if prev.width == 0 {
            if start >= 2 && !is_whitespace_cell(&row.cells[start - 2]) {
                start -= 2;
            } else {
                break;
            }
        } else if !is_whitespace_cell(prev) {
            start -= 1;
        } else {
            break;
        }
    }

    let mut end = idx;
    while end + 1 < len {
        let next = &row.cells[end + 1];
        if next.width == 0 || !is_whitespace_cell(next) {
            end += 1;
        } else {
            break;
        }
    }

    Some(Selection::new(
        CellPos::new(start as u16, row.abs_row),
        CellPos::new(end as u16, row.abs_row),
    ))
}

/// Finds a word in the displayed rows, joining only contiguous soft-wrapped fragments.
pub fn select_displayed_word_at(rows: &[GridRow], index: usize, col: u16) -> Option<Selection> {
    let Selection {
        mut anchor,
        mut head,
    } = select_word_at(rows.get(index)?, col)?;

    let mut first = index;
    while anchor.col == 0 && first > 0 {
        let previous = &rows[first - 1];
        if !continues_on(previous, &rows[first]) {
            break;
        }
        let Some(edge) = content_end(previous).checked_sub(1) else {
            break;
        };
        let Some(fragment) = u16::try_from(edge)
            .ok()
            .and_then(|col| select_word_at(previous, col))
        else {
            break;
        };
        anchor = fragment.anchor;
        first -= 1;
    }

    let mut last = index;
    while usize::from(head.col) + 1 == content_end(&rows[last])
        && let Some(next) = rows.get(last + 1)
        && continues_on(&rows[last], next)
        && let Some(fragment) = select_word_at(next, 0)
    {
        head = fragment.head;
        last += 1;
    }
    Some(Selection::new(anchor, head))
}

/// Map literal byte offsets and logical word/paragraph boundaries back to
/// grapheme cells. A soft wrap contributes neither padding nor a separator.
pub(crate) fn move_logical(
    rows: &[GridRow],
    head: CellPos,
    action: crate::pane_view::CopyAction,
    (query, backwards): &(String, bool),
) -> Option<CellPos> {
    use crate::pane_view::CopyAction;
    let mut text = String::new();
    let mut starts = Vec::with_capacity(rows.len());
    let mut current = 0;
    for row in rows {
        starts.push(text.len());
        if row.abs_row == head.abs_row {
            current = text.len();
        }
        for (col, cell) in row.cells[..content_end(row)].iter().enumerate() {
            if cell.width == 0 {
                continue;
            }
            if row.abs_row == head.abs_row && col == usize::from(head.col) {
                current = text.len();
            }
            text.push_str(if cell.text.is_empty() {
                " "
            } else {
                &cell.text
            });
        }
        if !row.wraps {
            text.push('\n');
        }
    }

    let target = match action {
        CopyAction::Search(opposite) if !query.is_empty() => {
            if opposite ^ backwards {
                text.char_indices()
                    .rev()
                    .filter(|(index, _)| *index < current)
                    .find(|(index, _)| text[*index..].starts_with(query))
                    .map(|(index, _)| index)
                    .or_else(|| text.rfind(query))?
            } else {
                let next = current + text[current..].chars().next().map_or(0, char::len_utf8);
                text[next..]
                    .find(query)
                    .map(|i| next + i)
                    .or_else(|| text.find(query))?
            }
        }
        CopyAction::Word(reverse) | CopyAction::Paragraph(reverse) => {
            let paragraph = matches!(action, CopyAction::Paragraph(_));
            let mut last = None;
            let mut boundary = true;
            let mut blank = true;
            for (offset, ch) in text.char_indices() {
                if ch.is_whitespace() {
                    if ch == '\n' {
                        boundary = !paragraph || blank;
                        blank = true;
                    } else if !paragraph {
                        boundary = true;
                    }
                    continue;
                }
                blank = false;
                if !boundary {
                    continue;
                }
                boundary = false;
                if reverse && offset >= current {
                    break;
                }
                if reverse || offset > current {
                    last = Some(offset);
                    if !reverse {
                        break;
                    }
                }
            }
            last.unwrap_or(current)
        }
        _ => return None,
    };
    let index = starts
        .partition_point(|start| *start <= target)
        .checked_sub(1)?;
    let row = &rows[index];
    let mut offset = starts[index];
    for (col, cell) in row.cells[..content_end(row)].iter().enumerate() {
        if cell.width == 0 {
            continue;
        }
        offset += cell.text.len().max(1);
        if offset > target {
            return Some(CellPos::new(col as u16, row.abs_row));
        }
    }
    copy_position(rows, index, u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{CellFlags, Color};

    fn make_row(row_index: u16, abs_row: u64, text: &str, total_cols: usize) -> GridRow {
        let mut cells: Vec<Cell> = text
            .chars()
            .map(|ch| Cell {
                text: ch.to_string(),
                underline: Default::default(),
                fg: Color::Default,
                bg: Color::Default,
                flags: CellFlags::empty(),
                width: 1,
            })
            .collect();
        while cells.len() < total_cols {
            cells.push(Cell::default());
        }
        GridRow {
            images: Vec::new(),
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
            row_index,
            abs_row,
            cells,
        }
    }

    #[test]
    fn wrapped_word_spans_wide_cells_but_keeps_typed_spaces_and_visible_bounds() {
        let mut first = make_row(0, 10, "ab界", 5);
        first.cells[2].width = 2;
        first.cells[3].width = 0;
        first.wraps = true;
        first.wrap_column = Some(4);
        let second = make_row(1, 14, "cd rest", 7);
        let mut rows = [first, second];

        for (index, col) in [(0, 3), (1, 0)] {
            let word = select_displayed_word_at(&rows, index, col).unwrap();
            assert_eq!(extract_selected_text(&rows, &word), "ab界cd");
        }
        let word = select_displayed_word_at(&rows[..1], 0, 3).unwrap();
        assert_eq!(extract_selected_text(&rows[..1], &word), "ab界");
        assert!(select_displayed_word_at(&rows, 0, 4).is_none());

        rows[0].cells[4].text = " ".into();
        rows[0].wrap_column = Some(5);
        let word = select_displayed_word_at(&rows, 1, 0).unwrap();
        assert_eq!(extract_selected_text(&rows, &word), "cd");

        rows[0].wrap_column = Some(4);
        rows[1].row_index = 3;
        let word = select_displayed_word_at(&rows, 1, 0).unwrap();
        assert_eq!(extract_selected_text(&rows, &word), "cd");
    }

    #[test]
    fn forward_drag_normalizes_and_contains_single_line() {
        let sel = Selection::new(CellPos::new(2, 10), CellPos::new(5, 10));
        assert_eq!(
            normalize_selection(&sel),
            (CellPos::new(2, 10), CellPos::new(5, 10))
        );
        assert!(!sel.contains(1, 10));
        assert!(sel.contains(2, 10));
        assert!(sel.contains(4, 10));
        assert!(sel.contains(5, 10));
        assert!(!sel.contains(6, 10));
        assert!(!sel.contains(3, 9));
        assert!(!sel.contains(3, 11));
    }

    #[test]
    fn reverse_drag_normalizes_across_multiple_lines() {
        let sel = Selection::new(CellPos::new(3, 12), CellPos::new(6, 10));
        assert_eq!(sel.normalized(), (CellPos::new(6, 10), CellPos::new(3, 12)));

        // Start row: col >= 6
        assert!(!sel.contains(5, 10));
        assert!(sel.contains(6, 10));
        assert!(sel.contains(79, 10));

        // Middle row: all columns
        assert!(sel.contains(0, 11));
        assert!(sel.contains(79, 11));

        // End row: col <= 3
        assert!(sel.contains(0, 12));
        assert!(sel.contains(3, 12));
        assert!(!sel.contains(4, 12));
    }

    #[test]
    fn extract_selected_text_handles_single_and_multiline_with_trailing_trim() {
        let rows = vec![
            make_row(0, 100, "hello world   ", 16),
            make_row(1, 101, "  middle line  ", 16),
            make_row(2, 102, "final row!   ", 16),
        ];

        // Single-line forward selection
        let single = Selection::new(CellPos::new(6, 100), CellPos::new(15, 100));
        assert_eq!(extract_selected_text(&rows, &single), "world");

        // Multi-line reverse selection
        let multi = Selection::new(CellPos::new(4, 102), CellPos::new(6, 100));
        assert_eq!(
            extract_selected_text(&rows, &multi),
            "world\n  middle line\nfinal"
        );
    }

    #[test]
    fn copy_joins_soft_wraps_and_retains_spaces_and_hard_breaks() {
        let mut wrapped = make_row(0, 7, "wide 界 ", 7);
        wrapped.wraps = true;
        wrapped.cells[5].width = 2;
        wrapped.cells[6].width = 0;
        wrapped.cells[6].text.clear();
        let mut continuation = make_row(1, 8, " word ", 6);
        continuation.wraps = true;
        let rows = [
            wrapped,
            continuation,
            make_row(2, 9, "next", 4),
            make_row(3, 10, "hard", 4),
        ];
        let selection = Selection::new(CellPos::new(0, 7), CellPos::new(3, 10));
        assert_eq!(
            extract_selected_text(&rows, &selection),
            "wide 界 word next\nhard"
        );
    }

    #[test]
    fn copy_respects_rendered_order_after_partial_region_scroll() {
        let rows = [
            make_row(0, 0, "top", 4),
            make_row(1, 2, "left", 4),
            make_row(2, 4, "new", 4),
            make_row(3, 3, "end", 4),
        ];
        let (first, last) = (CellPos::new(1, 0), CellPos::new(1, 3));
        for selection in [Selection::new(first, last), Selection::new(last, first)] {
            assert_eq!(
                extract_selected_text(&rows, &selection),
                "op\nleft\nnew\nen"
            );
        }
        let between = Selection::new(CellPos::new(0, 4), CellPos::new(1, 3));
        assert_eq!(extract_selected_text(&rows, &between), "new\nen");
    }

    #[test]
    fn wrapped_copy_uses_authoritative_padding_boundary_and_keeps_typed_spaces() {
        let mut lead = make_row(0, 20, "a  ", 3);
        lead.wraps = true;
        lead.wrap_column = Some(2);
        let selection = Selection::new(CellPos::new(0, 20), CellPos::new(1, 21));
        let mut wide = make_row(1, 21, "界 ", 3);
        wide.cells[0].width = 2;
        wide.cells[1].width = 0;
        let mut rows = [lead, wide];
        assert_eq!(extract_selected_text(&rows, &selection), "a 界");
        rows[0].wrap_column = None;
        assert_eq!(extract_selected_text(&rows, &selection), "a  界");
    }

    #[test]
    fn copy_never_joins_rows_across_a_missing_physical_row() {
        let mut first = make_row(0, 7, "left", 4);
        first.wraps = true;
        let rows = [first, make_row(2, 9, "right", 5)];
        let selection = Selection::new(CellPos::new(0, 7), CellPos::new(4, 9));
        assert_eq!(extract_selected_text(&rows, &selection), "left\nright");
    }

    #[test]
    fn copy_starting_on_a_continuation_includes_the_wide_glyph_once() {
        let mut row = make_row(0, 7, "界 B", 3);
        row.cells[0].width = 2;
        row.cells[1].text.clear();
        row.cells[1].width = 0;
        let selection = Selection::new(CellPos::new(1, 7), CellPos::new(2, 7));
        assert_eq!(extract_selected_text(&[row], &selection), "界B");
    }

    #[test]
    fn select_word_at_finds_contiguous_non_whitespace_bounds() {
        let row = make_row(0, 42, "  cargo test --workspace  ", 28);

        // Clicking inside "cargo" (cols 2..=6)
        let sel = select_word_at(&row, 4).expect("should select cargo");
        assert_eq!(
            sel,
            Selection::new(CellPos::new(2, 42), CellPos::new(6, 42))
        );
        assert_eq!(
            extract_selected_text(std::slice::from_ref(&row), &sel),
            "cargo"
        );

        // Clicking inside "--workspace" (cols 13..=23)
        let flag_sel = select_word_at(&row, 18).expect("should select --workspace");
        assert_eq!(
            flag_sel,
            Selection::new(CellPos::new(13, 42), CellPos::new(23, 42))
        );
        assert_eq!(
            extract_selected_text(std::slice::from_ref(&row), &flag_sel),
            "--workspace"
        );

        // Clicking on whitespace or out-of-bounds returns None
        assert_eq!(select_word_at(&row, 0), None);
        assert_eq!(select_word_at(&row, 7), None);
        assert_eq!(select_word_at(&row, 99), None);
    }
}
