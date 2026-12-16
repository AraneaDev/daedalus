use super::line_cursor::LineCursor;
use crate::layout::Rect;
use crate::text_edit::SearchMove;
use daedalus_proto::actions_v2::client_local::valid_feedback;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use winit::keyboard::NamedKey;

pub const DESTINATION: &str = "https://github.com/AraneaDev/daedalus/issues/new";
pub const HINT: &str = "Remove secrets and logs. Paste and submit on GitHub yourself.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Editor,
    Cancel,
    Copy,
    Open,
}

impl Control {
    pub fn label(self) -> &'static str {
        match self {
            Self::Editor => "Feedback",
            Self::Cancel => "Cancel",
            Self::Copy => "Copy",
            Self::Open => "Copy & open GitHub",
        }
    }
}

pub struct Draft {
    agent: bool,
    text: String,
    cursor: LineCursor,
    pub focus: Control,
    pub notice: Option<&'static str>,
}

impl Draft {
    pub fn new(origin: &str, text: &str) -> Option<Self> {
        valid_feedback(origin, text).then(|| Self {
            agent: origin == "agent",
            text: text.to_owned(),
            cursor: LineCursor::at_end(text),
            focus: Control::Editor,
            notice: None,
        })
    }

    pub fn title(&self) -> &'static str {
        if self.agent {
            "Review feedback drafted by an agent"
        } else {
            "Review feedback marked as personal"
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.selection_endpoints(&self.text)
    }

    pub fn cycle(&mut self, reverse: bool) {
        use Control::*;
        self.focus = match (self.focus, reverse) {
            (Editor, false) | (Copy, true) => Cancel,
            (Cancel, false) | (Open, true) => Copy,
            (Copy, false) | (Editor, true) => Open,
            _ => Editor,
        };
    }

    pub fn insert(&mut self, text: &str) {
        if self.focus != Control::Editor || text.is_empty() {
            return;
        }
        let selection = self.cursor.selection(&self.text);
        if text.len() > 4096 - (self.text.len() - selection.len()) {
            self.notice = Some("Draft too long. Keep it within 4096 UTF-8 bytes.");
            return;
        }
        let mut next = self.text.clone();
        let mut cursor = self.cursor;
        cursor.push_text(&mut next, text);
        if !valid_feedback("person", &next) && !next.chars().all(|c| matches!(c, ' ' | '\n' | '\t'))
        {
            self.notice = Some("Unsupported control characters. Edit the text and retry.");
            return;
        }
        self.cursor = cursor;
        self.text = next;
        self.notice = None;
    }

    pub fn select_all(&mut self) {
        self.cursor.select_all(&self.text);
    }

    pub fn edit(&mut self, key: NamedKey, shift: bool, layout: &Layout) {
        use NamedKey::*;
        self.notice = None;
        let movement = match key {
            Backspace => {
                self.cursor.pop_char(&mut self.text);
                return;
            }
            Delete => {
                self.cursor.delete_char(&mut self.text);
                return;
            }
            Enter => return self.insert("\n"),
            ArrowLeft => SearchMove::Left,
            ArrowRight => SearchMove::Right,
            Home => SearchMove::Home,
            End => SearchMove::End,
            ArrowUp | ArrowDown => {
                self.move_rows(layout, if key == ArrowUp { -1 } else { 1 }, shift);
                return;
            }
            _ => return,
        };
        self.cursor.move_cursor(&self.text, movement, shift);
    }

    pub fn move_rows(&mut self, layout: &Layout, delta: isize, shift: bool) {
        let (rows, current) = self.rows(layout);
        let target = current.saturating_add_signed(delta).min(rows.len() - 1);
        if target == current {
            return;
        }
        let column = self.text[rows[current].start..self.cursor.cursor(&self.text)]
            .graphemes(true)
            .count();
        let row = &rows[target];
        let value = &self.text[row.clone()];
        // The end of a soft-wrapped row is the first caret of the following row.
        let end = if rows
            .get(target + 1)
            .is_some_and(|next| next.start == row.end)
        {
            value
                .grapheme_indices(true)
                .next_back()
                .map_or(row.start, |(offset, _)| row.start + offset)
        } else {
            row.end
        };
        let index = value
            .grapheme_indices(true)
            .nth(column)
            .map_or(end, |(offset, _)| row.start + offset);
        self.cursor.move_to(index, shift);
    }

    fn rows(&self, layout: &Layout) -> (Vec<Range<usize>>, usize) {
        let mut rows = Vec::new();
        let mut start = 0;
        let mut width = 0;
        for (i, ch) in self.text.grapheme_indices(true) {
            let advance = if ch == "\t" { 8 } else { ch.width() };
            if ch == "\n" || (i > start && width + advance > layout.columns) {
                rows.push(start..i);
                start = i + usize::from(ch == "\n");
                width = 0;
            }
            width += advance;
        }
        rows.push(start..self.text.len());
        let current = rows.partition_point(|r| r.start <= self.cursor.cursor(&self.text)) - 1;
        (rows, current)
    }

    pub fn visible_rows(
        &self,
        layout: &Layout,
    ) -> (String, impl Iterator<Item = (Range<usize>, bool)>) {
        let (rows, current) = self.rows(layout);
        let first = current
            .saturating_sub(layout.lines / 2)
            .min(rows.len().saturating_sub(layout.lines));
        let position = if rows.len() > layout.lines {
            format!(
                "Lines {}–{} of {}",
                first + 1,
                first + layout.lines,
                rows.len()
            )
        } else {
            String::new()
        };
        (
            position,
            rows.into_iter()
                .enumerate()
                .skip(first)
                .take(layout.lines)
                .map(move |(i, row)| (row, i == current)),
        )
    }
}

pub struct Layout {
    pub modal: Rect,
    pub editor: Rect,
    pub buttons: [(Control, Rect); 3],
    pub scale: f32,
    columns: usize,
    lines: usize,
}

impl Layout {
    pub fn new(width: f32, height: f32, dpi: f32) -> Self {
        let s = dpi.min(width / 510.).min(height / 260.).max(0.01);
        let w = (width - 20. * s).min(660. * s);
        let h = (height - 20. * s).min(432. * s);
        let modal = Rect::new((width - w) / 2., (height - h) / 2., w, h);
        let editor = Rect::new(
            modal.x + 16. * s,
            modal.y + 78. * s,
            w - 32. * s,
            h - 163. * s,
        );
        let button = |offset: f32, size: f32| {
            Rect::new(
                editor.right() - offset * s,
                modal.bottom() - 46. * s,
                size * s,
                32. * s,
            )
        };
        Self {
            modal,
            editor,
            scale: s,
            buttons: [
                (Control::Cancel, button(342., 80.)),
                (Control::Copy, button(254., 80.)),
                (Control::Open, button(166., 166.)),
            ],
            columns: ((editor.width / s - 16.) / 13.).max(1.) as usize,
            lines: ((editor.height / s - 12.) / 19.).max(1.) as usize,
        }
    }
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("agent", &self.agent)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feedback_draft_review_wraps_and_edits_without_splitting_graphemes() {
        let layout = Layout::new(510., 260., 1.);
        let text = "a".repeat(layout.columns * 10);
        let mut draft = Draft::new("agent", &text).unwrap();
        assert!(!draft.visible_rows(&layout).0.is_empty());
        draft.edit(NamedKey::ArrowUp, false, &layout);
        assert!(draft.selection().end < text.len() - layout.columns);
        draft.select_all();
        draft.insert("one\n🇳🇱");
        draft.edit(NamedKey::Backspace, false, &layout);
        assert_eq!(draft.text(), "one\n");
        draft.insert("\u{202e}");
        draft.insert(&"a".repeat(4096));
        assert_eq!(draft.text(), "one\n");
        assert!(!format!("{draft:?}").contains("one"));
    }
}
