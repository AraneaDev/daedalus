use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LineCursor {
    cursor: usize,
    anchor: usize,
}

impl LineCursor {
    pub fn at_end(value: &str) -> Self {
        Self {
            cursor: value.len(),
            anchor: value.len(),
        }
    }

    pub fn cursor(&self, value: &str) -> usize {
        self.cursor.min(value.len())
    }

    pub fn selection(&self, value: &str) -> std::ops::Range<usize> {
        let a = self.anchor.min(value.len());
        let b = self.cursor(value);
        a.min(b)..a.max(b)
    }

    pub(crate) fn selection_endpoints(&self, value: &str) -> std::ops::Range<usize> {
        self.anchor.min(value.len())..self.cursor(value)
    }

    pub(crate) fn move_to(&mut self, caret: usize, select: bool) {
        self.cursor = caret;
        if !select {
            self.anchor = caret;
        }
    }

    pub fn select_all(&mut self, value: &str) {
        self.anchor = 0;
        self.cursor = value.len();
    }

    pub fn move_cursor(
        &mut self,
        value: &str,
        movement: crate::text_edit::SearchMove,
        select: bool,
    ) {
        use crate::text_edit::SearchMove;
        let cursor = self.cursor(value);
        let selection = self.selection(value);
        self.cursor = match movement {
            SearchMove::Left if !select && !selection.is_empty() => selection.start,
            SearchMove::Right if !select && !selection.is_empty() => selection.end,
            SearchMove::Left => value[..cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(index, _)| index),
            SearchMove::Right => {
                cursor + value[cursor..].graphemes(true).next().map_or(0, str::len)
            }
            SearchMove::Home => 0,
            SearchMove::End => value.len(),
        };
        if !select {
            self.anchor = self.cursor;
        }
    }

    fn replace_range(&mut self, value: &mut String, range: std::ops::Range<usize>, text: &str) {
        let insertion = range.start + text.len();
        value.replace_range(range, text);
        self.cursor = value
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|index| *index >= insertion)
            .unwrap_or(value.len());
        self.anchor = self.cursor;
    }

    pub fn push_text(&mut self, value: &mut String, text: &str) {
        if !text.is_empty() {
            self.replace_range(value, self.selection(value), text);
        }
    }

    pub fn pop_char(&mut self, value: &mut String) -> bool {
        let selection = self.selection(value);
        if !selection.is_empty() {
            self.replace_range(value, selection, "");
            return true;
        }
        let end = self.cursor(value);
        if let Some((start, _)) = value[..end].grapheme_indices(true).next_back() {
            self.replace_range(value, start..end, "");
            return true;
        }
        false
    }

    pub fn delete_char(&mut self, value: &mut String) -> bool {
        let selection = self.selection(value);
        if !selection.is_empty() {
            self.replace_range(value, selection, "");
            return true;
        }
        let start = self.cursor(value);
        if let Some(next) = value[start..].graphemes(true).next() {
            self.replace_range(value, start..start + next.len(), "");
            return true;
        }
        false
    }
}
