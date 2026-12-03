use daedalus_proto::{Cell, SearchMatch, SearchSpan};
use std::collections::VecDeque;

pub const MAX_SEARCH_MATCHES: usize = 2_000;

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
