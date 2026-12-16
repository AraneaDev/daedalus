use super::{MAX_HISTORY_PAGE_ROWS, NEXT_SCROLLBACK_GENERATION, PaneViewState};
use crate::bridge::UiCommand;
use crate::selection::{
    Selection, copy_position, extract_selected_text, move_copy_edge, move_logical,
};
use daedalus_proto::GridRow;
use std::sync::atomic::Ordering;
use winit::keyboard::NamedKey;

#[derive(Debug, Clone, Copy)]
pub enum CopyAction {
    All,
    Move(NamedKey),
    Scroll(isize),
    Word(bool),
    Paragraph(bool),
    Search(bool),
    Anchor,
    Swap,
}

// The pinned rows keep the original soft-wrap boundaries and cell widths. The
// viewport is a sliding window over them, independent of live grid resizes.
#[derive(Debug, Clone)]
pub(super) struct CopyBuffer {
    rows: Vec<GridRow>,
    start: usize,
    lost: bool,
    remaining: usize,
    generation: u64,
    pending: Option<(u64, CopyAction)>,
    queued_copy: Option<u64>,
    history_bytes: usize,
    entry_page: Vec<GridRow>,
    draft: Option<(String, bool)>,
    search: (String, bool),
}

const LOST: &str = "Copy range is no longer available. Exit and restart copy mode.";

impl CopyBuffer {
    pub(super) fn clear_images(&mut self) {
        for row in self.rows.iter_mut().chain(&mut self.entry_page) {
            row.images.clear();
        }
    }
}

impl PaneViewState {
    pub fn in_copy_mode(&self) -> bool {
        self.copy.is_some()
    }

    pub fn begin_copy_mode(&mut self) {
        self.copy = None;
        let alternate = self.terminal_modes.alternate_screen;
        let history = self.scroll_offset > 0 && !alternate;
        let rows = self.viewport_rows.clone();
        let entry_page = if history {
            self.displayed_rows().to_vec()
        } else {
            Vec::new()
        };
        let start = if history {
            0
        } else {
            self.live_view_start.min(rows.len())
        };
        let position = if history {
            copy_position(&entry_page, 0, 0)
        } else {
            let index =
                usize::from(self.cursor.row).clamp(start, start + self.rendered_live_rows() - 1);
            copy_position(
                &rows,
                index.min(rows.len().saturating_sub(1)),
                self.cursor.col,
            )
        };
        self.copy = Some(CopyBuffer {
            rows,
            start,
            lost: false,
            generation: self.history_generation,
            remaining: if alternate { 0 } else { self.scrollback_len },
            pending: None,
            queued_copy: None,
            history_bytes: 0,
            entry_page,
            draft: None,
            search: Default::default(),
        });
        self.selection = position.map(|pos| Selection::new(pos, pos));
        self.mark_all_visible_dirty();
    }

    pub(super) fn retire_copy_range(&mut self) {
        if self.in_copy_mode() {
            self.begin_copy_mode();
            self.selection = None;
            if let Some(copy) = &mut self.copy {
                copy.lost = true;
            }
        }
    }

    pub fn copy_loss(&self) -> Option<&'static str> {
        self.copy.as_ref()?.lost.then_some(LOST)
    }

    pub fn leave_copy_mode(&mut self) {
        self.copy = None;
        self.selection = None;
        self.mark_all_visible_dirty();
    }

    pub fn selected_text(&self) -> Result<String, &'static str> {
        if let Some(message) = self.copy_loss() {
            return Err(message);
        }
        let Some(selection) = self.selection else {
            return Ok(String::new());
        };
        let rows = if let Some(copy) = &self.copy {
            if copy.pending.is_some() {
                return Err("Still loading terminal history.");
            }
            if copy.entry_page.is_empty() {
                &copy.rows
            } else {
                &copy.entry_page
            }
        } else {
            self.displayed_rows()
        };
        Ok(extract_selected_text(rows, &selection))
    }

    pub fn copy_query(&mut self) -> Option<&mut (String, bool)> {
        self.copy.as_mut()?.draft.as_mut()
    }

    pub fn start_copy_query(&mut self, reverse: bool) {
        if let Some(copy) = &mut self.copy {
            copy.draft = Some((String::new(), reverse));
        }
    }

    pub fn finish_copy_query(&mut self, accept: bool) -> Option<CopyAction> {
        let copy = self.copy.as_mut()?;
        let draft = copy.draft.take()?;
        if !accept {
            return None;
        }
        if !draft.0.is_empty() {
            copy.search = draft;
        }
        Some(CopyAction::Search(false))
    }

    pub(super) fn reveal_copy_head(&mut self) {
        let count = self.history_page_rows();
        if let (Some(copy), Some(sel)) = (&mut self.copy, self.selection)
            && let Some(index) = copy
                .rows
                .iter()
                .position(|row| row.abs_row == sel.head.abs_row)
        {
            copy.start = copy.start.clamp(index.saturating_sub(count - 1), index);
            self.mark_all_visible_dirty();
        }
    }

    pub fn queue_copy_if_loading(&mut self, navigation: u64) -> bool {
        if let Some(copy) = &mut self.copy
            && copy.pending.is_some()
        {
            copy.queued_copy = Some(navigation);
            return true;
        }
        false
    }

    pub fn take_queued_copy(&mut self) -> Option<u64> {
        self.copy.as_mut()?.queued_copy.take()
    }

    pub fn copy_ticket(&self) -> Option<u64> {
        Some(self.copy.as_ref()?.pending?.0)
    }

    pub fn accept_copy_page(&mut self, mut rows: Vec<GridRow>) -> Result<CopyAction, &'static str> {
        let copy = self.copy.as_mut().ok_or(LOST)?;
        let (_, action) = copy.pending.take().ok_or(LOST)?;
        // Require an overlap by identity, even for offset-only peers. Output
        // may have advanced since the request, or the boundary may be gone.
        let overlap = copy
            .rows
            .first()
            .and_then(|first| rows.iter().position(|r| r.abs_row == first.abs_row));
        let Some(end) = overlap.filter(|&end| end > 0) else {
            copy.lost = true;
            return Err(LOST);
        };
        rows.truncate(end);
        let added = end.min(copy.remaining);
        rows.drain(..end - added);
        // Match the engine's history budget. Copy needs text and widths only.
        const HISTORY_LIMIT: usize = 128 * 1024 * 1024;
        for row in &mut rows {
            row.images = Vec::new();
            row.links = Vec::new();
            copy.history_bytes += size_of::<GridRow>()
                + size_of_val(row.cells.as_slice())
                + row
                    .cells
                    .iter()
                    .map(|cell| cell.text.capacity())
                    .sum::<usize>();
            if copy.history_bytes > HISTORY_LIMIT {
                copy.lost = true;
                return Err("Selection exceeds the copy history limit.");
            }
        }
        copy.remaining -= added;
        copy.start += added;
        rows.append(&mut copy.rows);
        copy.rows = rows;
        if !copy.entry_page.is_empty() && copy.remaining == 0 {
            let Some(start) = copy
                .rows
                .iter()
                .position(|r| r.abs_row == copy.entry_page[0].abs_row)
                .filter(|&start| {
                    copy.rows[start..]
                        .iter()
                        .map(|r| r.abs_row)
                        .take(copy.entry_page.len())
                        .eq(copy.entry_page.iter().map(|r| r.abs_row))
                })
            else {
                copy.lost = true;
                return Err(LOST);
            };
            copy.start = start;
            for (dst, src) in copy.rows[start..].iter_mut().zip(copy.entry_page.drain(..)) {
                *dst = src;
            }
        }
        // Page-local indices restart at zero. Restore adjacency across joins.
        for (index, row) in copy.rows.iter_mut().enumerate() {
            row.row_index = index as u16;
        }
        Ok(action)
    }

    pub fn copy_action(
        &mut self,
        action: CopyAction,
        anchored: bool,
    ) -> Result<Option<UiCommand>, &'static str> {
        let count = self.history_page_rows();
        let Some(copy) = &mut self.copy else {
            return Ok(None);
        };
        if copy.lost {
            return Err(LOST);
        }
        if copy.pending.is_some() {
            return Err("Still loading terminal history.");
        }
        let Some(mut sel) = self.selection else {
            return Err(LOST);
        };
        let action = match action {
            CopyAction::Move(NamedKey::PageUp) => CopyAction::Scroll(count as isize),
            CopyAction::Move(NamedKey::PageDown) => CopyAction::Scroll(-(count as isize)),
            _ => action,
        };
        let index = copy.rows.iter().position(|r| r.abs_row == sel.head.abs_row);
        let needs_history = !copy.entry_page.is_empty()
            || match action {
                CopyAction::Scroll(delta) => delta > 0 && index.is_none_or(|i| i < delta as usize),
                CopyAction::Move(NamedKey::ArrowUp | NamedKey::ArrowLeft) => index == Some(0),
                CopyAction::All
                | CopyAction::Search(_)
                | CopyAction::Word(true)
                | CopyAction::Paragraph(true) => true,
                _ => false,
            };
        if copy.remaining > 0 && needs_history {
            if copy.generation != self.history_generation {
                return Err("Older rows changed during resize. Restart copy mode to load them.");
            }
            let ticket = NEXT_SCROLLBACK_GENERATION.fetch_add(1, Ordering::Relaxed);
            let pane_id = self.summary.id;
            let first = copy.rows.first().ok_or(LOST)?;
            copy.pending = Some((ticket, action));
            return Ok(Some(if anchored {
                UiCommand::RequestScrollbackAt {
                    pane_id,
                    ticket,
                    abs_row: first.abs_row,
                    history_generation: copy.generation,
                    count: MAX_HISTORY_PAGE_ROWS,
                }
            } else {
                UiCommand::RequestScrollback {
                    pane_id,
                    generation: ticket,
                    offset_from_bottom: copy.rows.len().saturating_sub(1),
                    count: MAX_HISTORY_PAGE_ROWS,
                    live_rows: usize::from(self.summary.rows),
                }
            }));
        }
        let rows = &copy.rows;
        let index = index.ok_or(LOST)?;
        match action {
            CopyAction::All => {
                sel = Selection::new(
                    copy_position(rows, 0, 0).ok_or(LOST)?,
                    copy_position(rows, rows.len() - 1, u16::MAX).ok_or(LOST)?,
                )
            }
            CopyAction::Anchor => sel.anchor = sel.head,
            CopyAction::Swap => std::mem::swap(&mut sel.anchor, &mut sel.head),
            CopyAction::Scroll(delta) => {
                let shift = |index: usize| index.saturating_add_signed(delta.saturating_neg());
                let target = shift(index).min(rows.len() - 1);
                copy.start = shift(copy.start).min(rows.len().saturating_sub(count));
                sel.head = copy_position(rows, target, sel.head.col).ok_or(LOST)?;
            }
            CopyAction::Move(key) => sel.head = move_copy_edge(rows, sel.head, key),
            _ => {
                sel.head = move_logical(rows, sel.head, action, &copy.search)
                    .ok_or("No matching text in copy mode.")?
            }
        }
        self.selection = Some(sel);
        self.reveal_copy_head();
        Ok(None)
    }
}

impl CopyBuffer {
    pub(super) fn rows_above_viewport(&self) -> &[GridRow] {
        if self.entry_page.is_empty() {
            &self.rows[..self.start]
        } else {
            &[]
        }
    }

    pub(super) fn visible(&self) -> &[GridRow] {
        if self.entry_page.is_empty() {
            &self.rows[self.start..]
        } else {
            &self.entry_page
        }
    }
}
