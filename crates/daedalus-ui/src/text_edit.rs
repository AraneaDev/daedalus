//! Plain text helpers for editable fields: cursor moves, input filtering, line
//! splitting and width-aware truncation. Depends on nothing else in the crate.

use std::ops::Range;
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use winit::keyboard::NamedKey;

/// Applies a caret or deletion key to an editable value and returns the new caret.
///
/// Steps by extended grapheme cluster, so an emoji, a combining sequence or a CRLF pair
/// moves and deletes as one unit. With `select_all`, Left and Right go to the ends and
/// Backspace and Delete clear the value. Other keys change nothing.
pub fn apply_line_key(value: &mut String, caret: usize, select_all: bool, key: NamedKey) -> usize {
    let prev = value[..caret]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i);
    let next = caret + value[caret..].graphemes(true).next().map_or(0, str::len);
    match key {
        NamedKey::Home => 0,
        NamedKey::End => value.len(),
        NamedKey::ArrowLeft if select_all => 0,
        NamedKey::ArrowRight if select_all => value.len(),
        NamedKey::ArrowLeft => prev,
        NamedKey::ArrowRight => next,
        NamedKey::Backspace | NamedKey::Delete if select_all => {
            value.clear();
            0
        }
        NamedKey::Backspace => {
            value.replace_range(prev..caret, "");
            prev
        }
        NamedKey::Delete => {
            value.replace_range(caret..next, "");
            caret
        }
        _ => caret,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMove {
    Left,
    Right,
    Home,
    End,
}

/// Filters composed modal text, stripping control characters
/// and optionally stripping whitespace (e.g. for Git branch names).
pub fn filter_modal_text(raw: &str, allow_whitespace: bool) -> Option<String> {
    let filtered: String = raw
        .chars()
        .filter(|ch| !ch.is_control() && (allow_whitespace || !ch.is_whitespace()))
        .collect();
    (!filtered.is_empty()).then_some(filtered)
}

/// Byte ranges include the original line ending and a final empty line after a trailing break.
pub fn argument_line_ranges(value: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut breaks = value.match_indices(['\r', '\n']).peekable();
    let mut start = Some(0);
    std::iter::from_fn(move || {
        let line_start = start.take()?;
        let Some((index, ending)) = breaks.next() else {
            return Some(line_start..value.len());
        };
        let crlf = ending == "\r" && breaks.peek() == Some(&(index + 1, "\n"));
        if crlf {
            breaks.next();
        }
        let end = index + if crlf { 2 } else { 1 };
        start = Some(end);
        Some(line_start..end)
    })
}

/// Parent prefixes are removed in order, yielding the basename first.
pub(crate) fn path_suffixes(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter_map(move |ancestor| path.strip_prefix(ancestor).ok())
}

/// Keeps the editable suffix in view, budgeting monospace columns and retaining whole graphemes.
pub fn truncate_left_with_ellipsis(input: &str, columns: usize) -> String {
    if columns == 0 {
        return String::new();
    }
    if input.width() <= columns {
        return input.to_owned();
    }
    let mut remaining = columns - 1;
    let mut start = input.len();
    for (offset, cluster) in input.grapheme_indices(true).rev() {
        let Some(rest) = remaining.checked_sub(cluster.width()) else {
            break;
        };
        remaining = rest;
        start = offset;
    }
    format!("…{}", &input[start..])
}

/// Fits a status preview to its column budget without splitting a grapheme.
pub fn truncate_right_with_ellipsis(input: &str, columns: usize) -> String {
    if columns == 0 {
        return String::new();
    }
    if input.width() <= columns {
        return input.to_owned();
    }
    let mut remaining = columns - 1;
    let mut end = 0;
    for cluster in input.graphemes(true) {
        let Some(rest) = remaining.checked_sub(cluster.width()) else {
            break;
        };
        remaining = rest;
        end += cluster.len();
    }
    format!("{}…", &input[..end])
}

/// Shows the field name and scrolls the value so the insertion point stays in view.
pub(crate) fn editable_label(name: &str, value: &str, caret: usize, columns: usize) -> String {
    let prefix = format!("{name}   ");
    let available = columns.saturating_sub(prefix.width() + 1);
    let (before, after) = value.split_at(caret);
    let left = truncate_left_with_ellipsis(before, available);
    let right = truncate_right_with_ellipsis(after, available.saturating_sub(left.width()));
    format!("{prefix}{left}│{right}")
}
