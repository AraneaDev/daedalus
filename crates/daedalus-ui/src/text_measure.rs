//! The one `FontSystem` that layout code measures text with.
//!
//! Board labels and settings reading text both wrap text before anything is
//! drawn, so they share this thread-local measurer instead of each scanning
//! the system fonts. Measurement uses the generic sans-serif and monospace
//! families; the renderer keeps its own `FontSystem` for drawing.

use crate::agent_board::BoardLabelCaches;
use crate::settings::WrappedTextCache;
use glyphon::FontSystem;
use std::cell::RefCell;

pub(crate) struct TextMeasure {
    pub(crate) fonts: FontSystem,
    pub(crate) board_labels: BoardLabelCaches,
    pub(crate) wrapped_text: WrappedTextCache,
}

impl TextMeasure {
    fn new() -> Self {
        Self {
            fonts: FontSystem::new(),
            board_labels: BoardLabelCaches::default(),
            wrapped_text: WrappedTextCache::default(),
        }
    }

    /// Drops every cached measurement but keeps the loaded fonts.
    #[cfg(test)]
    pub(crate) fn reset(&mut self) {
        self.board_labels = BoardLabelCaches::default();
        self.wrapped_text = WrappedTextCache::default();
    }
}

thread_local! {
    static TEXT_MEASURE: RefCell<TextMeasure> = RefCell::new(TextMeasure::new());
}

pub(crate) fn with_text_measure<R>(f: impl FnOnce(&mut TextMeasure) -> R) -> R {
    TEXT_MEASURE.with_borrow_mut(f)
}
