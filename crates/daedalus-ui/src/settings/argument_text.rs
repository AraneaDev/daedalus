use super::{Control, SettingsDialog};
use std::ops::Range;
use winit::keyboard::NamedKey;

pub(crate) const ARGUMENT_LINE_HEIGHT: f32 = 20.;
pub(crate) const ARGUMENT_FIELD_HEIGHT: f32 = 36.;
const MAX_VISIBLE_LINES: usize = 3;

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

fn content<'a>(value: &'a str, range: &Range<usize>) -> &'a str {
    value[range.clone()].trim_end_matches(['\r', '\n'])
}

fn caret_line(lines: &[Range<usize>], caret: usize) -> usize {
    lines.partition_point(|range| range.start <= caret) - 1
}

impl SettingsDialog {
    pub(crate) fn argument_height(&self, control: Control, available: f32) -> f32 {
        let Some(value) = self.value(control) else {
            return ARGUMENT_FIELD_HEIGHT;
        };
        let lines = argument_line_ranges(value).take(MAX_VISIBLE_LINES).count();
        let allowed = ((available - ARGUMENT_FIELD_HEIGHT).max(0.) / ARGUMENT_LINE_HEIGHT).floor();
        ARGUMENT_FIELD_HEIGHT + ((lines - 1) as f32).min(allowed) * ARGUMENT_LINE_HEIGHT
    }

    pub(crate) fn argument_display_lines(
        &self,
        control: Control,
        columns: usize,
        height: f32,
    ) -> Vec<String> {
        let value = self.value(control).unwrap_or_default();
        let lines: Vec<_> = argument_line_ranges(value).collect();
        let capacity =
            1 + ((height - ARGUMENT_FIELD_HEIGHT).max(0.) / ARGUMENT_LINE_HEIGHT).round() as usize;
        let caret = self.selection(control).end;
        let active = caret_line(&lines, caret);
        let first = active.saturating_sub(capacity - 1);
        lines
            .iter()
            .enumerate()
            .skip(first)
            .take(capacity)
            .map(|(index, range)| {
                let text = content(value, range);
                if self.focus == control && index == active {
                    let offset = (caret - range.start).min(text.len());
                    let display =
                        crate::renderer::text::editable_label("", text, offset, columns + 3);
                    display.strip_prefix("   ").unwrap_or(&display).to_owned()
                } else {
                    text.to_owned()
                }
            })
            .collect()
    }

    pub(super) fn move_argument_caret(&mut self, direction: NamedKey) {
        let Some(value) = self.value(self.focus) else {
            return;
        };
        let caret = self.selection(self.focus).end;
        let lines: Vec<_> = argument_line_ranges(value).collect();
        let current = caret_line(&lines, caret);
        let range = &lines[current];
        let current_text = content(value, range);
        let column = current_text[..(caret - range.start).min(current_text.len())]
            .chars()
            .count();
        let next = match direction {
            NamedKey::Home => range.start,
            NamedKey::End => range.start + current_text.len(),
            NamedKey::ArrowUp if current > 0 => column_in_line(value, &lines[current - 1], column),
            NamedKey::ArrowDown if current + 1 < lines.len() => {
                column_in_line(value, &lines[current + 1], column)
            }
            _ => caret,
        };
        self.from_end = value.len() - next;
        self.select_all = false;
    }
}

fn column_in_line(value: &str, range: &Range<usize>, column: usize) -> usize {
    let line = content(value, range);
    range.start
        + line
            .char_indices()
            .nth(column)
            .map_or(line.len(), |(offset, _)| offset)
}
